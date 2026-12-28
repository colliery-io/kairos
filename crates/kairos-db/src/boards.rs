//! Board orchestration (KAIROS-T-0010): create boards from the seeded
//! `system_board_defaults` configs, move items between columns, and manage
//! columns/transitions — all validated by the pure rules in
//! [`kairos_core::board`] (KAIROS-A-0009 layering: this module loads rows,
//! calls core rules, persists, and writes `activity_log`).
//!
//! Every function operates in the CURRENT `search_path` tenant schema
//! (unqualified table names, same convention as [`crate::tenant`]) and runs
//! in its own transaction, so callers get all-or-nothing semantics.
//!
//! # Activity logging
//!
//! - Item transitions: `action = 'transition'`, `entity_type` per item,
//!   `details = "column:<From>-><To>"` (KAIROS-A-0004).
//! - Board configuration changes (column add/rename/remove/reorder,
//!   transition add/remove): `action = 'board_config'`,
//!   `entity_id = board_id`, `entity_type = 'board'`.
//! - Board creation: `action = 'create'`, `entity_type = 'board'`.
//! - `actor` is `Option` on [`create_board`] only: tenant provisioning
//!   creates the default boards before any user exists (`actor_id` is NOT
//!   NULL, so system-provisioned boards write no activity row).

use std::collections::HashMap;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::result::Error as DieselError;
use uuid::Uuid;

use kairos_core::board as rules;
use kairos_core::short_code::{self, ItemType};

use crate::models::boards::{Board, BoardColumn, NewBoard, NewBoardColumn, NewBoardTransition};
use crate::models::enums::{ActivityAction, BoardLevel};
use crate::models::graph::NewActivityLogEntry;
use crate::models::public::SystemBoardDefault;

/// Errors from board creation, item transitions, or board configuration.
#[derive(Debug, thiserror::Error)]
pub enum BoardError {
    /// No board with this id exists (or it is soft-deleted).
    #[error("The board {0} does not exist.")]
    BoardNotFound(Uuid),
    /// The rename of a move was refused (COLLIERY-T-3101).
    #[error(transparent)]
    Rename(#[from] crate::code_rename::RenameError),
    /// No column with this id exists.
    #[error("The column {0} does not exist.")]
    ColumnNotFound(Uuid),
    /// No live item of this type with this id exists.
    #[error("The {entity_type} {id} does not exist.")]
    ItemNotFound { entity_type: &'static str, id: Uuid },
    /// The item exists but is not placed on a board (ADRs may have NULL
    /// board_id/column_id).
    #[error("The {entity_type} {id} is not on a board.")]
    ItemNotOnBoard { entity_type: &'static str, id: Uuid },
    /// `move_task`: the target is the board the task is already on.
    #[error("The task is on the board {0} already.")]
    SameBoard(Uuid),
    /// `move_task`: tasks move between DELIVERY boards only.
    #[error("The board {0} is not a delivery board.")]
    NotDeliveryBoard(Uuid),
    /// `move_task`: the target board has no columns to land in.
    #[error(
        "The board {0} has no columns, so the task has no place on it. Add a column to the board."
    )]
    NoEntryColumn(Uuid),
    /// The transition edge to remove does not exist.
    #[error("The board {board_id} has no transition from {from} to {to}.")]
    TransitionNotFound {
        board_id: Uuid,
        from: Uuid,
        to: Uuid,
    },
    /// `create_board`: a delivery board was sent with no team
    /// (COLLIERY-T-0230). The board of a task decides its team
    /// (COLLIERY-T-0216), and any member can send a request to any delivery
    /// board (COLLIERY-T-0218). On a board with no team, a task has no team
    /// and a request goes to nobody.
    #[error("A delivery board needs a team. Send the team as team_id.")]
    DeliveryBoardNeedsTeam,
    /// `create_board`: the team has a live delivery board
    /// (COLLIERY-T-0240). A team has exactly one delivery board. Routing
    /// ([`crate::repositories::delivery_board_for_team`]) finds no board
    /// for a team that has two. Carries the board that the team has.
    #[error(
        "The team has the delivery board {board_name:?}. A team has only one delivery board. \
         Use that board."
    )]
    TeamHasDeliveryBoard {
        team_id: Uuid,
        board_id: Uuid,
        board_name: String,
        board_slug: String,
    },
    /// `create_board`: the team has a live ADR board (COLLIERY-T-3102). A
    /// team has at most one ADR board. Carries the board that the team has.
    #[error(
        "The team has the ADR board {board_slug:?}. A team has only one ADR board. Use that \
         board."
    )]
    TeamHasAdrBoard {
        team_id: Uuid,
        board_id: Uuid,
        board_name: String,
        board_slug: String,
    },
    /// `create_board`: the prefix of a team ADR board is not the prefix of
    /// the delivery board of the team (COLLIERY-T-3102). The ADRs of a team
    /// have the codes of the team: `SKADI-T-...` and `SKADI-A-...`.
    #[error(
        "The ADR board of the team must have the prefix of the team, {expected:?}, not \
         {given:?}. Send {expected:?} as code_prefix."
    )]
    TeamAdrBoardPrefix { expected: String, given: String },
    /// `check_board_delete`: the board is the only live delivery board of
    /// a live team (COLLIERY-T-0241). The delete of the team removes the
    /// team and its board together.
    #[error(
        "This board is the only delivery board of the team {team_name:?}. A team always has a \
         delivery board. To remove the board, delete the team."
    )]
    LastDeliveryBoard {
        board_id: Uuid,
        team_id: Uuid,
        team_name: String,
    },
    /// `check_board_team`: an update sent a team that is not the team of
    /// the board (COLLIERY-T-0243). The team of a board never changes.
    #[error(
        "The team of a board does not change. To give the work to a different team, move the \
         task to the board of that team."
    )]
    BoardTeamIsFixed {
        board_id: Uuid,
        team_id: Option<Uuid>,
    },
    /// `create_board`, `check_board_slug`: a live board has the slug
    /// (COLLIERY-T-0255). Two live boards cannot have the same slug: a
    /// board is addressed by its slug. Carries the board that has it.
    #[error(
        "The live board {board_name:?} has the slug {slug:?}. Two live boards cannot have the \
         same slug. Send a different slug."
    )]
    SlugTaken {
        slug: String,
        board_id: Uuid,
        board_name: String,
    },
    /// `create_board`: the prefix does not match
    /// [`kairos_core::short_code::PREFIX_RULE`] (COLLIERY-T-3099).
    #[error(
        "The prefix {0:?} is not correct. A board prefix must match {rule}: a capital letter, \
         then 1 to 9 capital letters or digits. Send a different code_prefix.",
        rule = kairos_core::short_code::PREFIX_RULE
    )]
    InvalidCodePrefix(String),
    /// `create_board`: a live board of the same level has the prefix
    /// (COLLIERY-T-3099). The level of a board gives the types that it
    /// holds, and each pair (prefix, type) is unique among the live boards,
    /// so that a code names one board. Carries the board that has it.
    #[error(
        "The live board {board_slug:?} has the prefix {code_prefix:?} for {}. Two live \
         boards cannot have the same prefix for the same type. Send a different code_prefix.",
        held_types(*level)
    )]
    CodePrefixTaken {
        code_prefix: String,
        level: BoardLevel,
        board_id: Uuid,
        board_name: String,
        board_slug: String,
    },
    /// No `system_board_defaults` row is seeded for this level.
    #[error("The table system_board_defaults has no row for the level {0}.")]
    MissingDefaults(BoardLevel),
    /// The seeded `system_board_defaults` row is malformed.
    #[error("The row of system_board_defaults for the level {level} is not correct. {source}")]
    InvalidDefaults {
        level: BoardLevel,
        source: rules::DefaultConfigError,
    },
    /// The requested item move is not allowed by the board's transition
    /// graph; carries the allowed target columns (S-0006 REQ-1.4).
    #[error(transparent)]
    Transition(#[from] rules::TransitionError),
    /// A board configuration rule was violated.
    #[error(transparent)]
    Rule(#[from] rules::ColumnRuleError),
    /// The board policy `parent_gate` (KAIROS-T-0641,
    /// [`crate::board_policy`]): the task goes into a claims column, and its
    /// parent initiative is not active.
    ///
    /// KAIROS-T-0676: when the initiative has no owner and its board has
    /// the policy owner_gate, the text names both steps in one refusal.
    #[error(
        "{task} cannot move to {to_column}. Its initiative {initiative} is in \
         {initiative_column}. A task moves to {to_column} only while its initiative is in \
         Active or Monitoring. {fix}",
        fix = parent_fix(initiative, *owner_needed)
    )]
    ParentNotActive {
        task: String,
        to_column: String,
        initiative: String,
        initiative_column: String,
        /// The initiative has no owner, and its board has owner_gate.
        owner_needed: bool,
        board_id: Uuid,
    },
    /// The board policy `owner_gate` (KAIROS-T-0643,
    /// [`crate::board_policy`]): the initiative goes into its Active column,
    /// and it has no owner.
    #[error(
        "{initiative} has no owner. An initiative moves to {to_column} only with an owner. \
         Claim it first: claim_item. Or hand it to a member of the board: hand_off_item."
    )]
    OwnerRequired {
        initiative: String,
        to_column: String,
        board_id: Uuid,
    },
    /// The board policy `blockers_gate` (KAIROS-T-0565,
    /// [`crate::board_policy`]): the task goes into a claims column or a
    /// done column, and it has open blockers.
    #[error(
        "{task} cannot move to {to_column}. These items block it: {}. The board policy \
         blockers_gate refuses this move. Complete each blocker, or remove its blocks link: \
         unlink_items. Then move the task.",
        crate::board_policy::blockers_text(blockers)
    )]
    Blocked {
        task: String,
        to_column: String,
        blockers: Vec<crate::board_policy::OpenBlocker>,
        board_id: Uuid,
    },
    /// `move_task` (KAIROS-T-0564): the task is in a done column. A done
    /// task does not go live on another board by a move.
    #[error(
        "{task} is in the done column {column}. A done task does not move to another board. \
         Reopen it first: reopen_item. Then move it."
    )]
    TaskDone { task: String, column: String },
    /// [`reopen_task`] (KAIROS-T-0564): the task is not in a done column.
    #[error(
        "{task} is in the column {column}, and that column is not done. You can reopen only a \
         task in a done column."
    )]
    TaskNotDone { task: String, column: String },
    /// [`reopen_task`]: each live column of the board is done, so the task
    /// has no column to go to.
    #[error(
        "The board of {task} has no column that is not done, so Kairos cannot reopen the task. \
         An admin of the board must add a column first."
    )]
    NoOpenColumn { task: String, board_id: Uuid },
    /// [`move_task_back`] (KAIROS-T-0774): no column of the board leads
    /// into the column of the item (it is the entry column).
    #[error(
        "{item} is in the column {column}, and no column of its board comes before it. \
         There is no column to move it back to."
    )]
    NoColumnBack { item: String, column: String },
    /// [`move_initiative_back`] (KAIROS-T-0775): the item is in a done
    /// column.
    #[error("{item} is in the done column {column}. A done item does not move back.")]
    DoneItemBack { item: String, column: String },
    /// Any other database error.
    #[error("The database gave an error: {0}.")]
    Database(#[from] DieselError),
}

/// The fix of [`BoardError::ParentNotActive`] (KAIROS-T-0676).
fn parent_fix(initiative: &str, owner_needed: bool) -> String {
    if owner_needed {
        format!(
            "{initiative} also has no owner, and an initiative moves to Active only with an \
             owner. Become its owner and move it in one call: transition_item {initiative} \
             Active with claim: true. Or claim it first: claim_item. Then move the task."
        )
    } else {
        format!("Move {initiative} to Active first: transition_item. Then move the task.")
    }
}

/// Insert one `activity_log` row (current tenant schema). A
/// `board_config` row of a board also emits `board_configured`
/// (KAIROS-T-0574): each configuration write of a board logs here.
fn log_activity(
    conn: &mut PgConnection,
    actor_id: Uuid,
    action: ActivityAction,
    entity_id: Option<Uuid>,
    entity_type: &str,
    details: String,
) -> Result<(), DieselError> {
    if action == ActivityAction::BoardConfig
        && entity_type == "board"
        && let Some(board_id) = entity_id
    {
        crate::events::emit_board_configured(
            conn,
            board_id,
            actor_id,
            crate::events::board_config_change(&details),
        )?;
    }
    diesel::insert_into(crate::schema::activity_log::table)
        .values(NewActivityLogEntry {
            actor_id,
            action,
            entity_id,
            entity_type: Some(entity_type.to_string()),
            details,
        })
        .execute(conn)?;
    Ok(())
}

/// Load a board's LIVE columns and the transition edges between them, as
/// core rule inputs. Errors with [`BoardError::BoardNotFound`] if the board
/// does not exist or is soft-deleted.
///
/// A removed column (KAIROS-T-0161) is not part of the board any more, so
/// it must not reach the rules: it would render, it would be offered as a
/// transition target, and `check_add_column` would refuse its name to the
/// admin who just removed it. Its edges are still in `board_transitions` —
/// the `ON DELETE CASCADE` that used to sweep them away never fires on a
/// soft delete — so they are **filtered here** against the live column set
/// rather than deleted. That is deliberate: removing a column no longer
/// destroys the board's wiring, so a future restore has something to
/// restore to.
fn load_board_rules(
    conn: &mut PgConnection,
    board_id: Uuid,
) -> Result<(Vec<rules::Column>, Vec<rules::Transition>), BoardError> {
    use crate::schema::{board_columns, board_transitions, boards};

    let board_exists: Option<Uuid> = boards::table
        .filter(boards::id.eq(board_id))
        .filter(boards::deleted_at.is_null())
        .select(boards::id)
        .first(conn)
        .optional()?;
    if board_exists.is_none() {
        return Err(BoardError::BoardNotFound(board_id));
    }

    let columns: Vec<rules::Column> = board_columns::table
        .filter(board_columns::board_id.eq(board_id))
        .filter(board_columns::deleted_at.is_null())
        .order(board_columns::position.asc())
        .select((
            board_columns::id,
            board_columns::name,
            board_columns::position,
        ))
        .load::<(Uuid, String, i32)>(conn)?
        .into_iter()
        .map(|(id, name, position)| rules::Column { id, name, position })
        .collect();

    let live: std::collections::HashSet<Uuid> = columns.iter().map(|c| c.id).collect();
    let transitions: Vec<rules::Transition> = board_transitions::table
        .filter(board_transitions::board_id.eq(board_id))
        .select((
            board_transitions::from_column_id,
            board_transitions::to_column_id,
        ))
        .load::<(Uuid, Uuid)>(conn)?
        .into_iter()
        .filter(|(from, to)| live.contains(from) && live.contains(to))
        .map(|(from_column_id, to_column_id)| rules::Transition {
            from_column_id,
            to_column_id,
        })
        .collect();

    Ok((columns, transitions))
}

fn column_name(columns: &[rules::Column], id: Uuid) -> Result<String, BoardError> {
    columns
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.name.clone())
        .ok_or(BoardError::ColumnNotFound(id))
}

// ---------------------------------------------------------------------------
// The team of a board (COLLIERY-T-0240, T-0241, T-0243)
// ---------------------------------------------------------------------------

/// Lock the row of a team until the transaction ends, and return the name
/// of the team. `None` when the team does not exist or is deleted.
///
/// Each function that counts the delivery boards of a team takes this lock
/// first. Two of them cannot then count at the same time and each write.
/// The slug of the team of a strategy or initiative board:
/// `<level>-<board slug>` (KAIROS-T-0440), cut to the 63 characters of a
/// slug, with `-2`, `-3`, … when a live team has it.
pub fn board_team_slug(
    conn: &mut PgConnection,
    level: BoardLevel,
    board_slug: &str,
) -> Result<String, DieselError> {
    use crate::schema::teams::dsl;
    let base: String = format!("{level}-{board_slug}").chars().take(60).collect();
    let base = base.trim_end_matches('-').to_string();
    let mut candidate = base.clone();
    for n in 2.. {
        let taken: Option<Uuid> = dsl::teams
            .filter(dsl::slug.eq(&candidate))
            .filter(dsl::deleted_at.is_null())
            .select(dsl::id)
            .first(conn)
            .optional()?;
        if taken.is_none() {
            break;
        }
        candidate = format!("{base}-{n}");
    }
    Ok(candidate)
}

/// Make the empty team of a new strategy or initiative board, with its
/// charter (KAIROS-T-0440). It has the name of the board.
fn create_board_team(
    conn: &mut PgConnection,
    level: BoardLevel,
    board_name: &str,
    board_slug: &str,
    actor: Option<Uuid>,
) -> Result<Uuid, BoardError> {
    use crate::models::teams::{NewTeam, Team};
    let slug = board_team_slug(conn, level, board_slug)?;
    let team: Team = diesel::insert_into(crate::schema::teams::table)
        .values(NewTeam {
            name: board_name.to_string(),
            slug: slug.clone(),
            team_type: crate::models::enums::TeamType::StreamAligned,
        })
        .returning(Team::as_returning())
        .get_result(conn)?;
    let actor_id = actor.unwrap_or_else(Uuid::nil);
    crate::team_pages::seed_team_charter(conn, team.id, actor_id)?;
    if let Some(actor_id) = actor {
        log_activity(
            conn,
            actor_id,
            ActivityAction::Create,
            Some(team.id),
            "team",
            format!("team:{slug} for board:{board_slug} level:{level}"),
        )?;
    }
    Ok(team.id)
}

fn lock_team(conn: &mut PgConnection, team_id: Uuid) -> Result<Option<String>, DieselError> {
    use crate::schema::teams::dsl;
    // The row of a deleted team is locked too: a lock is about the row,
    // and not about the state of the team.
    let team: Option<(String, Option<chrono::DateTime<chrono::Utc>>)> = dsl::teams
        .filter(dsl::id.eq(team_id))
        .select((dsl::name, dsl::deleted_at))
        .for_update()
        .first(conn)
        .optional()?;
    Ok(team.and_then(|(name, deleted_at)| deleted_at.is_none().then_some(name)))
}

/// The name of the partial unique index on the slug of a live board
/// (COLLIERY-T-0255, migration `boards_live_slug_uniqueness`).
const LIVE_SLUG_INDEX: &str = "boards_live_slug_key";

/// True for the refusal of the database that the index of the slug gives.
fn is_slug_violation(e: &DieselError) -> bool {
    matches!(
        e,
        DieselError::DatabaseError(diesel::result::DatabaseErrorKind::UniqueViolation, info)
            if info.constraint_name() == Some(LIVE_SLUG_INDEX)
    )
}

/// The live board that has a slug, if one has it. `except` is the board of
/// an update: a board is not in conflict with itself.
fn live_board_with_slug(
    conn: &mut PgConnection,
    slug: &str,
    except: Option<Uuid>,
) -> Result<Option<Board>, DieselError> {
    use crate::schema::boards::dsl;
    let mut query = dsl::boards
        .filter(dsl::slug.eq(slug))
        .filter(dsl::deleted_at.is_null())
        .select(Board::as_select())
        .into_boxed();
    if let Some(except) = except {
        query = query.filter(dsl::id.ne(except));
    }
    query.first(conn).optional()
}

/// Refuse a slug that a live board has (COLLIERY-T-0255), with
/// [`BoardError::SlugTaken`], which names that board. For the create of a
/// board, and for an update that sends a slug (`except` is the board of
/// the update).
///
/// The check gives the refusal that a person can read. The index
/// `boards_live_slug_key` is the rule: two writes at the same time can each
/// pass this check, and the index refuses the second.
/// [`slug_violation`] gives that refusal the same form.
pub fn check_board_slug(
    conn: &mut PgConnection,
    slug: &str,
    except: Option<Uuid>,
) -> Result<(), BoardError> {
    match live_board_with_slug(conn, slug, except)? {
        Some(board) => Err(BoardError::SlugTaken {
            slug: slug.to_string(),
            board_id: board.id,
            board_name: board.name,
        }),
        None => Ok(()),
    }
}

/// The error of a write of a board, with the refusal of the index of the
/// slug as [`BoardError::SlugTaken`] (COLLIERY-T-0255). Each other error
/// stays as it is.
///
/// Call it when the failed statement is rolled back: after the transaction
/// of the write, or after a statement that is in no transaction. It reads
/// the board that has the slug.
pub fn slug_violation(
    conn: &mut PgConnection,
    slug: &str,
    except: Option<Uuid>,
    e: DieselError,
) -> BoardError {
    if !is_slug_violation(&e) {
        return BoardError::Database(e);
    }
    match check_board_slug(conn, slug, except) {
        Err(taken) => taken,
        // The board that had the slug is not there now. The caller can
        // send the write again.
        Ok(()) => BoardError::Database(e),
    }
}

/// The live delivery boards of a team, oldest first. One, by the rule. Old
/// data can have more (COLLIERY-T-0240).
fn live_delivery_boards(conn: &mut PgConnection, team_id: Uuid) -> Result<Vec<Board>, DieselError> {
    use crate::schema::boards::dsl;
    dsl::boards
        .filter(dsl::team_id.eq(team_id))
        .filter(dsl::board_level.eq(BoardLevel::Delivery))
        .filter(dsl::deleted_at.is_null())
        .order((dsl::created_at.asc(), dsl::id.asc()))
        .select(Board::as_select())
        .load(conn)
}

/// The live ADR boards of a team, oldest first. One at most, by the rule
/// (COLLIERY-T-3102).
fn live_adr_boards(conn: &mut PgConnection, team_id: Uuid) -> Result<Vec<Board>, DieselError> {
    use crate::schema::boards::dsl;
    dsl::boards
        .filter(dsl::team_id.eq(team_id))
        .filter(dsl::board_level.eq(BoardLevel::Adr))
        .filter(dsl::deleted_at.is_null())
        .order((dsl::created_at.asc(), dsl::id.asc()))
        .select(Board::as_select())
        .load(conn)
}

/// Each live board of a team, for the delete of the team: the delivery
/// boards (COLLIERY-T-0250), then the ADR board (COLLIERY-T-3102). The
/// delete of a team removes each of them, and each must be empty.
///
/// Call it in the transaction that deletes the team. It locks the row of
/// the team, so a create of a board for the team cannot run between the
/// read and the delete.
pub fn boards_for_team_delete(
    conn: &mut PgConnection,
    team_id: Uuid,
) -> Result<Vec<Board>, DieselError> {
    lock_team(conn, team_id)?;
    let mut boards = live_delivery_boards(conn, team_id)?;
    boards.extend(live_adr_boards(conn, team_id)?);
    Ok(boards)
}

/// The live delivery boards of a team, for the delete of the team
/// (COLLIERY-T-0250), oldest first. The delete of a team removes each of
/// them, and old data can have more than one (COLLIERY-T-0240).
///
/// Call it in the transaction that deletes the team. It locks the row of
/// the team, so a create of a board for the team cannot run between the
/// read and the delete.
pub fn delivery_boards_for_team_delete(
    conn: &mut PgConnection,
    team_id: Uuid,
) -> Result<Vec<Board>, DieselError> {
    lock_team(conn, team_id)?;
    live_delivery_boards(conn, team_id)
}

/// A team with 2 or more live delivery boards (COLLIERY-T-0250): one row
/// of [`teams_with_several_delivery_boards`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeveralDeliveryBoards {
    pub team_id: Uuid,
    pub team_name: String,
    pub team_slug: String,
    /// `true` for a deleted team. Its boards are live: a delete of the team
    /// before COLLIERY-T-0250 left them.
    pub team_deleted: bool,
    /// The live delivery boards of the team, oldest first. 2 or more.
    pub boards: Vec<Board>,
}

/// Each team with 2 or more live delivery boards, by the slug of the team
/// (COLLIERY-T-0250). The rule is one board (COLLIERY-T-0240), and only
/// old data has more. A deleted team is in the list too.
///
/// It only reads, and it takes no lock.
pub fn teams_with_several_delivery_boards(
    conn: &mut PgConnection,
) -> Result<Vec<SeveralDeliveryBoards>, DieselError> {
    use crate::schema::boards::dsl;
    use crate::schema::teams::dsl as teams_dsl;
    let boards: Vec<Board> = dsl::boards
        .filter(dsl::team_id.is_not_null())
        .filter(dsl::board_level.eq(BoardLevel::Delivery))
        .filter(dsl::deleted_at.is_null())
        .order((dsl::created_at.asc(), dsl::id.asc()))
        .select(Board::as_select())
        .load(conn)?;
    let mut by_team: HashMap<Uuid, Vec<Board>> = HashMap::new();
    for board in boards {
        if let Some(team_id) = board.team_id {
            by_team.entry(team_id).or_default().push(board);
        }
    }
    by_team.retain(|_, boards| boards.len() > 1);
    let teams: Vec<(Uuid, String, String, Option<chrono::DateTime<chrono::Utc>>)> =
        teams_dsl::teams
            .filter(teams_dsl::id.eq_any(by_team.keys().copied().collect::<Vec<_>>()))
            .order((teams_dsl::slug.asc(), teams_dsl::id.asc()))
            .select((
                teams_dsl::id,
                teams_dsl::name,
                teams_dsl::slug,
                teams_dsl::deleted_at,
            ))
            .load(conn)?;
    Ok(teams
        .into_iter()
        .filter_map(|(team_id, team_name, team_slug, deleted_at)| {
            Some(SeveralDeliveryBoards {
                team_id,
                team_name,
                team_slug,
                team_deleted: deleted_at.is_some(),
                boards: by_team.remove(&team_id)?,
            })
        })
        .collect())
}

/// Refuse the delete of the only delivery board of a team
/// (COLLIERY-T-0241): [`BoardError::LastDeliveryBoard`]. A team always has
/// a delivery board, because the board gives a task its team
/// (COLLIERY-T-0216) and receives the requests to the team
/// (COLLIERY-T-0218).
///
/// These deletes are not refused:
///
/// - a board of the organization, which has no delivery team,
/// - a delivery board with no team, or with a deleted team (old data),
/// - one of the two delivery boards of a team (old data, COLLIERY-T-0240).
///
/// The delete of a team does not call this. It removes the team and each
/// delivery board of the team together
/// ([`delivery_boards_for_team_delete`], COLLIERY-T-0250), so no team is
/// left with no board.
///
/// Call it in the transaction that deletes the board. It locks the row of
/// the team, so two deletes cannot each see the board of the other.
pub fn check_board_delete(conn: &mut PgConnection, board: &Board) -> Result<(), BoardError> {
    let (BoardLevel::Delivery, Some(team_id)) = (board.board_level, board.team_id) else {
        return Ok(());
    };
    let Some(team_name) = lock_team(conn, team_id)? else {
        return Ok(());
    };
    let others = live_delivery_boards(conn, team_id)?
        .into_iter()
        .filter(|other| other.id != board.id)
        .count();
    if others == 0 {
        return Err(BoardError::LastDeliveryBoard {
            board_id: board.id,
            team_id,
            team_name,
        });
    }
    Ok(())
}

/// Refuse a change of the team of a board (COLLIERY-T-0243):
/// [`BoardError::BoardTeamIsFixed`]. The team of a board never changes. The
/// tasks of a board have the team of the board (COLLIERY-T-0216), and a
/// task goes to a different team when it moves to the board of that team.
///
/// `sent` is the `team_id` of the update: `None` when the update has no
/// `team_id`, `Some(None)` for a null. A `team_id` equal to the team of
/// the board is accepted and changes nothing, so a client can send back
/// the `team_id` that it read.
pub fn check_board_team(board: &Board, sent: Option<Option<Uuid>>) -> Result<(), BoardError> {
    match sent {
        Some(team_id) if team_id != board.team_id => Err(BoardError::BoardTeamIsFixed {
            board_id: board.id,
            team_id: board.team_id,
        }),
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// The prefix of a board (COLLIERY-T-3099)
// ---------------------------------------------------------------------------

/// The prefix of a new board: the value that an admin sent, or a prefix
/// from the slug of the board for an entry point that has no admin to
/// choose (a SCIM group, the demo seed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodePrefix<'a> {
    /// The prefix that the caller sent. It must match
    /// [`kairos_core::short_code::PREFIX_RULE`], and no live board of the
    /// same level can have it.
    Given(&'a str),
    /// [`free_code_prefix`] of the slug of the board.
    FromSlug,
}

/// The item types that a board of `level` holds (COLLIERY-T-3099). The sets
/// of the levels do not overlap, so a unique (prefix, level) of the live
/// boards gives a unique (prefix, type).
///
/// A document of a board of each level takes the prefix of its board. The
/// rule counts the documents for the delivery boards only: a document of a
/// different board shares the sequence of its prefix, so its code is
/// unique.
pub fn level_item_types(level: BoardLevel) -> &'static [ItemType] {
    match level {
        BoardLevel::Strategy => &[ItemType::Strategy],
        BoardLevel::Initiative => &[ItemType::Initiative],
        BoardLevel::Delivery => &[ItemType::Task, ItemType::Document],
        BoardLevel::Adr => &[ItemType::Adr],
    }
}

/// The words for the types of [`level_item_types`], for a refusal.
fn held_types(level: BoardLevel) -> &'static str {
    match level {
        BoardLevel::Strategy => "strategies",
        BoardLevel::Initiative => "initiatives",
        BoardLevel::Delivery => "tasks and documents",
        BoardLevel::Adr => "ADRs",
    }
}

/// The name of the partial unique index on (prefix, level) of a live board
/// (migration `board_code_prefixes`).
const LIVE_CODE_PREFIX_INDEX: &str = "boards_live_code_prefix_key";

/// The live board of `level` that has `prefix`, if one has it.
fn live_board_with_prefix(
    conn: &mut PgConnection,
    prefix: &str,
    level: BoardLevel,
) -> Result<Option<Board>, DieselError> {
    use crate::schema::boards::dsl;
    dsl::boards
        .filter(dsl::code_prefix.eq(prefix))
        .filter(dsl::board_level.eq(level))
        .filter(dsl::deleted_at.is_null())
        .select(Board::as_select())
        .first(conn)
        .optional()
}

/// Refuse a prefix for a new board of `level` (COLLIERY-T-3099): a prefix
/// that does not match the rule ([`BoardError::InvalidCodePrefix`]), or a
/// prefix that a live board of the same level has
/// ([`BoardError::CodePrefixTaken`], which names that board).
///
/// The index `boards_live_code_prefix_key` is the rule for two creates at
/// the same time, and [`create_board`] gives its refusal the same form.
pub fn check_code_prefix(
    conn: &mut PgConnection,
    prefix: &str,
    level: BoardLevel,
) -> Result<(), BoardError> {
    if !short_code::is_valid_prefix(prefix) {
        return Err(BoardError::InvalidCodePrefix(prefix.to_string()));
    }
    match live_board_with_prefix(conn, prefix, level)? {
        Some(board) => Err(BoardError::CodePrefixTaken {
            code_prefix: prefix.to_string(),
            level,
            board_id: board.id,
            board_name: board.name,
            board_slug: board.slug,
        }),
        None => Ok(()),
    }
}

/// A prefix for a new board of `level` from `slug`, that no live board of
/// that level has: [`kairos_core::short_code::prefix_from_slug`], with a
/// number at the end when a board has it (`WEB`, `WEB2`, `WEB3`, ...). The
/// rule of the migration `board_code_prefixes` for a board with no Metis
/// footer.
pub fn free_code_prefix(
    conn: &mut PgConnection,
    slug: &str,
    level: BoardLevel,
) -> Result<String, DieselError> {
    let base = short_code::prefix_from_slug(slug);
    let mut candidate = base.clone();
    let mut n = 2;
    while live_board_with_prefix(conn, &candidate, level)?.is_some() {
        candidate = short_code::numbered_prefix(&base, n);
        n += 1;
    }
    Ok(candidate)
}

// ---------------------------------------------------------------------------
// Board creation (defaults seeding, KAIROS-A-0002)
// ---------------------------------------------------------------------------

/// Which seeded columns start with the done flag (KAIROS-T-0080): the
/// terminal column of each workflow level, and both resting states for
/// ADRs (a superseded decision is as finished as a decided one). Applies
/// to the system defaults only — admins own the flag afterwards.
fn seeded_done_column(level: BoardLevel, name: &str) -> bool {
    match level {
        BoardLevel::Strategy | BoardLevel::Initiative | BoardLevel::Delivery => name == "Completed",
        BoardLevel::Adr => matches!(name, "Decided" | "Superseded"),
    }
}

/// Which seeded columns hold claims (KAIROS-T-0359): the Active column of
/// a delivery board. A task that a person moves there gets a claim for the
/// person ([`crate::task_claims`]). Applies to the system defaults only —
/// admins own the flag afterwards.
fn seeded_claims_column(level: BoardLevel, name: &str) -> bool {
    level == BoardLevel::Delivery && name == "Active"
}

/// Which seeded columns keep claims (KAIROS-T-0529): the Blocked column of
/// a delivery board. A task with a claim keeps it there, and a task with
/// no claim gets none. Applies to the system defaults only.
fn seeded_keeps_claims_column(level: BoardLevel, name: &str) -> bool {
    level == BoardLevel::Delivery && name == "Blocked"
}

/// Create a board in the current tenant schema, seeding its columns and
/// transitions from the tenant's `public.system_board_defaults` row for
/// `level` — the ONE implementation of default-board seeding: tenant
/// provisioning ([`crate::tenant::provision_tenant`]) calls this for the
/// strategy/initiative/adr boards, and team/delivery-board creation reuses
/// it later with [`BoardLevel::Delivery`] and a `team_id`.
///
/// `actor`: `Some(user)` logs `action='create'` to `activity_log`; `None`
/// is for system provisioning (no user exists yet).
///
/// # Every board has a team (COLLIERY-T-0230)
///
/// The rule has two forms, and this function enforces the first:
///
/// - A DELIVERY board has a delivery team: a row in `teams`, and `team_id`
///   on the board. A delivery board with no team is refused with
///   [`BoardError::DeliveryBoardNeedsTeam`], before any row is written.
/// - A board of the ORGANIZATION (strategy, initiative, adr) has no row in
///   `teams` and no `team_id`. Its team is the list of the members of the
///   board. Nothing is checked for these levels, so tenant provisioning
///   creates them as before.
///
/// The check is here, and not in a route, because every entry point meets
/// here: `POST /api/boards`, `POST /api/teams`, SCIM group creation, the
/// demo seed and tenant provisioning. A new entry point cannot forget it.
///
/// The check is on create only. No migration and no database constraint
/// goes with it: a delivery board with no team can exist in old data, and
/// readers must continue to accept that row.
///
/// # A team has one delivery board (COLLIERY-T-0240, COLLIERY-T-0242)
///
/// - A delivery board for a team that has a LIVE delivery board is refused
///   with [`BoardError::TeamHasDeliveryBoard`], which names that board. A
///   deleted board does not count: it is not a board of the team any more.
/// - A strategy or initiative board has a team (KAIROS-T-0440,
///   KAIROS-A-0026): the one in the request, or its own empty team
///   `<level>-<slug>`, made with the board, with its charter.
///
/// # A team has at most one ADR board (COLLIERY-T-3102)
///
/// An ADR board can have a team: the board of the delivery ADRs of the
/// team. With no team, it is an ADR board of the organization.
///
/// - An ADR board for a team that has a live ADR board is refused with
///   [`BoardError::TeamHasAdrBoard`], which names that board.
/// - The prefix of a team ADR board is the prefix of the live delivery
///   board of the team. A different [`CodePrefix::Given`] is refused with
///   [`BoardError::TeamAdrBoardPrefix`], and [`CodePrefix::FromSlug`] takes
///   the prefix of the team.
///
/// The same lock of the row of the team makes two creates at the same time
/// give one ADR board.
///
/// # A live board has its slug alone (COLLIERY-T-0255)
///
/// A slug that a live board has is refused with [`BoardError::SlugTaken`],
/// which names that board. A deleted board does not keep its slug. The
/// index `boards_live_slug_key` is the rule for two creates at the same
/// time, and its refusal has the same form.
///
/// Two creates at the same time must not each see no board. The
/// transaction thus locks the row of the team (`FOR UPDATE`) before it
/// looks for a board, and the second create waits for the first. A lock,
/// and not a unique index: a tenant can have a team with two delivery
/// boards in old data, and the migration that adds the index fails on that
/// tenant.
///
/// # Each board has a prefix (COLLIERY-T-3099)
///
/// `code_prefix` gives the short-code prefix of the board, which never
/// changes. A [`CodePrefix::Given`] prefix that does not match the rule is
/// refused with [`BoardError::InvalidCodePrefix`]. A prefix that a live
/// board of the same level has is refused with
/// [`BoardError::CodePrefixTaken`], which names that board: each pair
/// (prefix, type) is unique among the live boards
/// ([`level_item_types`]). The index `boards_live_code_prefix_key` is the
/// rule for two creates at the same time. The create also makes the row of
/// `short_code_sequences` for each type of the board, if it is not there.
pub fn create_board(
    conn: &mut PgConnection,
    level: BoardLevel,
    name: &str,
    slug: &str,
    code_prefix: CodePrefix<'_>,
    team_id: Option<Uuid>,
    actor: Option<Uuid>,
) -> Result<Board, BoardError> {
    if level == BoardLevel::Delivery && team_id.is_none() {
        return Err(BoardError::DeliveryBoardNeedsTeam);
    }
    if let CodePrefix::Given(prefix) = code_prefix
        && !short_code::is_valid_prefix(prefix)
    {
        return Err(BoardError::InvalidCodePrefix(prefix.to_string()));
    }
    let mut chosen_prefix = String::new();
    let created = conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::system_board_defaults;
        use crate::schema::{board_columns, board_transitions, boards};

        // COLLIERY-T-0255: two live boards cannot have the same slug.
        check_board_slug(conn, slug, None)?;

        // KAIROS-T-0440 (KAIROS-A-0026): a strategy or initiative board has a
        // team. With no team in the request, the board gets its own empty
        // team, `<level>-<slug>`, with its charter; an admin adds people.
        let team_id = match (level, team_id) {
            (BoardLevel::Strategy | BoardLevel::Initiative, None) => {
                Some(create_board_team(conn, level, name, slug, actor)?)
            }
            (_, team_id) => team_id,
        };

        // The prefix of the team, for a team ADR board (COLLIERY-T-3102).
        let mut team_prefix: Option<String> = None;
        if let Some(team_id) = team_id {
            lock_team(conn, team_id)?;
            let delivery = live_delivery_boards(conn, team_id)?.into_iter().next();
            match level {
                BoardLevel::Adr => {
                    if let Some(board) = live_adr_boards(conn, team_id)?.into_iter().next() {
                        return Err(BoardError::TeamHasAdrBoard {
                            team_id,
                            board_id: board.id,
                            board_name: board.name,
                            board_slug: board.slug,
                        });
                    }
                    team_prefix = delivery.map(|board| board.code_prefix);
                }
                BoardLevel::Strategy | BoardLevel::Initiative => {}
                _ => {
                    if let Some(board) = delivery {
                        return Err(BoardError::TeamHasDeliveryBoard {
                            team_id,
                            board_id: board.id,
                            board_name: board.name,
                            board_slug: board.slug,
                        });
                    }
                }
            }
        }

        // COLLIERY-T-3099: the prefix of the board. A team ADR board has the
        // prefix of the delivery board of its team (COLLIERY-T-3102).
        chosen_prefix = match (code_prefix, &team_prefix) {
            (CodePrefix::Given(prefix), Some(expected)) if prefix != expected => {
                return Err(BoardError::TeamAdrBoardPrefix {
                    expected: expected.clone(),
                    given: prefix.to_string(),
                });
            }
            (CodePrefix::Given(prefix), _) => prefix.to_string(),
            (CodePrefix::FromSlug, Some(expected)) => expected.clone(),
            (CodePrefix::FromSlug, None) => free_code_prefix(conn, slug, level)?,
        };
        check_code_prefix(conn, &chosen_prefix, level)?;

        let defaults: SystemBoardDefault = system_board_defaults::table
            .filter(system_board_defaults::board_level.eq(level))
            .first(conn)
            .optional()?
            .ok_or(BoardError::MissingDefaults(level))?;
        let config = rules::parse_default_config(&defaults.columns, &defaults.transitions)
            .map_err(|source| BoardError::InvalidDefaults { level, source })?;

        let board: Board = diesel::insert_into(boards::table)
            .values(NewBoard {
                name: name.to_string(),
                slug: slug.to_string(),
                board_level: level,
                team_id,
                code_prefix: chosen_prefix.clone(),
            })
            .returning(Board::as_returning())
            .get_result(conn)?;
        for item_type in level_item_types(level) {
            crate::items::ensure_code_sequence(conn, &board.code_prefix, *item_type)?;
        }

        let mut column_ids: HashMap<&str, Uuid> = HashMap::new();
        for (position, column) in config.columns.iter().enumerate() {
            let created: BoardColumn = diesel::insert_into(board_columns::table)
                .values(NewBoardColumn {
                    board_id: board.id,
                    name: column.clone(),
                    position: position as i32,
                    is_done: seeded_done_column(level, column),
                    claims: seeded_claims_column(level, column),
                    keeps_claims: seeded_keeps_claims_column(level, column),
                })
                .returning(BoardColumn::as_returning())
                .get_result(conn)?;
            column_ids.insert(column.as_str(), created.id);
        }

        for (from, to) in &config.transitions {
            // parse_default_config validated that every transition endpoint
            // is a listed column, so these lookups cannot miss.
            diesel::insert_into(board_transitions::table)
                .values(NewBoardTransition {
                    board_id: board.id,
                    from_column_id: column_ids[from.as_str()],
                    to_column_id: column_ids[to.as_str()],
                })
                .execute(conn)?;
        }

        if let Some(actor_id) = actor {
            log_activity(
                conn,
                actor_id,
                ActivityAction::Create,
                Some(board.id),
                "board",
                format!("board:{slug} level:{level}"),
            )?;
        }
        Ok(board)
    });
    // A create at the same time got the slug or the prefix first: the index
    // refused this one. The transaction is rolled back, so the read is
    // permitted.
    created.map_err(|e| match e {
        BoardError::Database(db) if is_code_prefix_violation(&db) => {
            match check_code_prefix(conn, &chosen_prefix, level) {
                Err(taken) => taken,
                Ok(()) => BoardError::Database(db),
            }
        }
        BoardError::Database(db) => slug_violation(conn, slug, None, db),
        e => e,
    })
}

/// True for the refusal of the database that the index of the prefix
/// gives.
fn is_code_prefix_violation(e: &DieselError) -> bool {
    matches!(
        e,
        DieselError::DatabaseError(diesel::result::DatabaseErrorKind::UniqueViolation, info)
            if info.constraint_name() == Some(LIVE_CODE_PREFIX_INDEX)
    )
}

// ---------------------------------------------------------------------------
// Item transitions (KAIROS-A-0002 existence check; A-0004 audit row)
// ---------------------------------------------------------------------------

/// Validate a move against the board's transition graph and return the
/// `(from, to)` column names for the audit details.
fn validate_transition(
    conn: &mut PgConnection,
    entity_type: &'static str,
    board_id: Uuid,
    from_column_id: Uuid,
    to_column_id: Uuid,
) -> Result<(String, String), BoardError> {
    let (columns, transitions) = load_board_rules(conn, board_id)?;
    if let Err(e) = rules::can_transition(&columns, &transitions, from_column_id, to_column_id) {
        return Err(name_dead_end(conn, entity_type, e));
    }
    Ok((
        column_name(&columns, from_column_id)?,
        column_name(&columns, to_column_id)?,
    ))
}

/// KAIROS-T-0675: a refusal out of a column with no transition says the
/// way out. A task in a done column comes back by `reopen_item`
/// (KAIROS-A-0048); for a different item the text says that the reopen
/// does not apply.
fn name_dead_end(
    conn: &mut PgConnection,
    entity_type: &'static str,
    error: rules::TransitionError,
) -> BoardError {
    match error {
        rules::TransitionError::NotAllowed {
            from,
            to,
            allowed_targets,
            route,
        } if allowed_targets.is_empty() => {
            let done = match crate::notifications::column_is_done(conn, from.id) {
                Ok(done) => done,
                Err(e) => return e.into(),
            };
            let dead_end = if entity_type == "task" && done {
                rules::DeadEnd::DoneTask
            } else {
                rules::DeadEnd::NoReopen { entity_type }
            };
            rules::TransitionError::NotAllowed {
                from,
                to,
                allowed_targets,
                route: Box::new(rules::Route { dead_end, ..*route }),
            }
            .into()
        }
        other => other.into(),
    }
}

/// The refusal for an item that is not in the column of the read any more
/// (KAIROS-T-0534): the move from the column it is in now, with the
/// targets from there.
fn moved_meanwhile(
    conn: &mut PgConnection,
    entity_type: &'static str,
    board_id: Uuid,
    now_column_id: Uuid,
    to_column_id: Uuid,
) -> BoardError {
    let (columns, transitions) = match load_board_rules(conn, board_id) {
        Ok(rules) => rules,
        Err(e) => return e,
    };
    let column = |id: Uuid| {
        columns
            .iter()
            .find(|c| c.id == id)
            .map(|c| rules::ColumnRef {
                id: c.id,
                name: c.name.clone(),
            })
    };
    match (column(now_column_id), column(to_column_id)) {
        (Some(from), Some(to)) => name_dead_end(
            conn,
            entity_type,
            rules::TransitionError::NotAllowed {
                from,
                to,
                allowed_targets: rules::allowed_targets(&columns, &transitions, now_column_id),
                route: Box::new(rules::Route {
                    path: rules::shortest_path(&columns, &transitions, now_column_id, to_column_id),
                    dead_end: rules::DeadEnd::Unknown,
                }),
            },
        ),
        (None, _) => rules::TransitionError::UnknownFromColumn(now_column_id).into(),
        (_, None) => rules::TransitionError::UnknownToColumn(to_column_id).into(),
    }
}

/// The tail of a column move of an item on its board, in the transaction
/// of the move, after the write of the column: the shared path of a
/// transition (`transition_item_fn!`) and of a reopen ([`reopen_task`]).
/// `from` and `to` are the column ids and names; `claim_reason` names the
/// move on a `release` row.
fn after_column_move(
    conn: &mut PgConnection,
    entity_type: &'static str,
    item_id: Uuid,
    (from_column_id, from_name): (Uuid, &str),
    (to_column_id, to_name): (Uuid, &str),
    actor_id: Uuid,
    claim_reason: &str,
) -> Result<(), BoardError> {
    log_activity(
        conn,
        actor_id,
        ActivityAction::Transition,
        Some(item_id),
        entity_type,
        format!("column:{from_name}->{to_name}"),
    )?;
    // KAIROS-T-0381: an item that goes into a done column no longer
    // blocks. KAIROS-T-0568: an item that leaves a done column blocks
    // again. The cancel mark is still there here, so a cancelled blocker
    // sends no `blocked_again` (KAIROS-T-0567).
    let was_done = crate::notifications::column_is_done(conn, from_column_id)?;
    let is_done = crate::notifications::column_is_done(conn, to_column_id)?;
    if !was_done && is_done {
        crate::notifications::on_blockers_cleared(
            conn,
            &[item_id],
            crate::notifications::Cleared::Done,
            actor_id,
        )?;
    } else if was_done && !is_done {
        crate::notifications::on_blocker_reopened(conn, item_id, actor_id)?;
    }
    // KAIROS-T-0736: the watchers of the item.
    let event = if is_done {
        kairos_core::notifications::WatchEvent::Done
    } else {
        kairos_core::notifications::WatchEvent::Moved
    };
    crate::watches::on_watched(conn, item_id, event, Some(to_name), actor_id)?;
    // KAIROS-T-0359: a task in a claims column has a claim.
    if entity_type == "task" {
        crate::task_claims::after_column_change(
            conn,
            item_id,
            to_column_id,
            actor_id,
            claim_reason,
        )?;
        // KAIROS-T-0362: a move out of done ends the cancel mark.
        crate::task_cancellations::after_column_change(conn, item_id, to_column_id)?;
        // KAIROS-T-0385: the dispatch rules of the column.
        crate::dispatch::on_task_entered_column(conn, item_id, to_column_id, actor_id)?;
    }
    // KAIROS-T-0678: the cancel mark of an initiative ends in the same way.
    if entity_type == "initiative" {
        crate::task_cancellations::after_column_change(conn, item_id, to_column_id)?;
    }
    // KAIROS-T-0386: the GitHub write-back of its pull requests.
    crate::writeback::on_item_changed(conn, item_id)?;
    // KAIROS-T-0022: thin event (new column), delivered on commit.
    crate::events::emit_item_event_by_id(
        conn,
        crate::events::EventKind::ItemTransitioned,
        entity_type,
        item_id,
        actor_id,
    )?;
    Ok(())
}

/// Generate `transition_<entity>` for an item table with NOT NULL
/// `board_id`/`column_id` (strategies, initiatives, tasks): load the item's
/// board/column, validate via [`kairos_core::board::can_transition`], update
/// `column_id`, and append the `activity_log` transition row — one
/// transaction.
macro_rules! transition_item_fn {
    ($(#[$doc:meta])* $fn_name:ident, $table:ident, $entity_type:literal) => {
        $(#[$doc])*
        pub fn $fn_name(
            conn: &mut PgConnection,
            item_id: Uuid,
            to_column_id: Uuid,
            actor_id: Uuid,
        ) -> Result<(), BoardError> {
            conn.transaction::<_, BoardError, _>(|conn| {
                use crate::schema::$table::dsl;

                // KAIROS-T-0534: the lock holds a second move of the item
                // until this one commits. The second then reads the new
                // column.
                let placement: Option<(Uuid, Uuid)> = dsl::$table
                    .filter(dsl::id.eq(item_id))
                    .filter(dsl::deleted_at.is_null())
                    .select((dsl::board_id, dsl::column_id))
                    .for_update()
                    .first(conn)
                    .optional()?;
                let (board_id, from_column_id) = placement.ok_or(BoardError::ItemNotFound {
                    entity_type: $entity_type,
                    id: item_id,
                })?;

                let (from_name, to_name) =
                    validate_transition(conn, $entity_type, board_id, from_column_id, to_column_id)?;
                // KAIROS-T-0641, KAIROS-T-0565: the board policies
                // parent_gate and blockers_gate.
                if $entity_type == "task" {
                    crate::board_policy::check_task_move(conn, item_id, to_column_id)?;
                }
                // KAIROS-T-0643: the board policy owner_gate.
                if $entity_type == "initiative" {
                    crate::board_policy::check_owner(conn, item_id, to_column_id)?;
                }

                let updated = diesel::update(
                    dsl::$table
                        .filter(dsl::id.eq(item_id))
                        .filter(dsl::column_id.eq(from_column_id)),
                )
                .set((
                    dsl::column_id.eq(to_column_id),
                    dsl::updated_by.eq(actor_id),
                    dsl::updated_at.eq(diesel::dsl::now),
                ))
                .execute(conn)?;
                if updated == 0 {
                    let now: Uuid = dsl::$table
                        .filter(dsl::id.eq(item_id))
                        .select(dsl::column_id)
                        .first(conn)?;
                    return Err(moved_meanwhile(conn, $entity_type, board_id, now, to_column_id));
                }

                after_column_move(
                    conn,
                    $entity_type,
                    item_id,
                    (from_column_id, &from_name),
                    (to_column_id, &to_name),
                    actor_id,
                    "transition",
                )?;
                Ok(())
            })
        }
    };
}

transition_item_fn!(
    /// Move a strategy to another column of its board.
    transition_strategy,
    strategies,
    "strategy"
);
transition_item_fn!(
    /// Move an initiative to another column of its board.
    transition_initiative,
    initiatives,
    "initiative"
);
transition_item_fn!(
    /// Move a task to another column of its board.
    transition_task,
    tasks,
    "task"
);

// ---------------------------------------------------------------------------
// Reopening a done task (KAIROS-T-0564)
// ---------------------------------------------------------------------------

/// What [`reopen_task`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reopened {
    pub short_code: String,
    pub from_column: String,
    pub to_column: String,
    pub to_column_id: Uuid,
    /// The task had the cancel mark, and the reopen removed it.
    pub was_cancelled: bool,
}

/// Reopen a live task in a done column (completed or cancelled): it moves
/// to the first live column of its board that is not done, by position
/// (Backlog on a seeded delivery board). One transaction.
///
/// - The transition graph of the board does not apply. A done column has
///   no edge out on a seeded board; the reopen is the way out.
/// - The board policies `parent_gate` and `blockers_gate` apply to the
///   column, as for a transition (KAIROS-T-0641, KAIROS-T-0565).
/// - The rest is the path of a transition ([`after_column_move`]): a
///   `transition` activity row, `blocked_again` for the dependants (none
///   for a cancelled task, KAIROS-A-0038), the claim rule, the end of the
///   cancel mark, the dispatch rules, and `item_transitioned`.
///
/// Who may reopen is the rule of the caller (`transition_items`).
pub fn reopen_task(
    conn: &mut PgConnection,
    task_id: Uuid,
    actor_id: Uuid,
) -> Result<Reopened, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::{board_columns, tasks};

        // KAIROS-T-0534: the lock holds a second move of the task until
        // this one commits.
        let row: Option<(String, Uuid, Uuid)> = tasks::table
            .filter(tasks::id.eq(task_id))
            .filter(tasks::deleted_at.is_null())
            .select((tasks::short_code, tasks::board_id, tasks::column_id))
            .for_update()
            .first(conn)
            .optional()?;
        let (short_code, board_id, from_column_id) = row.ok_or(BoardError::ItemNotFound {
            entity_type: "task",
            id: task_id,
        })?;
        let (from_column, from_done): (String, bool) = board_columns::table
            .filter(board_columns::id.eq(from_column_id))
            .select((board_columns::name, board_columns::is_done))
            .first(conn)?;
        if !from_done {
            return Err(BoardError::TaskNotDone {
                task: short_code,
                column: from_column,
            });
        }
        let target: Option<(Uuid, String)> = board_columns::table
            .filter(board_columns::board_id.eq(board_id))
            .filter(board_columns::is_done.eq(false))
            .filter(board_columns::deleted_at.is_null())
            .order((board_columns::position.asc(), board_columns::id.asc()))
            .select((board_columns::id, board_columns::name))
            .first(conn)
            .optional()?;
        let (to_column_id, to_column) = target.ok_or_else(|| BoardError::NoOpenColumn {
            task: short_code.clone(),
            board_id,
        })?;
        // KAIROS-T-0641, KAIROS-T-0565: the first open column can hold
        // claims; the policies of a transition apply.
        crate::board_policy::check_task_move(conn, task_id, to_column_id)?;
        let was_cancelled = crate::task_cancellations::mark_of(conn, task_id)?.is_some();

        diesel::update(tasks::table.filter(tasks::id.eq(task_id)))
            .set((
                tasks::column_id.eq(to_column_id),
                tasks::updated_by.eq(actor_id),
                tasks::updated_at.eq(diesel::dsl::now),
            ))
            .execute(conn)?;
        after_column_move(
            conn,
            "task",
            task_id,
            (from_column_id, &from_column),
            (to_column_id, &to_column),
            actor_id,
            "reopen",
        )?;
        Ok(Reopened {
            short_code,
            from_column,
            to_column,
            to_column_id,
            was_cancelled,
        })
    })
}

// ---------------------------------------------------------------------------
// The tasks of an initiative that a team change leaves behind (KAIROS-T-0777)
// ---------------------------------------------------------------------------

/// One open task of an initiative that is not on the board of a team.
#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct TaskOffTeam {
    #[diesel(sql_type = diesel::sql_types::Text)]
    pub short_code: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    pub title: String,
    /// The slug of the board of the task now.
    #[diesel(sql_type = diesel::sql_types::Text)]
    pub board: String,
}

/// The open child tasks of the item (live, in a column that is not done)
/// whose board is not a board of the team `team_id`, by short code
/// (KAIROS-T-0777). Completed and cancelled tasks are not in the list:
/// they stay on their board.
pub fn tasks_off_team(
    conn: &mut PgConnection,
    item_id: Uuid,
    team_id: Uuid,
) -> Result<Vec<TaskOffTeam>, DieselError> {
    diesel::sql_query(
        "SELECT t.short_code, t.title, b.slug AS board \
           FROM item_relationships r \
           JOIN tasks t ON t.id = r.target_id AND t.deleted_at IS NULL \
           JOIN board_columns c ON c.id = t.column_id \
           JOIN boards b ON b.id = t.board_id \
          WHERE r.source_id = $1 AND r.relationship = 'parent' \
            AND NOT c.is_done \
            AND b.team_id IS DISTINCT FROM $2 \
          ORDER BY t.short_code",
    )
    .bind::<diesel::sql_types::Uuid, _>(item_id)
    .bind::<diesel::sql_types::Uuid, _>(team_id)
    .load(conn)
}

/// The slug of the delivery board of the team (the oldest live one), or
/// `None` when the team has none (KAIROS-T-0777).
pub fn team_delivery_board(
    conn: &mut PgConnection,
    team_id: Uuid,
) -> Result<Option<String>, DieselError> {
    Ok(live_delivery_boards(conn, team_id)?
        .into_iter()
        .next()
        .map(|board| board.slug))
}

// ---------------------------------------------------------------------------
// Moving an item back one column (KAIROS-T-0774, COLLIERY-I-0678)
// ---------------------------------------------------------------------------

/// The column before `from_column_id` on its board: the live column that
/// is not done, that has a transition INTO `from_column_id`, and that comes
/// first by position. On a seeded delivery board that is Todo for Active
/// (not Blocked) and Backlog for Todo; on a seeded initiative board it is
/// the column before in the flow. `None` when no column leads into it
/// (the entry column), or when `from_column_id` is done: a done item comes
/// back by a reopen or by a transition of the board, not by a move back.
pub fn back_column(
    conn: &mut PgConnection,
    board_id: Uuid,
    from_column_id: Uuid,
) -> Result<Option<(Uuid, String)>, DieselError> {
    use crate::schema::{board_columns, board_transitions};
    let from_done: Option<bool> = board_columns::table
        .filter(board_columns::id.eq(from_column_id))
        .select(board_columns::is_done)
        .first(conn)
        .optional()?;
    if from_done != Some(false) {
        return Ok(None);
    }
    board_transitions::table
        .inner_join(
            board_columns::table.on(board_columns::id.eq(board_transitions::from_column_id)),
        )
        .filter(board_transitions::board_id.eq(board_id))
        .filter(board_transitions::to_column_id.eq(from_column_id))
        .filter(board_columns::is_done.eq(false))
        .filter(board_columns::deleted_at.is_null())
        .order((board_columns::position.asc(), board_columns::id.asc()))
        .select((board_columns::id, board_columns::name))
        .first(conn)
        .optional()
}

/// The result of [`move_task_back`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedBack {
    pub short_code: String,
    pub from_column: String,
    pub to_column: String,
    pub to_column_id: Uuid,
    /// The claim that the move ended (a move out of Active), if any.
    pub ended_claim: Option<Uuid>,
}

/// Move a live task back one column ([`back_column`]): Active → Todo,
/// Todo → Backlog. A false start goes back with no transition of the board
/// (KAIROS-T-0774). A move out of a claims column ends the claim, as each
/// move does. A task in a done column comes back by [`reopen_task`]
/// (KAIROS-A-0048). The rule of who may do it is on the server. One
/// transaction.
pub fn move_task_back(
    conn: &mut PgConnection,
    task_id: Uuid,
    actor_id: Uuid,
) -> Result<MovedBack, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::{board_columns, tasks};

        // KAIROS-T-0534: the lock holds a second move of the task until
        // this one commits.
        let row: Option<(String, Uuid, Uuid)> = tasks::table
            .filter(tasks::id.eq(task_id))
            .filter(tasks::deleted_at.is_null())
            .select((tasks::short_code, tasks::board_id, tasks::column_id))
            .for_update()
            .first(conn)
            .optional()?;
        let (short_code, board_id, from_column_id) = row.ok_or(BoardError::ItemNotFound {
            entity_type: "task",
            id: task_id,
        })?;
        let (from_column, from_done): (String, bool) = board_columns::table
            .filter(board_columns::id.eq(from_column_id))
            .select((board_columns::name, board_columns::is_done))
            .first(conn)?;
        if from_done {
            return Err(BoardError::TaskDone {
                task: short_code,
                column: from_column,
            });
        }
        let (to_column_id, to_column) =
            back_column(conn, board_id, from_column_id)?.ok_or_else(|| {
                BoardError::NoColumnBack {
                    item: short_code.clone(),
                    column: from_column.clone(),
                }
            })?;
        let ended_claim = crate::task_claims::claim_of(conn, task_id)?.map(|c| c.user_id);
        crate::board_policy::check_task_move(conn, task_id, to_column_id)?;

        diesel::update(tasks::table.filter(tasks::id.eq(task_id)))
            .set((
                tasks::column_id.eq(to_column_id),
                tasks::updated_by.eq(actor_id),
                tasks::updated_at.eq(diesel::dsl::now),
            ))
            .execute(conn)?;
        after_column_move(
            conn,
            "task",
            task_id,
            (from_column_id, &from_column),
            (to_column_id, &to_column),
            actor_id,
            "move_back",
        )?;
        let ended_claim = match ended_claim {
            Some(user) if crate::task_claims::claim_of(conn, task_id)?.is_none() => Some(user),
            _ => None,
        };
        Ok(MovedBack {
            short_code,
            from_column,
            to_column,
            to_column_id,
            ended_claim,
        })
    })
}

/// One task that a move back of its initiative takes to the entry column of
/// its board (KAIROS-T-0775).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CascadedTask {
    pub task_id: Uuid,
    pub short_code: String,
    pub title: String,
    pub from_column: String,
    /// The entry column of the board of the task.
    pub to_column_id: Uuid,
    pub to_column: String,
    /// The claim of the task before the move: it ends with the move.
    pub claimant: Option<Uuid>,
}

/// What a move back of an initiative does (KAIROS-T-0775): the column it
/// goes to, and the tasks that go back to the entry column of their board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitiativeBackPlan {
    pub short_code: String,
    pub from_column: String,
    pub to_column_id: Uuid,
    pub to_column: String,
    pub tasks: Vec<CascadedTask>,
}

#[derive(QueryableByName)]
struct CascadeRow {
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    task_id: Uuid,
    #[diesel(sql_type = diesel::sql_types::Text)]
    short_code: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    title: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    from_column: String,
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    to_column_id: Uuid,
    #[diesel(sql_type = diesel::sql_types::Text)]
    to_column: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Uuid>)]
    claimant: Option<Uuid>,
}

/// The child tasks of the initiative that a move back takes to the entry
/// column of their board: live, in a column that is not done, does not
/// keep a claim (Blocked stays), and is not the entry column (Todo and
/// Active on a seeded board). Ordered by short code.
fn cascade_rows(
    conn: &mut PgConnection,
    initiative_id: Uuid,
) -> Result<Vec<CascadeRow>, DieselError> {
    diesel::sql_query(
        "SELECT t.id AS task_id, t.short_code, t.title, c.name AS from_column, \
                e.id AS to_column_id, e.name AS to_column, k.user_id AS claimant \
           FROM item_relationships r \
           JOIN tasks t ON t.id = r.target_id AND t.deleted_at IS NULL \
           JOIN board_columns c ON c.id = t.column_id \
           JOIN LATERAL (SELECT x.id, x.name FROM board_columns x \
                          WHERE x.board_id = t.board_id AND x.deleted_at IS NULL \
                          ORDER BY x.position, x.id LIMIT 1) e ON true \
           LEFT JOIN task_claims k ON k.task_id = t.id \
          WHERE r.source_id = $1 AND r.relationship = 'parent' \
            AND NOT c.is_done AND NOT c.keeps_claims AND c.id <> e.id \
          ORDER BY t.short_code",
    )
    .bind::<diesel::sql_types::Uuid, _>(initiative_id)
    .load(conn)
}

/// The plan of a move back of the initiative, with no write: the web shows
/// it before the move (KAIROS-T-0775).
pub fn initiative_back_plan(
    conn: &mut PgConnection,
    initiative_id: Uuid,
) -> Result<InitiativeBackPlan, BoardError> {
    use crate::schema::{board_columns, initiatives};
    let row: Option<(String, Uuid, Uuid)> = initiatives::table
        .filter(initiatives::id.eq(initiative_id))
        .filter(initiatives::deleted_at.is_null())
        .select((
            initiatives::short_code,
            initiatives::board_id,
            initiatives::column_id,
        ))
        .first(conn)
        .optional()?;
    let (short_code, board_id, from_column_id) = row.ok_or(BoardError::ItemNotFound {
        entity_type: "initiative",
        id: initiative_id,
    })?;
    let (from_column, from_done): (String, bool) = board_columns::table
        .filter(board_columns::id.eq(from_column_id))
        .select((board_columns::name, board_columns::is_done))
        .first(conn)?;
    if from_done {
        return Err(BoardError::DoneItemBack {
            item: short_code,
            column: from_column,
        });
    }
    let (to_column_id, to_column) =
        back_column(conn, board_id, from_column_id)?.ok_or_else(|| BoardError::NoColumnBack {
            item: short_code.clone(),
            column: from_column.clone(),
        })?;
    let tasks = cascade_rows(conn, initiative_id)?
        .into_iter()
        .map(|r| CascadedTask {
            task_id: r.task_id,
            short_code: r.short_code,
            title: r.title,
            from_column: r.from_column,
            to_column_id: r.to_column_id,
            to_column: r.to_column,
            claimant: r.claimant,
        })
        .collect();
    Ok(InitiativeBackPlan {
        short_code,
        from_column,
        to_column_id,
        to_column,
        tasks,
    })
}

/// Move a live initiative back one column ([`back_column`]), and its tasks
/// with it (KAIROS-T-0775, COLLIERY-I-0678, KAIROS-A-0086): each child task in a column
/// that is not done, not Blocked and not the entry column goes to the
/// entry column of its board (Backlog), and its claim ends. Blocked,
/// completed and cancelled tasks stay. One transaction: the move and the
/// cascade happen together or not at all. The rule of who may do it, and
/// the notifications, are on the server.
pub fn move_initiative_back(
    conn: &mut PgConnection,
    initiative_id: Uuid,
    actor_id: Uuid,
) -> Result<InitiativeBackPlan, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::{initiatives, tasks};
        // KAIROS-T-0534: the lock holds a second move until this one
        // commits.
        let _: Uuid = initiatives::table
            .filter(initiatives::id.eq(initiative_id))
            .filter(initiatives::deleted_at.is_null())
            .select(initiatives::id)
            .for_update()
            .first(conn)
            .optional()?
            .ok_or(BoardError::ItemNotFound {
                entity_type: "initiative",
                id: initiative_id,
            })?;
        let plan = initiative_back_plan(conn, initiative_id)?;
        let from_column_id: Uuid = initiatives::table
            .filter(initiatives::id.eq(initiative_id))
            .select(initiatives::column_id)
            .first(conn)?;
        // KAIROS-T-0643: the board policy owner_gate (a move back from
        // Monitoring to Active).
        crate::board_policy::check_owner(conn, initiative_id, plan.to_column_id)?;
        diesel::update(initiatives::table.filter(initiatives::id.eq(initiative_id)))
            .set((
                initiatives::column_id.eq(plan.to_column_id),
                initiatives::updated_by.eq(actor_id),
                initiatives::updated_at.eq(diesel::dsl::now),
            ))
            .execute(conn)?;
        after_column_move(
            conn,
            "initiative",
            initiative_id,
            (from_column_id, &plan.from_column),
            (plan.to_column_id, &plan.to_column),
            actor_id,
            "move_back",
        )?;
        for task in &plan.tasks {
            let task_from: Uuid = tasks::table
                .filter(tasks::id.eq(task.task_id))
                .select(tasks::column_id)
                .for_update()
                .first(conn)?;
            let task_to = task.to_column_id;
            diesel::update(tasks::table.filter(tasks::id.eq(task.task_id)))
                .set((
                    tasks::column_id.eq(task_to),
                    tasks::updated_by.eq(actor_id),
                    tasks::updated_at.eq(diesel::dsl::now),
                ))
                .execute(conn)?;
            after_column_move(
                conn,
                "task",
                task.task_id,
                (task_from, &task.from_column),
                (task_to, &task.to_column),
                actor_id,
                "initiative_moved_back",
            )?;
        }
        crate::notifications::on_initiative_moved_back(conn, initiative_id, &plan, actor_id)?;
        Ok(plan)
    })
}

// ---------------------------------------------------------------------------
// Moving a task to another delivery board (KAIROS-I-0012)
// ---------------------------------------------------------------------------

/// The placement a task has after [`move_task`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskMove {
    pub from_board_id: Uuid,
    pub board_id: Uuid,
    pub column_id: Uuid,
    pub team_id: Option<Uuid>,
    /// The rename of [`move_task_with`] with `rename`; `None` when the
    /// task kept its code (COLLIERY-T-3101).
    pub rename: Option<crate::code_rename::CodeRename>,
}

/// Move a live task to another live **delivery** board: it lands in the
/// target's entry column, follows the target's team, gets a `board_move`
/// activity row, and an `item_moved` event goes to both boards (one
/// commit). Authorization (`manage_tasks` on BOTH boards) is the caller's,
/// as for every write here.
///
/// The move does not look at the repository of the task, and the task keeps
/// it (COLLIERY-T-0217, COLLIERY-A-0023): the repository is a link, and any
/// task may link to any live repository. Until COLLIERY-T-0217 a task with
/// a repository could move only to the delivery board of the repository's
/// owning team (the KAIROS-T-0104 rule, with an error variant and a 422
/// code of its own, both removed). To go to any other board, the link had
/// to be cleared first.
pub fn move_task(
    conn: &mut PgConnection,
    task_id: Uuid,
    to_board_id: Uuid,
    actor_id: Uuid,
) -> Result<TaskMove, BoardError> {
    move_task_with(conn, task_id, to_board_id, actor_id, false)
}

/// [`move_task`], and with `rename` the task also gets the next code of the
/// target board in the same transaction
/// ([`crate::code_rename::rename_item`], COLLIERY-T-3101): the old code is
/// retired and the references to it change one time. A refused rename
/// ([`BoardError::Rename`]) leaves the task where it was.
pub fn move_task_with(
    conn: &mut PgConnection,
    task_id: Uuid,
    to_board_id: Uuid,
    actor_id: Uuid,
    rename: bool,
) -> Result<TaskMove, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::boards::dsl as boards_dsl;
        use crate::schema::tasks::dsl;

        let current: Option<(Uuid, Uuid)> = dsl::tasks
            .filter(dsl::id.eq(task_id))
            .filter(dsl::deleted_at.is_null())
            .select((dsl::board_id, dsl::column_id))
            .first(conn)
            .optional()?;
        let (from_board_id, from_column_id) = current.ok_or(BoardError::ItemNotFound {
            entity_type: "task",
            id: task_id,
        })?;
        if from_board_id == to_board_id {
            return Err(BoardError::SameBoard(to_board_id));
        }
        // KAIROS-T-0564: a done task (completed or cancelled) does not land
        // live on the target board. It is reopened first, on its own board.
        let (from_column, from_done): (String, bool) = crate::schema::board_columns::table
            .filter(crate::schema::board_columns::id.eq(from_column_id))
            .select((
                crate::schema::board_columns::name,
                crate::schema::board_columns::is_done,
            ))
            .first(conn)?;
        if from_done {
            let task: String = dsl::tasks
                .filter(dsl::id.eq(task_id))
                .select(dsl::short_code)
                .first(conn)?;
            return Err(BoardError::TaskDone {
                task,
                column: from_column,
            });
        }
        let target: Option<Board> = boards_dsl::boards
            .filter(boards_dsl::id.eq(to_board_id))
            .filter(boards_dsl::deleted_at.is_null())
            .select(Board::as_select())
            .first(conn)
            .optional()?;
        let target = target.ok_or(BoardError::BoardNotFound(to_board_id))?;
        if target.board_level != BoardLevel::Delivery {
            return Err(BoardError::NotDeliveryBoard(to_board_id));
        }
        let to_column_id =
            entry_column(conn, to_board_id)?.ok_or(BoardError::NoEntryColumn(to_board_id))?;
        // KAIROS-T-0641, KAIROS-T-0565: the entry column can hold claims;
        // the policies of the target board decide.
        crate::board_policy::check_task_move(conn, task_id, to_column_id)?;

        diesel::update(dsl::tasks.filter(dsl::id.eq(task_id)))
            .set((
                dsl::board_id.eq(to_board_id),
                dsl::column_id.eq(to_column_id),
                dsl::team_id.eq(target.team_id),
                dsl::updated_by.eq(actor_id),
                dsl::updated_at.eq(diesel::dsl::now),
            ))
            .execute(conn)?;

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardMove,
            Some(task_id),
            "task",
            format!("board:{from_board_id}->{to_board_id} column:{from_column_id}->{to_column_id}"),
        )?;
        // KAIROS-T-0359: the entry column of the target board can hold
        // claims, as a column of a transition can.
        crate::task_claims::after_column_change(
            conn,
            task_id,
            to_column_id,
            actor_id,
            "board_move",
        )?;
        // KAIROS-T-0362: the task was not done (KAIROS-T-0564). The entry
        // column can be done on a board that an admin set so; the rule is
        // the same.
        crate::task_cancellations::after_column_change(conn, task_id, to_column_id)?;
        let renamed = if rename {
            let target_slug = target.slug.clone();
            let prefix = target.code_prefix.clone();
            Some(crate::code_rename::rename_item(
                conn,
                ItemType::Task,
                task_id,
                &prefix,
                actor_id,
                &format!("The task moved to the board {target_slug}."),
            )?)
        } else {
            None
        };
        // KAIROS-T-0385: the dispatch rules of the entry column, after the
        // rename, so the delivery has the new code.
        crate::dispatch::on_task_entered_column(conn, task_id, to_column_id, actor_id)?;
        // KAIROS-T-0386: the GitHub write-back of its pull requests.
        crate::writeback::on_item_changed(conn, task_id)?;
        // The board it LEFT gets the event with the source board so its
        // subscribers refetch; the board it joined gets the placement.
        let short_code: String = dsl::tasks
            .filter(dsl::id.eq(task_id))
            .select(dsl::short_code)
            .first(conn)?;
        crate::events::emit_event(
            conn,
            &crate::events::ThinEvent {
                event: crate::events::EventKind::ItemMoved,
                entity_type: "task".to_string(),
                short_code: short_code.clone(),
                board_id: Some(from_board_id),
                column_id: None,
                actor: actor_id,
            },
        )?;
        crate::events::emit_item_event_by_id(
            conn,
            crate::events::EventKind::ItemMoved,
            "task",
            task_id,
            actor_id,
        )?;
        // KAIROS-T-0381: a P0 bug that lands on the board of a team.
        crate::notifications::on_p0_bug(conn, task_id, actor_id)?;
        // KAIROS-T-0736: the watchers of the task.
        crate::watches::on_watched(
            conn,
            task_id,
            kairos_core::notifications::WatchEvent::Moved,
            Some(&format!("the board {}", target.name)),
            actor_id,
        )?;
        Ok(TaskMove {
            from_board_id,
            board_id: to_board_id,
            column_id: to_column_id,
            team_id: target.team_id,
            rename: renamed,
        })
    })
}

/// Move an ADR to another column of its board. Hand-written (not the macro)
/// because `adrs.board_id`/`column_id` are nullable — an ADR not placed on a
/// board cannot be transitioned ([`BoardError::ItemNotOnBoard`]).
pub fn transition_adr(
    conn: &mut PgConnection,
    item_id: Uuid,
    to_column_id: Uuid,
    actor_id: Uuid,
) -> Result<(), BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::adrs::dsl;

        // KAIROS-T-0534: the lock of the transition macro.
        let placement: Option<(Option<Uuid>, Option<Uuid>)> = dsl::adrs
            .filter(dsl::id.eq(item_id))
            .filter(dsl::deleted_at.is_null())
            .select((dsl::board_id, dsl::column_id))
            .for_update()
            .first(conn)
            .optional()?;
        let (board_id, from_column_id) = match placement.ok_or(BoardError::ItemNotFound {
            entity_type: "adr",
            id: item_id,
        })? {
            (Some(board_id), Some(column_id)) => (board_id, column_id),
            _ => {
                return Err(BoardError::ItemNotOnBoard {
                    entity_type: "adr",
                    id: item_id,
                });
            }
        };

        let (from_name, to_name) =
            validate_transition(conn, "adr", board_id, from_column_id, to_column_id)?;

        let updated = diesel::update(
            dsl::adrs
                .filter(dsl::id.eq(item_id))
                .filter(dsl::column_id.eq(from_column_id)),
        )
        .set((
            dsl::column_id.eq(to_column_id),
            dsl::updated_by.eq(actor_id),
            dsl::updated_at.eq(diesel::dsl::now),
        ))
        .execute(conn)?;
        if updated == 0 {
            let now: Option<Uuid> = dsl::adrs
                .filter(dsl::id.eq(item_id))
                .select(dsl::column_id)
                .first(conn)?;
            return Err(match now {
                Some(now) => moved_meanwhile(conn, "adr", board_id, now, to_column_id),
                None => BoardError::ItemNotOnBoard {
                    entity_type: "adr",
                    id: item_id,
                },
            });
        }

        log_activity(
            conn,
            actor_id,
            ActivityAction::Transition,
            Some(item_id),
            "adr",
            format!("column:{from_name}->{to_name}"),
        )?;
        // KAIROS-T-0381: an ADR that goes into a done column no longer
        // blocks.
        let is_done = crate::notifications::column_is_done(conn, to_column_id)?;
        if !crate::notifications::column_is_done(conn, from_column_id)? && is_done {
            crate::notifications::on_blockers_cleared(
                conn,
                &[item_id],
                crate::notifications::Cleared::Done,
                actor_id,
            )?;
        }
        // KAIROS-T-0736: the watchers of the ADR.
        let event = if is_done {
            kairos_core::notifications::WatchEvent::Done
        } else {
            kairos_core::notifications::WatchEvent::Moved
        };
        crate::watches::on_watched(conn, item_id, event, Some(&to_name), actor_id)?;
        // KAIROS-T-0386: the GitHub write-back of its pull requests.
        crate::writeback::on_item_changed(conn, item_id)?;
        // KAIROS-T-0022: thin event (new column), delivered on commit.
        crate::events::emit_item_event_by_id(
            conn,
            crate::events::EventKind::ItemTransitioned,
            "adr",
            item_id,
            actor_id,
        )?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Column management (KAIROS-A-0002 customization)
// ---------------------------------------------------------------------------

/// Add a column to a board (unique name and position enforced by
/// [`kairos_core::board::check_add_column`]).
pub fn add_column(
    conn: &mut PgConnection,
    board_id: Uuid,
    name: &str,
    position: i32,
    actor_id: Uuid,
) -> Result<BoardColumn, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let (columns, _) = load_board_rules(conn, board_id)?;
        rules::check_add_column(&columns, name, position)?;

        let created: BoardColumn = diesel::insert_into(board_columns::table)
            .values(NewBoardColumn {
                board_id,
                name: name.to_string(),
                position,
                // Admin-added columns start un-done; the flag is a
                // deliberate admin choice (KAIROS-T-0080).
                is_done: false,
                // The same for the claims flags (KAIROS-T-0359, KAIROS-T-0529).
                claims: false,
                keeps_claims: false,
            })
            .returning(BoardColumn::as_returning())
            .get_result(conn)?;

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("column_add:{name}@{position}"),
        )?;
        Ok(created)
    })
}

/// Set a column's done flag (KAIROS-T-0080) — an explicit admin choice,
/// logged as board configuration. Setting the current value is a no-op.
pub fn set_column_done(
    conn: &mut PgConnection,
    column_id: Uuid,
    is_done: bool,
    actor_id: Uuid,
) -> Result<BoardColumn, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let board_id = column_board_id(conn, column_id)?;
        let (columns, _) = load_board_rules(conn, board_id)?;
        let name = column_name(&columns, column_id)?;

        let updated: BoardColumn =
            diesel::update(board_columns::table.filter(board_columns::id.eq(column_id)))
                .set((
                    board_columns::is_done.eq(is_done),
                    board_columns::updated_at.eq(diesel::dsl::now),
                ))
                .returning(BoardColumn::as_returning())
                .get_result(conn)?;

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("column_done:{name}={is_done}"),
        )?;
        Ok(updated)
    })
}

/// Set a column's keeps_claims flag (KAIROS-T-0529) — an explicit admin
/// choice, logged as board configuration. A task with a claim keeps it in
/// a column with the flag, and a task with no claim gets none there. When
/// the flag goes off on a column without `claims`, the claims of the tasks
/// in the column end.
pub fn set_column_keeps_claims(
    conn: &mut PgConnection,
    column_id: Uuid,
    keeps_claims: bool,
    actor_id: Uuid,
) -> Result<BoardColumn, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let board_id = column_board_id(conn, column_id)?;
        let (columns, _) = load_board_rules(conn, board_id)?;
        let name = column_name(&columns, column_id)?;

        let updated: BoardColumn =
            diesel::update(board_columns::table.filter(board_columns::id.eq(column_id)))
                .set((
                    board_columns::keeps_claims.eq(keeps_claims),
                    board_columns::updated_at.eq(diesel::dsl::now),
                ))
                .returning(BoardColumn::as_returning())
                .get_result(conn)?;
        if !keeps_claims && !updated.claims {
            crate::task_claims::drop_claims_in_column(conn, column_id, actor_id)?;
        }

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("column_keeps_claims:{name}={keeps_claims}"),
        )?;
        Ok(updated)
    })
}

/// Set a column's claims flag (KAIROS-T-0359) — an explicit admin choice,
/// logged as board configuration. A task that a person moves into a column
/// with the flag gets a claim ([`crate::task_claims`]). When the flag goes
/// off, the claims of the tasks in the column end. When it goes on, no
/// task in the column gets a claim: the next person who moves a task in
/// gets it.
pub fn set_column_claims(
    conn: &mut PgConnection,
    column_id: Uuid,
    claims: bool,
    actor_id: Uuid,
) -> Result<BoardColumn, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let board_id = column_board_id(conn, column_id)?;
        let (columns, _) = load_board_rules(conn, board_id)?;
        let name = column_name(&columns, column_id)?;

        let updated: BoardColumn =
            diesel::update(board_columns::table.filter(board_columns::id.eq(column_id)))
                .set((
                    board_columns::claims.eq(claims),
                    board_columns::updated_at.eq(diesel::dsl::now),
                ))
                .returning(BoardColumn::as_returning())
                .get_result(conn)?;
        if !claims {
            crate::task_claims::drop_claims_in_column(conn, column_id, actor_id)?;
        }

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("column_claims:{name}={claims}"),
        )?;
        Ok(updated)
    })
}

/// Set or clear the WIP limit of a column (KAIROS-T-0371). `Some(n)` needs
/// `n > 0` (the caller checks it; the database has the same check). A
/// limit below the count of the column is allowed: the board marks the
/// column.
pub fn set_column_wip_limit(
    conn: &mut PgConnection,
    column_id: Uuid,
    wip_limit: Option<i32>,
    actor_id: Uuid,
) -> Result<BoardColumn, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let board_id = column_board_id(conn, column_id)?;
        let (columns, _) = load_board_rules(conn, board_id)?;
        let name = column_name(&columns, column_id)?;

        let updated: BoardColumn =
            diesel::update(board_columns::table.filter(board_columns::id.eq(column_id)))
                .set((
                    board_columns::wip_limit.eq(wip_limit),
                    board_columns::updated_at.eq(diesel::dsl::now),
                ))
                .returning(BoardColumn::as_returning())
                .get_result(conn)?;
        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!(
                "column_wip_limit:{name}={}",
                wip_limit.map_or_else(|| "none".to_string(), |n| n.to_string())
            ),
        )?;
        Ok(updated)
    })
}

/// Rename a column (name uniqueness enforced by
/// [`kairos_core::board::check_rename_column`]).
pub fn rename_column(
    conn: &mut PgConnection,
    column_id: Uuid,
    new_name: &str,
    actor_id: Uuid,
) -> Result<BoardColumn, BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let board_id = column_board_id(conn, column_id)?;
        let (columns, _) = load_board_rules(conn, board_id)?;
        rules::check_rename_column(&columns, column_id, new_name)?;
        let old_name = column_name(&columns, column_id)?;

        let updated: BoardColumn =
            diesel::update(board_columns::table.filter(board_columns::id.eq(column_id)))
                .set((
                    board_columns::name.eq(new_name),
                    board_columns::updated_at.eq(diesel::dsl::now),
                ))
                .returning(BoardColumn::as_returning())
                .get_result(conn)?;

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("column_rename:{old_name}->{new_name}"),
        )?;
        Ok(updated)
    })
}

/// Remove a column: a SOFT delete (KAIROS-T-0161), allowed when no LIVE
/// workflow item (strategy, initiative, task, or ADR) occupies it
/// ([`kairos_core::board::check_remove_column`]).
///
/// Archived cards may stay behind, and that is the whole point. They hold
/// a `NOT NULL` FK to this column with no `ON DELETE` clause, so a hard
/// delete was never available while one existed — the column was pinned
/// open forever by work nobody could see any more. Keeping the row instead
/// satisfies the FK and keeps each archived card's answer to "which column
/// was this in when it was put away?" (ADR-20: archived means hidden, not
/// gone).
///
/// Its transition edges survive too — nothing cascades off a soft delete —
/// and [`load_board_rules`] filters them out of the live graph instead.
pub fn remove_column(
    conn: &mut PgConnection,
    column_id: Uuid,
    actor_id: Uuid,
) -> Result<(), BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let board_id = column_board_id(conn, column_id)?;
        let (columns, _) = load_board_rules(conn, board_id)?;
        let item_count = count_items_in_column(conn, column_id)?;
        rules::check_remove_column(&columns, column_id, item_count)?;
        let name = column_name(&columns, column_id)?;

        diesel::update(board_columns::table.filter(board_columns::id.eq(column_id)))
            .set((
                board_columns::deleted_at.eq(diesel::dsl::now),
                board_columns::updated_at.eq(diesel::dsl::now),
            ))
            .execute(conn)?;

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("column_remove:{name}"),
        )?;
        Ok(())
    })
}

/// Reorder a board's columns. `new_order` must list every column of the
/// board exactly once ([`kairos_core::board::check_reorder_columns`]);
/// columns get positions `0..n` in the given order.
pub fn reorder_columns(
    conn: &mut PgConnection,
    board_id: Uuid,
    new_order: &[Uuid],
    actor_id: Uuid,
) -> Result<(), BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_columns;

        let (columns, _) = load_board_rules(conn, board_id)?;
        let assignments = rules::check_reorder_columns(&columns, new_order)?;

        // The live-position unique index is not deferrable, so park every
        // column on a distinct negative position first, then assign the
        // final 0..n order. LIVE columns only: a removed column keeps the
        // position it had, and negating it twice would eventually collide
        // it back onto a live one (KAIROS-T-0161).
        diesel::update(
            board_columns::table
                .filter(board_columns::board_id.eq(board_id))
                .filter(board_columns::deleted_at.is_null()),
        )
        .set(board_columns::position.eq(board_columns::position * -1 - 1))
        .execute(conn)?;
        for (column_id, position) in &assignments {
            diesel::update(board_columns::table.filter(board_columns::id.eq(column_id)))
                .set((
                    board_columns::position.eq(position),
                    board_columns::updated_at.eq(diesel::dsl::now),
                ))
                .execute(conn)?;
        }

        let order_names: Vec<String> = new_order
            .iter()
            .map(|&id| column_name(&columns, id))
            .collect::<Result<_, _>>()?;
        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("columns_reorder:{}", order_names.join(",")),
        )?;
        Ok(())
    })
}

/// Add a transition edge to a board
/// ([`kairos_core::board::check_add_transition`]: endpoints on the board,
/// distinct, not duplicate).
pub fn add_transition(
    conn: &mut PgConnection,
    board_id: Uuid,
    from_column_id: Uuid,
    to_column_id: Uuid,
    actor_id: Uuid,
) -> Result<(), BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_transitions;

        let (columns, transitions) = load_board_rules(conn, board_id)?;
        rules::check_add_transition(&columns, &transitions, from_column_id, to_column_id)?;

        diesel::insert_into(board_transitions::table)
            .values(NewBoardTransition {
                board_id,
                from_column_id,
                to_column_id,
            })
            .execute(conn)?;

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!(
                "transition_add:{}->{}",
                column_name(&columns, from_column_id)?,
                column_name(&columns, to_column_id)?
            ),
        )?;
        Ok(())
    })
}

/// Remove a transition edge from a board.
pub fn remove_transition(
    conn: &mut PgConnection,
    board_id: Uuid,
    from_column_id: Uuid,
    to_column_id: Uuid,
    actor_id: Uuid,
) -> Result<(), BoardError> {
    conn.transaction::<_, BoardError, _>(|conn| {
        use crate::schema::board_transitions;

        let (columns, _) = load_board_rules(conn, board_id)?;
        let from_name = column_name(&columns, from_column_id)?;
        let to_name = column_name(&columns, to_column_id)?;

        let deleted = diesel::delete(
            board_transitions::table
                .filter(board_transitions::board_id.eq(board_id))
                .filter(board_transitions::from_column_id.eq(from_column_id))
                .filter(board_transitions::to_column_id.eq(to_column_id)),
        )
        .execute(conn)?;
        if deleted == 0 {
            return Err(BoardError::TransitionNotFound {
                board_id,
                from: from_column_id,
                to: to_column_id,
            });
        }

        log_activity(
            conn,
            actor_id,
            ActivityAction::BoardConfig,
            Some(board_id),
            "board",
            format!("transition_remove:{from_name}->{to_name}"),
        )?;
        Ok(())
    })
}

/// Columns of `board_id` with no outbound transitions, in position order —
/// the KAIROS-A-0002 dead-end warning check
/// ([`kairos_core::board::dead_end_columns`]). Genuinely terminal columns
/// (e.g. "Completed") appear here by design; callers decide what to surface.
pub fn dead_end_columns(
    conn: &mut PgConnection,
    board_id: Uuid,
) -> Result<Vec<rules::ColumnRef>, BoardError> {
    let (columns, transitions) = load_board_rules(conn, board_id)?;
    Ok(rules::dead_end_columns(&columns, &transitions))
}

/// The `board_id` of a LIVE column, or [`BoardError::ColumnNotFound`] —
/// which is also the answer for a removed one: it is no longer a column of
/// the board, so it cannot be renamed, re-removed or flagged done.
fn column_board_id(conn: &mut PgConnection, column_id: Uuid) -> Result<Uuid, BoardError> {
    use crate::schema::board_columns;
    board_columns::table
        .filter(board_columns::id.eq(column_id))
        .filter(board_columns::deleted_at.is_null())
        .select(board_columns::board_id)
        .first(conn)
        .optional()?
        .ok_or(BoardError::ColumnNotFound(column_id))
}

/// How many LIVE workflow items occupy `column_id`, across every entity
/// table — the count [`remove_column`] refuses on.
///
/// Archived rows are excluded (KAIROS-T-0161). They used to count, on the
/// argument that a soft-deleted row still holds the FK and a hard delete
/// would therefore fail — which was true, and which made one archived card
/// enough to pin a column open permanently. Removal is a soft delete now,
/// so the FK is no longer the obstacle it was, and the question the guard
/// asks is the ADR-20 one that every other guard asks: is there still LIVE
/// work here? (Compare `count_live_board_items` in
/// `kairos-server/api/org/mod.rs`, which asks it of a whole board.)
fn count_items_in_column(conn: &mut PgConnection, column_id: Uuid) -> Result<u64, BoardError> {
    use crate::schema::{adrs, initiatives, strategies, tasks};

    let strategies_count: i64 = strategies::table
        .filter(strategies::column_id.eq(column_id))
        .filter(strategies::deleted_at.is_null())
        .count()
        .get_result(conn)?;
    let initiatives_count: i64 = initiatives::table
        .filter(initiatives::column_id.eq(column_id))
        .filter(initiatives::deleted_at.is_null())
        .count()
        .get_result(conn)?;
    let tasks_count: i64 = tasks::table
        .filter(tasks::column_id.eq(column_id))
        .filter(tasks::deleted_at.is_null())
        .count()
        .get_result(conn)?;
    let adrs_count: i64 = adrs::table
        .filter(adrs::column_id.eq(column_id))
        .filter(adrs::deleted_at.is_null())
        .count()
        .get_result(conn)?;

    Ok((strategies_count + initiatives_count + tasks_count + adrs_count) as u64)
}

/// The board's ENTRY column — lowest position, the one creation defaults
/// to (KAIROS-T-0062) and the one a `file_backlog` request is confined to
/// (KAIROS-T-0105, COLLIERY-T-0218): a caller who does not manage the board
/// can create a task in this column only, with a repository or with none. Defined once so both agree even if positions are not
/// 0-based after a renumbering (KAIROS-T-0112).
pub fn entry_column(conn: &mut PgConnection, board_id: Uuid) -> Result<Option<Uuid>, DieselError> {
    use crate::schema::board_columns;
    board_columns::table
        .filter(board_columns::board_id.eq(board_id))
        .filter(board_columns::deleted_at.is_null())
        .order(board_columns::position.asc())
        .select(board_columns::id)
        .first(conn)
        .optional()
}
