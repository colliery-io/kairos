//! Reminders (GitHub issue 455): a text about an item, for a person or a
//! team, at a set time.
//!
//! - A reminder is open until it is done or cancelled. An open reminder
//!   whose time is past is due.
//! - At its time, [`fire_due`] sends one notification of the kind
//!   `reminder`. A snooze sets a new time, and it fires again.
//! - With no person and no team, the reminder goes to the holder of the
//!   claim of the item when it fires, else to the creator of the item, else
//!   to the person who set it.
//! - When the item goes into a done column, is cancelled or is archived,
//!   its open reminders are cancelled ([`cancel_for_items`]).
//! - A rate limit like the one of notices ([`crate::notices`]), with a count
//!   of its own.

use std::collections::HashMap;

use chrono::{DateTime, SecondsFormat, Utc};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::result::Error as DieselError;
use diesel::sql_query;
use diesel::sql_types::{Array, BigInt, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use kairos_core::notifications::NotificationKind;
use uuid::Uuid;

use crate::notices::{Sender, Target, WINDOW};
use crate::notifications::{Reader, name_of, notify_from};

/// The most reminders that one pass fires in one organization.
pub const PASS_LIMIT: i64 = 500;

/// A reminder, with the code of its item and the names of its people.
#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct Reminder {
    #[diesel(sql_type = SqlUuid)]
    pub id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub item_id: Uuid,
    #[diesel(sql_type = Nullable<Text>)]
    pub short_code: Option<String>,
    #[diesel(sql_type = SqlUuid)]
    pub created_by: Uuid,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub agent_key_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub to_user_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub to_team_id: Option<Uuid>,
    /// The name of the person, or the slug of the team. `None`: the default.
    #[diesel(sql_type = Nullable<Text>)]
    pub to_name: Option<String>,
    #[diesel(sql_type = Text)]
    pub text: String,
    #[diesel(sql_type = Timestamptz)]
    pub due_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub fired_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub closed_at: Option<DateTime<Utc>>,
    /// `done` or `cancelled`.
    #[diesel(sql_type = Nullable<Text>)]
    pub closed_as: Option<String>,
}

/// The SELECT of a [`Reminder`]; the caller adds the WHERE.
const SELECT: &str = "SELECT r.id, r.item_id, \
    COALESCE(s.short_code, i.short_code, t.short_code, d.short_code, a.short_code) AS short_code, \
    r.created_by, r.agent_key_id, r.to_user_id, r.to_team_id, \
    COALESCE(NULLIF(btrim(u.display_name), ''), u.email, tm.slug) AS to_name, \
    r.text, r.due_at, r.fired_at, r.closed_at, r.closed_as \
    FROM reminders r \
    LEFT JOIN strategies s ON s.id = r.item_id \
    LEFT JOIN initiatives i ON i.id = r.item_id \
    LEFT JOIN tasks t ON t.id = r.item_id \
    LEFT JOIN documents d ON d.id = r.item_id \
    LEFT JOIN adrs a ON a.id = r.item_id \
    LEFT JOIN public.users u ON u.id = r.to_user_id \
    LEFT JOIN teams tm ON tm.id = r.to_team_id";

#[derive(QueryableByName)]
struct IdRow {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

#[derive(QueryableByName)]
struct Window {
    #[diesel(sql_type = BigInt)]
    total: i64,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    oldest: Option<DateTime<Utc>>,
}

/// A new reminder.
#[derive(Debug, Clone)]
pub struct NewReminder<'a> {
    pub item_id: Uuid,
    /// `None`: the default person, found when the reminder fires.
    pub target: Option<Target>,
    pub text: &'a str,
    pub due_at: DateTime<Utc>,
}

/// Why [`set`] wrote nothing.
#[derive(Debug)]
pub enum SetError {
    /// The sender set `limit` reminders in the last hour.
    RateLimited {
        limit: u32,
        retry_after: i64,
    },
    /// The item is in a done column: it takes no reminder.
    ItemDone,
    Database(DieselError),
}

impl From<DieselError> for SetError {
    fn from(e: DieselError) -> Self {
        SetError::Database(e)
    }
}

/// Set a reminder at `now`. `limit` is the most reminders of the sender in
/// one hour; 0 is no limit.
pub fn set(
    conn: &mut PgConnection,
    sender: &Sender,
    new: &NewReminder<'_>,
    limit: u32,
    now: DateTime<Utc>,
) -> Result<Reminder, SetError> {
    conn.transaction(|conn| {
        let chain: Vec<Uuid> = sender
            .key
            .as_ref()
            .map(|k| k.chain.clone())
            .unwrap_or_default();
        // One sender at a time: the count and the insert see the same rows.
        let lock = match &sender.key {
            Some(key) => format!("reminder:key:{}", key.chain.iter().min().unwrap_or(&key.id)),
            None => format!("reminder:user:{}", sender.user),
        };
        sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind::<Text, _>(&lock)
            .execute(conn)?;
        let seen: Window = sql_query(
            "SELECT count(*) AS total, min(created_at) AS oldest FROM reminders \
              WHERE created_at > $3 AND created_at <= $4 \
                AND (CASE WHEN cardinality($2) > 0 THEN agent_key_id = ANY($2) \
                          ELSE created_by = $1 AND agent_key_id IS NULL END)",
        )
        .bind::<SqlUuid, _>(sender.user)
        .bind::<Array<SqlUuid>, _>(&chain)
        .bind::<Timestamptz, _>(now - WINDOW)
        .bind::<Timestamptz, _>(now)
        .get_result(conn)?;
        if limit > 0 && seen.total >= i64::from(limit) {
            let next = seen.oldest.map_or(now, |oldest| oldest + WINDOW);
            return Err(SetError::RateLimited {
                limit,
                retry_after: (next - now).num_seconds().max(1),
            });
        }
        if is_done(conn, new.item_id)? {
            return Err(SetError::ItemDone);
        }
        let (to_user, to_team) = match new.target {
            Some(Target::Person(user)) => (Some(user), None),
            Some(Target::Team(team)) => (None, Some(team)),
            None => (None, None),
        };
        let row: IdRow = sql_query(
            "INSERT INTO reminders (item_id, created_by, agent_key_id, to_user_id, to_team_id, \
                                    text, due_at, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
        )
        .bind::<SqlUuid, _>(new.item_id)
        .bind::<SqlUuid, _>(sender.user)
        .bind::<Nullable<SqlUuid>, _>(sender.key.as_ref().map(|k| k.id))
        .bind::<Nullable<SqlUuid>, _>(to_user)
        .bind::<Nullable<SqlUuid>, _>(to_team)
        .bind::<Text, _>(new.text.trim())
        .bind::<Timestamptz, _>(new.due_at)
        .bind::<Timestamptz, _>(now)
        .get_result(conn)?;
        get(conn, row.id)?.ok_or(SetError::Database(DieselError::NotFound))
    })
}

/// Whether the item is in a done column. An item with no column is not.
fn is_done(conn: &mut PgConnection, item_id: Uuid) -> Result<bool, DieselError> {
    #[derive(QueryableByName)]
    struct Done {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        done: bool,
    }
    let row: Done = sql_query(
        "SELECT EXISTS ( \
            SELECT 1 FROM (SELECT column_id FROM strategies WHERE id = $1 \
                           UNION ALL SELECT column_id FROM initiatives WHERE id = $1 \
                           UNION ALL SELECT column_id FROM tasks WHERE id = $1) x \
              JOIN board_columns c ON c.id = x.column_id WHERE c.is_done) AS done",
    )
    .bind::<SqlUuid, _>(item_id)
    .get_result(conn)?;
    Ok(row.done)
}

/// The reminder with the id, open or closed.
pub fn get(conn: &mut PgConnection, id: Uuid) -> Result<Option<Reminder>, DieselError> {
    sql_query(format!("{SELECT} WHERE r.id = $1"))
        .bind::<SqlUuid, _>(id)
        .get_result(conn)
        .optional()
}

/// The open reminders of an item, the first due first.
pub fn open_for_item(conn: &mut PgConnection, item_id: Uuid) -> Result<Vec<Reminder>, DieselError> {
    sql_query(format!(
        "{SELECT} WHERE r.item_id = $1 AND r.closed_at IS NULL ORDER BY r.due_at, r.id"
    ))
    .bind::<SqlUuid, _>(item_id)
    .load(conn)
}

/// The time of the first open reminder of each of the items that has one:
/// for the cards of a board. One query.
pub fn next_due_of(
    conn: &mut PgConnection,
    item_ids: &[Uuid],
) -> Result<HashMap<Uuid, DateTime<Utc>>, DieselError> {
    #[derive(QueryableByName)]
    struct Next {
        #[diesel(sql_type = SqlUuid)]
        item_id: Uuid,
        #[diesel(sql_type = Timestamptz)]
        due_at: DateTime<Utc>,
    }
    let rows: Vec<Next> = sql_query(
        "SELECT item_id, min(due_at) AS due_at FROM reminders \
          WHERE item_id = ANY($1) AND closed_at IS NULL GROUP BY item_id",
    )
    .bind::<Array<SqlUuid>, _>(item_ids)
    .load(conn)?;
    Ok(rows.into_iter().map(|r| (r.item_id, r.due_at)).collect())
}

/// The condition "the reminder `r` goes to the person `$1`": the person, a
/// team of theirs, or the default (the rule of [`recipients`]).
const GOES_TO: &str = "(r.to_user_id = $1 \
    OR r.to_team_id IN (SELECT team_id FROM team_members WHERE user_id = $1) \
    OR (r.to_user_id IS NULL AND r.to_team_id IS NULL AND COALESCE( \
           (SELECT c.user_id FROM task_claims c WHERE c.task_id = r.item_id), \
           (SELECT p.id FROM public.users p WHERE p.kind = 'human' AND p.id = \
               COALESCE(s.created_by, i.created_by, t.created_by, d.created_by, a.created_by)), \
           r.created_by) = $1))";

/// The open reminders of a person, the first due first: the ones that go to
/// the person, and the ones that they set.
pub fn open_for_person(conn: &mut PgConnection, user: Uuid) -> Result<Vec<Reminder>, DieselError> {
    sql_query(format!(
        "{SELECT} WHERE r.closed_at IS NULL AND (r.created_by = $1 OR {GOES_TO}) \
         ORDER BY r.due_at, r.id"
    ))
    .bind::<SqlUuid, _>(user)
    .load(conn)
}

/// The open reminders that go to the person and are due at `now`, the first
/// due first: they put their items on the "for me" page. One query.
pub fn due_for_person(
    conn: &mut PgConnection,
    user: Uuid,
    now: DateTime<Utc>,
) -> Result<Vec<Reminder>, DieselError> {
    sql_query(format!(
        "{SELECT} WHERE r.closed_at IS NULL AND r.due_at <= $2 AND {GOES_TO} \
         ORDER BY r.due_at, r.id"
    ))
    .bind::<SqlUuid, _>(user)
    .bind::<Timestamptz, _>(now)
    .load(conn)
}

/// The persons that the reminder goes to now.
pub fn recipients(conn: &mut PgConnection, r: &Reminder) -> Result<Vec<Uuid>, DieselError> {
    if let Some(user) = r.to_user_id {
        return Ok(vec![user]);
    }
    let rows: Vec<IdRow> = match r.to_team_id {
        Some(team) => sql_query("SELECT user_id AS id FROM team_members WHERE team_id = $1")
            .bind::<SqlUuid, _>(team)
            .load(conn)?,
        // The holder of the claim, else the creator, else the setter. A
        // service account gets no notification, so it is passed over.
        None => sql_query(
            "SELECT p.id FROM (VALUES \
                 (1, (SELECT user_id FROM task_claims WHERE task_id = $1)), \
                 (2, (SELECT created_by FROM strategies WHERE id = $1 \
                      UNION ALL SELECT created_by FROM initiatives WHERE id = $1 \
                      UNION ALL SELECT created_by FROM tasks WHERE id = $1 \
                      UNION ALL SELECT created_by FROM documents WHERE id = $1 \
                      UNION ALL SELECT created_by FROM adrs WHERE id = $1)), \
                 (3, $2)) AS c (rank, user_id) \
              JOIN public.users p ON p.id = c.user_id AND p.kind = 'human' \
             ORDER BY c.rank LIMIT 1",
        )
        .bind::<SqlUuid, _>(r.item_id)
        .bind::<SqlUuid, _>(r.created_by)
        .load(conn)?,
    };
    Ok(rows.into_iter().map(|row| row.id).collect())
}

/// Mark an open reminder done or cancelled. `None`: it was closed already.
fn close(
    conn: &mut PgConnection,
    id: Uuid,
    closed_as: &str,
    actor: Uuid,
) -> Result<Option<Reminder>, DieselError> {
    let changed = sql_query(
        "UPDATE reminders SET closed_at = now(), closed_as = $2, closed_by = $3 \
          WHERE id = $1 AND closed_at IS NULL",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<Text, _>(closed_as)
    .bind::<SqlUuid, _>(actor)
    .execute(conn)?;
    if changed == 0 {
        return Ok(None);
    }
    get(conn, id)
}

/// The person did the check. `None`: the reminder was closed already.
pub fn complete(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
) -> Result<Option<Reminder>, DieselError> {
    close(conn, id, "done", actor)
}

/// Cancel a reminder. `None`: it was closed already.
pub fn cancel(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
) -> Result<Option<Reminder>, DieselError> {
    close(conn, id, "cancelled", actor)
}

/// Move an open reminder to a new time. It fires again at that time.
/// `None`: it was closed already.
pub fn snooze(
    conn: &mut PgConnection,
    id: Uuid,
    due_at: DateTime<Utc>,
) -> Result<Option<Reminder>, DieselError> {
    let changed = sql_query(
        "UPDATE reminders SET due_at = $2, fired_at = NULL \
          WHERE id = $1 AND closed_at IS NULL",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<Timestamptz, _>(due_at)
    .execute(conn)?;
    if changed == 0 {
        return Ok(None);
    }
    get(conn, id)
}

/// Cancel the open reminders of items that are done, cancelled or archived.
/// Runs in the transaction of that change.
pub fn cancel_for_items(
    conn: &mut PgConnection,
    item_ids: &[Uuid],
    actor: Uuid,
) -> Result<(), DieselError> {
    sql_query(
        "UPDATE reminders SET closed_at = now(), closed_as = 'cancelled', closed_by = $2 \
          WHERE item_id = ANY($1) AND closed_at IS NULL",
    )
    .bind::<Array<SqlUuid>, _>(item_ids)
    .bind::<SqlUuid, _>(actor)
    .execute(conn)?;
    Ok(())
}

/// Send the event of the person to each recipient of a changed reminder, so
/// that an open page reads again. It makes no notification.
pub fn tell_changed(
    conn: &mut PgConnection,
    reminder: &Reminder,
    recipients: &[Uuid],
    actor: Uuid,
) -> Result<(), DieselError> {
    crate::events::emit_notification_event(
        conn,
        crate::events::NOTIFICATIONS_READ,
        recipients,
        reminder.short_code.as_deref().unwrap_or(""),
        actor,
    )
}

/// Delete the reminders of a purged item.
pub fn delete_for_item(conn: &mut PgConnection, item_id: Uuid) -> Result<(), DieselError> {
    sql_query("DELETE FROM reminders WHERE item_id = $1")
        .bind::<SqlUuid, _>(item_id)
        .execute(conn)?;
    Ok(())
}

/// Send the notification of each open reminder whose time is at or before
/// `now`, [`PASS_LIMIT`] at most, in the organization of the search path.
/// Each reminder is marked in the transaction of its notification, and
/// `SKIP LOCKED` keeps 2 servers off one row. Returns the count fired.
pub fn fire_due(conn: &mut PgConnection, now: DateTime<Utc>) -> Result<u64, DieselError> {
    let mut fired = 0u64;
    for _ in 0..PASS_LIMIT {
        let one = conn.transaction(|conn| fire_one(conn, now))?;
        if !one {
            break;
        }
        fired += 1;
    }
    Ok(fired)
}

fn fire_one(conn: &mut PgConnection, now: DateTime<Utc>) -> Result<bool, DieselError> {
    let due: Option<IdRow> = sql_query(
        "SELECT id FROM reminders \
          WHERE closed_at IS NULL AND fired_at IS NULL AND due_at <= $1 \
          ORDER BY due_at, id LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .bind::<Timestamptz, _>(now)
    .get_result(conn)
    .optional()?;
    let Some(due) = due else {
        return Ok(false);
    };
    sql_query("UPDATE reminders SET fired_at = $2 WHERE id = $1")
        .bind::<SqlUuid, _>(due.id)
        .bind::<Timestamptz, _>(now)
        .execute(conn)?;
    let Some(reminder) = get(conn, due.id)? else {
        return Ok(true);
    };
    let Some(code) = reminder.short_code.clone() else {
        return Ok(true);
    };
    let from = match reminder.agent_key_id {
        Some(id) => Reader::of(conn, reminder.created_by, Some(id))?.from_key(),
        None => None,
    };
    let text = format!(
        "Reminder on {code} from {}, due {}: {} (reminder {})",
        name_of(conn, reminder.created_by)?,
        reminder.due_at.to_rfc3339_opts(SecondsFormat::Secs, true),
        reminder.text,
        reminder.id,
    );
    let to = recipients(conn, &reminder)?;
    // Kairos is the actor, so the person who set the reminder gets it too.
    notify_from(
        conn,
        &to,
        NotificationKind::Reminder,
        Some((reminder.item_id, &code)),
        &text,
        Uuid::nil(),
        from.as_ref(),
    )?;
    Ok(true)
}

/// [`fire_due`] in each organization: the work of the periodic pass
/// `reminders`. `progress` is called before each one.
pub fn pass(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    progress: &mut dyn FnMut(),
) -> Result<u64, crate::tenant::TenantError> {
    let mut fired = 0u64;
    for tenant_info in crate::tenant::list_tenants(conn)? {
        progress();
        if !tenant_info.schema_exists {
            continue;
        }
        let schema = crate::tenant::tenant_schema_name(&tenant_info.slug);
        sql_query(format!("SET search_path TO \"{schema}\"")).execute(conn)?;
        let result = fire_due(conn, now);
        let reset = sql_query("SET search_path TO DEFAULT").execute(conn);
        fired += result?;
        reset?;
    }
    Ok(fired)
}
