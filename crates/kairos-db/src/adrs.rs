//! The state of an ADR (KAIROS-T-0894, KAIROS-A-0095): draft, decided or
//! superseded. An ADR has no board and no column.
//!
//! # Who gives the state
//!
//! - A new ADR is a draft. [`decide`] marks it as decided, and needs who
//!   decided and when: one write. [`reopen`] takes the mark back.
//! - Nobody sets `superseded`. A `supersedes` edge gives it: the target is
//!   superseded while at least one of its sources COUNTS. A source counts when
//!   it is live and decided, or was decided before a third ADR superseded it.
//!   So in a chain A, B, C the ADR C stays superseded after A supersedes B.
//! - `superseded_from` holds the state before, `draft` or `decided`. When the
//!   last source that counts goes (the edge, the archive of the source, or its
//!   way back to draft), the target gets that state again. A draft that was
//!   superseded and comes back is a draft: nobody decided it. As a source, it
//!   counts at no time in between, so a change of a target never changes the
//!   targets of that target.
//!
//! [`refresh_targets`] applies the rule. Each write that can change it calls
//! it: the edge writes, the archive and the restore, [`decide`] and
//! [`reopen`].
//!
//! # The locks
//!
//! A write of an edge locks the source `FOR SHARE`, then the target
//! `FOR UPDATE`. [`decide`] and the others lock the source `FOR UPDATE`, then
//! its targets by id. So a source that is decided at the same time as its edge
//! is written gives the target the right state, whichever comes first.

use chrono::NaiveDate;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::result::Error as DieselError;
use diesel::sql_query;
use diesel::sql_types::{Array, Nullable, Text, Uuid as SqlUuid};
use uuid::Uuid;

use crate::events::{self, EventKind};
use crate::models::enums::{ActivityAction, AdrState};
use crate::models::graph::NewActivityLogEntry;
use crate::models::items::Adr;

/// The errors of a write of the state or of the decision.
#[derive(Debug, thiserror::Error)]
pub enum AdrError {
    /// No live ADR has this id.
    #[error("The adr {0} does not exist.")]
    NotFound(Uuid),
    /// The mark needs who decided and when. The names of the fields that are
    /// missing.
    #[error("{short_code} has no {}. A decided ADR names who decided it and when.", missing.join(" and no "))]
    DecisionIncomplete {
        short_code: String,
        missing: Vec<&'static str>,
    },
    /// `by` supersedes the ADR, so its state does not change by hand.
    #[error("{by} supersedes {short_code}. The state changes only with that edge.")]
    Superseded { short_code: String, by: String },
    #[error("The database gave an error: {0}.")]
    Database(#[from] DieselError),
}

/// A field of a decision in a request: leave it, or give it a value (`None`
/// clears it).
pub type Change<T> = Option<Option<T>>;

/// The two fields of a decision, as a request changes them.
#[derive(Debug, Clone, Default)]
pub struct DecisionChange {
    pub maker: Change<String>,
    pub date: Change<NaiveDate>,
}

/// The ADR after a write, and its state before.
#[derive(Debug, Clone)]
pub struct AdrChange {
    pub adr: Adr,
    pub from: AdrState,
    /// The write changed the state or a field of the decision.
    pub changed: bool,
}

/// Lock the live ADR.
fn locked(conn: &mut PgConnection, id: Uuid) -> Result<Adr, AdrError> {
    use crate::schema::adrs::dsl;
    dsl::adrs
        .filter(dsl::id.eq(id))
        .filter(dsl::deleted_at.is_null())
        .select(Adr::as_select())
        .for_update()
        .first(conn)
        .optional()?
        .ok_or(AdrError::NotFound(id))
}

/// Lock the live ADR `id` and read its owner: `None` is the organization. A
/// caller checks the right on it, and the owner stays until the commit.
pub fn lock_owner(conn: &mut PgConnection, id: Uuid) -> Result<Option<Uuid>, AdrError> {
    Ok(locked(conn, id)?.team_id)
}

/// The codes of the ADRs that count as a source of a `supersedes` edge to
/// `target` (module docs), by code.
pub fn superseded_by(conn: &mut PgConnection, target: Uuid) -> Result<Vec<String>, DieselError> {
    #[derive(QueryableByName)]
    struct Code {
        #[diesel(sql_type = Text)]
        short_code: String,
    }
    Ok(sql_query(format!(
        "SELECT s.short_code FROM item_relationships r JOIN adrs s ON s.id = r.source_id \
          WHERE r.target_id = $1 AND r.relationship = 'supersedes' AND {COUNTS} \
          ORDER BY s.short_code"
    ))
    .bind::<SqlUuid, _>(target)
    .load::<Code>(conn)?
    .into_iter()
    .map(|row| row.short_code)
    .collect())
}

/// Whether the ADR `s` counts as a source (module docs).
const COUNTS: &str = "s.deleted_at IS NULL AND s.state <> 'draft' \
     AND s.superseded_from IS DISTINCT FROM 'draft'";

/// The decision with the change: blank text is no name.
fn merged(adr: &Adr, change: &DecisionChange) -> (Option<String>, Option<NaiveDate>) {
    let maker = match &change.maker {
        Some(maker) => maker.clone(),
        None => adr.decision_maker.clone(),
    };
    let maker = maker
        .map(|maker| maker.trim().to_string())
        .filter(|maker| !maker.is_empty());
    (maker, change.date.unwrap_or(adr.decision_date))
}

/// Refuse a decision with no maker or no date.
fn require_complete(
    adr: &Adr,
    maker: &Option<String>,
    date: &Option<NaiveDate>,
) -> Result<(), AdrError> {
    let missing: Vec<&'static str> = [
        ("decision_maker", maker.is_none()),
        ("decision_date", date.is_none()),
    ]
    .into_iter()
    .filter_map(|(name, absent)| absent.then_some(name))
    .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(AdrError::DecisionIncomplete {
        short_code: adr.short_code.clone(),
        missing,
    })
}

/// Write the state and the decision of an ADR, with the activity entry and the
/// event. No version bump and no history row: the version is of the title and
/// the content (KAIROS-A-0004), as for the lifecycle of a document.
fn write(
    conn: &mut PgConnection,
    adr: &Adr,
    state: AdrState,
    maker: Option<String>,
    date: Option<NaiveDate>,
    actor: Uuid,
) -> Result<AdrChange, AdrError> {
    let from = adr.state;
    if from == state && adr.decision_maker == maker && adr.decision_date == date {
        return Ok(AdrChange {
            adr: adr.clone(),
            from,
            changed: false,
        });
    }
    use crate::schema::adrs::dsl;
    let superseded_from = (state == AdrState::Superseded)
        .then_some(adr.superseded_from)
        .flatten();
    let updated: Adr = diesel::update(dsl::adrs.filter(dsl::id.eq(adr.id)))
        .set((
            dsl::state.eq(state),
            dsl::superseded_from.eq(superseded_from),
            dsl::decision_maker.eq(&maker),
            dsl::decision_date.eq(date),
            dsl::updated_by.eq(actor),
            dsl::updated_at.eq(diesel::dsl::now),
        ))
        .returning(Adr::as_returning())
        .get_result(conn)?;
    // The name comes last: it can have each character.
    let decision = format!(
        "date:{} maker:{}",
        date.map_or_else(|| "none".to_string(), |date| date.to_string()),
        maker.as_deref().unwrap_or("none")
    );
    let details = if from == state {
        format!("decision {decision}")
    } else {
        format!("adr_state:{from}->{state} {decision}")
    };
    log(conn, actor, adr.id, details)?;
    if from != state {
        tell_of_state(conn, adr.id, state, actor)?;
    }
    events::emit_item_event_by_id(conn, EventKind::ItemUpdated, "adr", adr.id, actor)?;
    Ok(AdrChange {
        adr: updated,
        from,
        changed: true,
    })
}

/// Tell the watchers of an ADR of its new state, and its linked pull requests:
/// what the move of its card did.
fn tell_of_state(
    conn: &mut PgConnection,
    id: Uuid,
    state: AdrState,
    actor: Uuid,
) -> Result<(), DieselError> {
    let event = kairos_core::notifications::WatchEvent::Moved;
    crate::watches::on_watched(conn, id, event, Some(state.as_str()), actor)?;
    crate::writeback::on_item_changed(conn, id)?;
    Ok(())
}

fn log(
    conn: &mut PgConnection,
    actor_id: Uuid,
    adr: Uuid,
    details: String,
) -> Result<(), DieselError> {
    diesel::insert_into(crate::schema::activity_log::table)
        .values(NewActivityLogEntry {
            actor_id,
            action: ActivityAction::Update,
            entity_id: Some(adr),
            entity_type: Some("adr".to_string()),
            details,
        })
        .execute(conn)?;
    Ok(())
}

/// Mark an ADR as decided, with who decided and when: one write. A field that
/// `change` leaves out keeps the value of the ADR. On a decided ADR this
/// corrects the two fields.
///
/// An ADR that a different one supersedes is refused
/// ([`AdrError::Superseded`]). One that is superseded with no such edge (old
/// data) gets the mark.
///
/// NO RULE about who may do it is here: the server asks it in the transaction
/// of this call.
pub fn decide(
    conn: &mut PgConnection,
    id: Uuid,
    change: &DecisionChange,
    actor: Uuid,
) -> Result<AdrChange, AdrError> {
    conn.transaction::<_, AdrError, _>(|conn| {
        let adr = locked(conn, id)?;
        refuse_superseded(conn, &adr)?;
        let (maker, date) = merged(&adr, change);
        require_complete(&adr, &maker, &date)?;
        let done = write(conn, &adr, AdrState::Decided, maker, date, actor)?;
        if done.from != AdrState::Decided {
            refresh_targets_of(conn, id, actor)?;
        }
        Ok(done)
    })
}

/// Take the mark back: the ADR is a draft again. It keeps who decided and
/// when, so a second mark needs no more than the state. A draft stays as it
/// is.
pub fn reopen(conn: &mut PgConnection, id: Uuid, actor: Uuid) -> Result<AdrChange, AdrError> {
    conn.transaction::<_, AdrError, _>(|conn| {
        let adr = locked(conn, id)?;
        refuse_superseded(conn, &adr)?;
        let (maker, date) = (adr.decision_maker.clone(), adr.decision_date);
        let done = write(conn, &adr, AdrState::Draft, maker, date, actor)?;
        if done.changed {
            refresh_targets_of(conn, id, actor)?;
        }
        Ok(done)
    })
}

/// Set or correct who decided and when, and leave the state. A draft can have
/// one of the two, or none. A decided or a superseded ADR keeps the two: a
/// change that clears one is refused.
pub fn set_decision(
    conn: &mut PgConnection,
    id: Uuid,
    change: &DecisionChange,
    actor: Uuid,
) -> Result<AdrChange, AdrError> {
    conn.transaction::<_, AdrError, _>(|conn| {
        let adr = locked(conn, id)?;
        let (maker, date) = merged(&adr, change);
        // Old data has decided ADRs with no name or no date. A correction of
        // one field does not need the other: it must not take a value away.
        let takes_away = (adr.decision_maker.is_some() && maker.is_none())
            || (adr.decision_date.is_some() && date.is_none());
        if adr.state != AdrState::Draft && takes_away {
            require_complete(&adr, &maker, &date)?;
        }
        write(conn, &adr, adr.state, maker, date, actor)
    })
}

fn refuse_superseded(conn: &mut PgConnection, adr: &Adr) -> Result<(), AdrError> {
    if adr.state != AdrState::Superseded {
        return Ok(());
    }
    match superseded_by(conn, adr.id)?.into_iter().next() {
        Some(by) => Err(AdrError::Superseded {
            short_code: adr.short_code.clone(),
            by,
        }),
        None => Ok(()),
    }
}

/// Lock the source of a `supersedes` edge before the edge is written, so that
/// its state does not change before the commit (module docs).
pub(crate) fn hold_source(conn: &mut PgConnection, source: Uuid) -> Result<(), DieselError> {
    sql_query("SELECT 1 FROM adrs WHERE id = $1 FOR SHARE")
        .bind::<SqlUuid, _>(source)
        .execute(conn)?;
    Ok(())
}

/// The live ADRs that `source` has a `supersedes` edge to, by code, with the
/// state of each.
pub fn targets(
    conn: &mut PgConnection,
    source: Uuid,
) -> Result<Vec<(String, AdrState)>, DieselError> {
    use crate::models::enums::RelationshipType;
    use crate::schema::{adrs, item_relationships as edges};
    edges::table
        .inner_join(adrs::table.on(adrs::id.eq(edges::target_id)))
        .filter(edges::source_id.eq(source))
        .filter(edges::relationship.eq(RelationshipType::Supersedes))
        .filter(adrs::deleted_at.is_null())
        .order(adrs::short_code.asc())
        .select((adrs::short_code, adrs::state))
        .load(conn)
}

/// [`refresh_targets`] for each ADR that `source` supersedes.
pub(crate) fn refresh_targets_of(
    conn: &mut PgConnection,
    source: Uuid,
    actor: Uuid,
) -> Result<(), DieselError> {
    use crate::models::enums::RelationshipType;
    use crate::schema::item_relationships::dsl;
    let targets: Vec<Uuid> = dsl::item_relationships
        .filter(dsl::source_id.eq(source))
        .filter(dsl::relationship.eq(RelationshipType::Supersedes))
        .select(dsl::target_id)
        .load(conn)?;
    refresh_targets(conn, &targets, actor)
}

/// Give each of the ADRs `targets` the state that its edges say (module docs).
/// An archived target too: a restore shows the right state. A target with the
/// right state gets no write.
pub(crate) fn refresh_targets(
    conn: &mut PgConnection,
    targets: &[Uuid],
    actor: Uuid,
) -> Result<(), DieselError> {
    #[derive(QueryableByName)]
    struct Target {
        #[diesel(sql_type = SqlUuid)]
        id: Uuid,
        #[diesel(sql_type = Text)]
        state: AdrState,
        #[diesel(sql_type = Nullable<Text>)]
        superseded_from: Option<AdrState>,
    }
    if targets.is_empty() {
        return Ok(());
    }
    // The locks first, in one order. The edges are read after them.
    let rows: Vec<Target> = sql_query(
        "SELECT id, state, superseded_from FROM adrs WHERE id = ANY($1) ORDER BY id FOR UPDATE",
    )
    .bind::<Array<SqlUuid>, _>(targets)
    .load(conn)?;
    for target in rows {
        let by = superseded_by(conn, target.id)?.into_iter().next();
        let (state, from, why) = match (by, target.state) {
            (Some(by), AdrState::Draft | AdrState::Decided) => (
                AdrState::Superseded,
                Some(target.state),
                format!(" by:{by}"),
            ),
            (None, AdrState::Superseded) => (
                target.superseded_from.unwrap_or(AdrState::Decided),
                None,
                String::new(),
            ),
            _ => continue,
        };
        use crate::schema::adrs::dsl;
        diesel::update(dsl::adrs.filter(dsl::id.eq(target.id)))
            .set((
                dsl::state.eq(state),
                dsl::superseded_from.eq(from),
                dsl::updated_by.eq(actor),
                dsl::updated_at.eq(diesel::dsl::now),
            ))
            .execute(conn)?;
        log(
            conn,
            actor,
            target.id,
            format!("adr_state:{}->{state}{why}", target.state),
        )?;
        tell_of_state(conn, target.id, state, actor)?;
        events::emit_item_event_by_id(conn, EventKind::ItemUpdated, "adr", target.id, actor)?;
    }
    Ok(())
}

/// What [`set_adr_owner`] did.
#[derive(Debug, Clone)]
pub struct AdrOwnerChange {
    /// The ADR after the call.
    pub adr: Adr,
    /// The owner team before the call; `None`: the organization.
    pub from: Option<Uuid>,
    /// `false`: the ADR had that owner already, and nothing was written.
    pub changed: bool,
}

/// Change the owner of an ADR to a team, or to the organization (`None`), as
/// [`crate::items::set_document_owner`] does for a document: the same record,
/// the same event, and no version. NO RULE about who may do it is here.
pub fn set_adr_owner(
    conn: &mut PgConnection,
    id: Uuid,
    team_id: Option<Uuid>,
    actor: Uuid,
) -> Result<AdrOwnerChange, crate::items::ItemError> {
    use crate::items::{ItemError, owner_name, require_live_owner};
    conn.transaction::<_, ItemError, _>(|conn| {
        use crate::schema::adrs::dsl;
        let adr = locked(conn, id).map_err(|e| match e {
            AdrError::Database(e) => ItemError::Database(e),
            _ => ItemError::ItemNotFound {
                entity_type: "adr",
                id,
            },
        })?;
        let from = adr.team_id;
        if from == team_id {
            return Ok(AdrOwnerChange {
                adr,
                from,
                changed: false,
            });
        }
        require_live_owner(conn, team_id)?;
        let updated: Adr = diesel::update(dsl::adrs.filter(dsl::id.eq(id)))
            .set((
                dsl::team_id.eq(team_id),
                dsl::updated_by.eq(actor),
                dsl::updated_at.eq(diesel::dsl::now),
            ))
            .returning(Adr::as_returning())
            .get_result(conn)?;
        let details = format!(
            "owner:{}->{}",
            owner_name(conn, from)?,
            owner_name(conn, team_id)?
        );
        log(conn, actor, id, details)?;
        events::emit_item_event_by_id(conn, EventKind::RelationshipChanged, "adr", id, actor)?;
        Ok(AdrOwnerChange {
            adr: updated,
            from,
            changed: true,
        })
    })
}
