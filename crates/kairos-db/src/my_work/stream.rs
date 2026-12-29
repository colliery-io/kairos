//! The stand-up of a delivery stream (KAIROS-T-0914, KAIROS-A-0098): a
//! round of initiatives, not of people.
//!
//! - **Stops**: each live initiative in a column named Active or Blocked
//!   that has one or more teams of the stream ([`crate::item_teams`]: from
//!   its tasks or set by hand). A stop has the Active and the Blocked tasks
//!   of the initiative, of each team: a task of a team outside the stream
//!   must be completed too. The states are those of the module
//!   [`super`]; a task in Backlog is not at the stop.
//! - **In preparation**: the initiatives of the stream in a column before
//!   the Active column of their board (Discovery, Design, Ready and
//!   Decompose on the default board). They have no tasks here.
//! - An initiative in a later column (Monitoring) or in a done column is in
//!   neither.
//!
//! The stops with a Blocked task come first. Then the initiative with the
//! oldest change comes first: that is the one that nobody looked at.
//!
//! Nothing is stored, so each stream has a stand-up with no setup.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::result::Error as DieselError;
use diesel::sql_query;
use diesel::sql_types::{Array, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use uuid::Uuid;

use super::{CardRow, WorkItem, WorkState, assemble, cards, in_flight, named};
use crate::graph::{self, ProgressCounts};
use crate::item_teams::{self, ItemTeam};

/// The team of the board of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskTeam {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
}

/// A task of a stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamTask {
    pub task: WorkItem,
    /// `None`: the board of the task has no live team.
    pub team: Option<TaskTeam>,
}

/// One stop of the round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamStop {
    pub initiative: WorkItem,
    /// Each team of the initiative, also those outside the stream.
    pub teams: Vec<ItemTeam>,
    /// The counts of all the tasks of the initiative.
    pub progress: ProgressCounts,
    /// The Active and the Blocked tasks, by short code.
    pub tasks: Vec<StreamTask>,
}

/// An initiative that is not Active yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preparing {
    pub initiative: WorkItem,
    pub teams: Vec<ItemTeam>,
}

/// The stand-up of a stream.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamStandup {
    pub stops: Vec<StreamStop>,
    /// By the position of the column, then by short code.
    pub preparing: Vec<Preparing>,
}

#[derive(QueryableByName)]
struct InitiativeRow {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Integer)]
    position: i32,
    #[diesel(sql_type = Text)]
    column_name: String,
    /// The position of the Active column of the board.
    #[diesel(sql_type = Nullable<Integer>)]
    active_position: Option<i32>,
    /// The last edit of the initiative, or its last row in `activity_log`:
    /// a move writes a row there.
    #[diesel(sql_type = Timestamptz)]
    changed_at: DateTime<Utc>,
}

impl InitiativeRow {
    fn is_stop(&self) -> bool {
        named(&self.column_name, "Active") || named(&self.column_name, "Blocked")
    }

    /// Before the Active column. A board with no such column prepares all
    /// that is not done.
    fn is_preparing(&self) -> bool {
        !self.is_stop()
            && self
                .active_position
                .is_none_or(|active| self.position < active)
    }
}

#[derive(QueryableByName)]
struct TaskRow {
    #[diesel(sql_type = SqlUuid)]
    initiative_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    task_id: Uuid,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    team_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<Text>)]
    team_slug: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    team_name: Option<String>,
}

impl TaskRow {
    fn team(&self) -> Option<TaskTeam> {
        Some(TaskTeam {
            id: self.team_id?,
            slug: self.team_slug.clone()?,
            name: self.team_name.clone()?,
        })
    }
}

/// The live initiatives that are not in a done column. One query.
fn open_initiatives(conn: &mut PgConnection) -> Result<Vec<InitiativeRow>, DieselError> {
    sql_query(
        "SELECT i.id, c.position, c.name AS column_name, \
                (SELECT min(a.position) FROM board_columns a \
                  WHERE a.board_id = i.board_id AND a.deleted_at IS NULL \
                    AND lower(trim(a.name)) = 'active') AS active_position, \
                GREATEST(i.updated_at, \
                         (SELECT max(l.occurred_at) FROM activity_log l \
                           WHERE l.entity_id = i.id)) AS changed_at \
           FROM initiatives i \
           JOIN boards b ON b.id = i.board_id AND b.deleted_at IS NULL \
           JOIN board_columns c ON c.id = i.column_id AND NOT c.is_done \
          WHERE i.deleted_at IS NULL",
    )
    .load(conn)
}

/// The live tasks under `initiatives`, each with the team of its board. One
/// query.
fn tasks_under(conn: &mut PgConnection, initiatives: &[Uuid]) -> Result<Vec<TaskRow>, DieselError> {
    if initiatives.is_empty() {
        return Ok(Vec::new());
    }
    sql_query(
        "SELECT r.source_id AS initiative_id, t.id AS task_id, \
                m.id AS team_id, m.slug AS team_slug, m.name AS team_name \
           FROM item_relationships r \
           JOIN tasks t ON t.id = r.target_id AND t.deleted_at IS NULL \
           JOIN boards b ON b.id = t.board_id AND b.deleted_at IS NULL \
           LEFT JOIN teams m ON m.id = b.team_id AND m.deleted_at IS NULL \
          WHERE r.relationship = 'parent' AND r.source_id = ANY($1)",
    )
    .bind::<Array<SqlUuid>, _>(initiatives)
    .load(conn)
}

/// The cards as items with no reason: the stand-up of a stream is not the
/// work of a person.
fn items_of(
    conn: &mut PgConnection,
    cards: Vec<CardRow>,
) -> Result<HashMap<Uuid, WorkItem>, DieselError> {
    let mut reasons: HashMap<Uuid, BTreeSet<super::WorkReason>> = HashMap::new();
    Ok(assemble(conn, cards, &mut reasons)?
        .into_iter()
        .map(|item| (item.id, item))
        .collect())
}

/// The stand-up of the delivery stream `stream` (module docs). The number
/// of queries does not grow with the initiatives or the tasks, only with
/// the boards of the initiatives (one count for each).
pub fn stream_standup(conn: &mut PgConnection, stream: Uuid) -> Result<StreamStandup, DieselError> {
    let of_stream = crate::board_items::stream_team_ids(conn, stream)?;
    if of_stream.is_empty() {
        return Ok(StreamStandup::default());
    }
    let mut rows = open_initiatives(conn)?;
    rows.retain(|row| row.is_stop() || row.is_preparing());
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let mut teams = item_teams::teams_of_items(conn, &ids)?;
    rows.retain(|row| {
        teams
            .get(&row.id)
            .is_some_and(|ts| ts.iter().any(|t| of_stream.contains(&t.team_id)))
    });

    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let initiative_cards = cards(conn, &ids)?;
    let mut items = items_of(conn, initiative_cards)?;

    let stop_ids: Vec<Uuid> = rows
        .iter()
        .filter(|row| row.is_stop())
        .map(|row| row.id)
        .collect();
    let task_rows = tasks_under(conn, &stop_ids)?;
    let task_ids: Vec<Uuid> = task_rows.iter().map(|row| row.task_id).collect();
    let task_cards: Vec<CardRow> = cards(conn, &task_ids)?
        .into_iter()
        .filter(in_flight)
        .collect();
    let mut task_items = items_of(conn, task_cards)?;
    task_items.retain(|_, task| matches!(task.state, WorkState::Active | WorkState::Blocked));
    let mut tasks: HashMap<Uuid, Vec<StreamTask>> = HashMap::new();
    for row in &task_rows {
        if let Some(task) = task_items.remove(&row.task_id) {
            tasks
                .entry(row.initiative_id)
                .or_default()
                .push(StreamTask {
                    task,
                    team: row.team(),
                });
        }
    }

    // The counts are by board: the initiatives are on a few boards.
    let mut by_board: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for id in &stop_ids {
        if let Some(item) = items.get(id) {
            by_board.entry(item.board_id).or_default().push(*id);
        }
    }
    let mut progress: HashMap<Uuid, ProgressCounts> = HashMap::new();
    for (board, ids) in by_board {
        progress.extend(graph::page_children_progress(conn, board, &ids)?);
    }

    let mut stops: Vec<(DateTime<Utc>, StreamStop)> = Vec::new();
    let mut preparing: Vec<(i32, Preparing)> = Vec::new();
    for row in rows {
        let Some(initiative) = items.remove(&row.id) else {
            continue;
        };
        let teams = teams.remove(&row.id).unwrap_or_default();
        if row.is_stop() {
            let mut tasks = tasks.remove(&row.id).unwrap_or_default();
            tasks.sort_by(|a, b| a.task.short_code.cmp(&b.task.short_code));
            stops.push((
                row.changed_at,
                StreamStop {
                    progress: progress.remove(&row.id).unwrap_or_default(),
                    initiative,
                    teams,
                    tasks,
                },
            ));
        } else {
            preparing.push((row.position, Preparing { initiative, teams }));
        }
    }
    let has_blocked = |stop: &StreamStop| {
        stop.tasks
            .iter()
            .any(|t| t.task.state == WorkState::Blocked)
    };
    stops.sort_by(|(a_at, a), (b_at, b)| {
        has_blocked(b)
            .cmp(&has_blocked(a))
            .then_with(|| a_at.cmp(b_at))
            .then_with(|| a.initiative.short_code.cmp(&b.initiative.short_code))
    });
    preparing.sort_by(|(a_at, a), (b_at, b)| {
        a_at.cmp(b_at)
            .then_with(|| a.initiative.short_code.cmp(&b.initiative.short_code))
    });
    Ok(StreamStandup {
        stops: stops.into_iter().map(|(_, stop)| stop).collect(),
        preparing: preparing.into_iter().map(|(_, item)| item).collect(),
    })
}
