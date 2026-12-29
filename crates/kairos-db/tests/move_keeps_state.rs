//! KAIROS-A-0097: a move to a different board with `keep_state` keeps the
//! column, the claim and the dates of a task, and a done task can move. The
//! flow metrics, the time in the column and "Archive completed" by age read
//! the dates from the activity log, so each of them is checked here.
//!
//! Against real Postgres from the compose stack (A-0012 tier 2), in its
//! own scratch database like the other kairos-db integration tests.

#[path = "common/scratch.rs"]
mod scratch;

use std::collections::HashMap;

use chrono::{Days, Utc};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use uuid::Uuid;

use kairos_db::board_items::{BoardItemFilter, board_item_page, done_tasks};
use kairos_db::boards::MoveOptions;
use kairos_db::flow::{self, Flow, FlowInput};
use kairos_db::items::CreateTask;
use kairos_db::models::enums::{BoardLevel, TaskType, WorkClass};
use kairos_db::models::teams::NewTeam;
use kairos_db::models::{NewUser, TeamType, User};
use kairos_db::{
    BoardError, boards, create_board, items, provision_tenant, run_public_migrations,
    task_cancellations, task_claims,
};

const DEFAULT_DATABASE_URL: &str = "postgres://kairos:kairos@localhost:41432/kairos";
static SCRATCH_DB: scratch::ScratchName = scratch::ScratchName::new("kairos_move_keeps_state_test");

fn admin_database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string())
}

fn with_database(url: &str, db_name: &str) -> String {
    let (base, _) = url
        .rsplit_once('/')
        .expect("DATABASE_URL must contain a database path segment");
    format!("{base}/{}", scratch::scratch_db_name(db_name))
}

fn insert_user(conn: &mut PgConnection, external_id: &str, email: &str, name: &str) -> Uuid {
    use kairos_db::schema::users;
    diesel::insert_into(users::table)
        .values(NewUser {
            external_id: external_id.to_string(),
            user_name: external_id.to_string(),
            email: email.to_string(),
            display_name: name.to_string(),
        })
        .returning(User::as_returning())
        .get_result(conn)
        .expect("inserting user")
        .id
}

fn seed_team(conn: &mut PgConnection, name: &str, slug: &str, actor: Uuid) -> Uuid {
    use kairos_db::schema::teams;
    let team_id: Uuid = diesel::insert_into(teams::table)
        .values(NewTeam {
            name: name.to_string(),
            slug: slug.to_string(),
            team_type: TeamType::StreamAligned,
        })
        .returning(teams::id)
        .get_result(conn)
        .expect("inserting team");
    create_board(
        conn,
        BoardLevel::Delivery,
        name,
        &format!("{slug}-delivery"),
        kairos_db::CodePrefix::FromSlug,
        Some(team_id),
        Some(actor),
    )
    .expect("creating delivery board")
    .id
}

struct Stand {
    conn: PgConnection,
    admin: PgConnection,
    alice: Uuid,
    bob: Uuid,
    old: Uuid,
    new: Uuid,
}

const KEEP: MoveOptions = MoveOptions {
    rename: false,
    keep_state: true,
};

fn columns(conn: &mut PgConnection, board: Uuid) -> HashMap<String, Uuid> {
    use kairos_db::schema::board_columns as c;
    c::table
        .filter(c::board_id.eq(board))
        .filter(c::deleted_at.is_null())
        .select((c::name, c::id))
        .load::<(String, Uuid)>(conn)
        .expect("columns")
        .into_iter()
        .collect()
}

impl Stand {
    fn task(&mut self, board: Uuid, title: &str) -> Uuid {
        items::create_task(
            &mut self.conn,
            CreateTask {
                board_id: board,
                column_id: None,
                title,
                content: "",
                task_type: TaskType::Task,
                work_class: WorkClass::Planned,
                repository_id: None,
            },
            self.alice,
        )
        .expect("task")
        .id
    }

    /// Move the task through `path` on its board, as alice.
    fn walk(&mut self, board: Uuid, task: Uuid, path: &[&str]) {
        let ids = columns(&mut self.conn, board);
        for name in path {
            boards::transition_task(&mut self.conn, task, ids[*name], self.alice)
                .unwrap_or_else(|e| panic!("to {name}: {e}"));
        }
    }

    /// Put each row of the log of the task, and its creation, `days` earlier.
    fn age(&mut self, task: Uuid, days: i32) {
        for sql in [
            "UPDATE activity_log SET occurred_at = occurred_at - make_interval(days => $2) \
              WHERE entity_id = $1",
            "UPDATE tasks SET created_at = created_at - make_interval(days => $2) WHERE id = $1",
        ] {
            sql_query(sql)
                .bind::<diesel::sql_types::Uuid, _>(task)
                .bind::<diesel::sql_types::Integer, _>(days)
                .execute(&mut self.conn)
                .expect("ageing the log");
        }
    }

    fn keep(&mut self, task: Uuid, to: Uuid) -> boards::TaskMove {
        // bob moves: a claim of alice must not become a claim of bob.
        boards::move_task_with(&mut self.conn, task, to, self.bob, KEEP).expect("the move")
    }

    fn place(&mut self, task: Uuid) -> (Uuid, String) {
        use kairos_db::schema::{board_columns as c, tasks as t};
        t::table
            .inner_join(c::table)
            .filter(t::id.eq(task))
            .select((t::board_id, c::name))
            .first(&mut self.conn)
            .expect("the task")
    }

    fn holder(&mut self, task: Uuid) -> Option<Uuid> {
        task_claims::claim_of(&mut self.conn, task)
            .expect("claim")
            .map(|c| c.user_id)
    }

    fn flow(&mut self, board: Uuid, days_back: u64) -> Flow {
        let today = Utc::now().date_naive();
        let from = today - Days::new(days_back);
        let since = flow::start_of(from);
        let state = flow::load_board(&mut self.conn, board, since).expect("board");
        let moves = flow::load_moves(&mut self.conn, board, &state, since).expect("moves");
        flow::compute(&FlowInput::new(state, moves), from, today, Utc::now())
    }

    /// The time in the column of the card, in full days.
    fn card_age(&mut self, board: Uuid, task: Uuid) -> i64 {
        let ids: Vec<Uuid> = columns(&mut self.conn, board).into_values().collect();
        let page = board_item_page(
            &mut self.conn,
            &BoardItemFilter {
                board_id: board,
                column_ids: &ids,
                include_archived: false,
                repository_id: None,
                team: None,
                done_limit: None,
            },
            1000,
            0,
        )
        .expect("page");
        (Utc::now() - page.marks[&task].entered_column_at).num_days()
    }
}

/// Log rows of one task: a walk in the test takes milliseconds, so the
/// start and the end get their own dates.
fn date_step(s: &mut Stand, task: Uuid, to: &str, days: i32) {
    let rows = sql_query(
        "UPDATE activity_log SET occurred_at = now() - make_interval(days => $3) \
          WHERE entity_id = $1 AND action IN ('transition', 'cancel') \
            AND split_part(details, ' reason:', 1) LIKE '%->' || $2",
    )
    .bind::<diesel::sql_types::Uuid, _>(task)
    .bind::<diesel::sql_types::Text, _>(to)
    .bind::<diesel::sql_types::Integer, _>(days)
    .execute(&mut s.conn)
    .expect("dating a step");
    assert_eq!(rows, 1, "one step to {to}");
}

fn stand() -> Stand {
    let admin_url = admin_database_url();
    let mut admin = PgConnection::establish(&admin_url)
        .unwrap_or_else(|e| panic!("cannot connect to compose postgres at {admin_url}: {e}"));
    sql_query(format!("DROP DATABASE IF EXISTS {SCRATCH_DB} WITH (FORCE)"))
        .execute(&mut admin)
        .expect("dropping scratch database");
    sql_query(format!("CREATE DATABASE {SCRATCH_DB}"))
        .execute(&mut admin)
        .expect("creating scratch database");
    let url = with_database(&admin_url, &SCRATCH_DB);
    let mut conn = PgConnection::establish(&url).expect("connecting to scratch database");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    sql_query("SET search_path TO org_acme, public")
        .execute(&mut conn)
        .expect("pinning search_path");
    let alice = insert_user(&mut conn, "dex|alice", "alice@acme.test", "Alice");
    let bob = insert_user(&mut conn, "dex|bob", "bob@acme.test", "Bob");
    let old = seed_team(&mut conn, "Old", "old", alice);
    let new = seed_team(&mut conn, "New", "new", alice);
    Stand {
        conn,
        admin,
        alice,
        bob,
        old,
        new,
    }
}

#[test]
fn a_move_with_keep_state_keeps_the_column_the_claim_and_the_dates() {
    let _guard = scratch::ScratchGuard::new(&SCRATCH_DB);
    let mut s = stand();
    let (old, new) = (s.old, s.new);

    // --- Active: the column and the claimant, also when bob moves it.
    let active = s.task(old, "In progress");
    s.walk(old, active, &["Todo", "Active"]);
    s.age(active, 10);
    let moved = s.keep(active, new);
    assert!(moved.kept_state);
    assert_eq!(s.place(active), (new, "Active".to_string()));
    assert_eq!(s.holder(active), Some(s.alice), "the claim stays");
    assert_eq!(s.card_age(new, active), 10, "the time in the column stays");
    let ageing = s.flow(new, 30).ageing;
    assert_eq!(ageing.len(), 1);
    assert!((ageing[0].age_days - 10.0).abs() < 0.1, "{ageing:?}");

    // --- Active with no claim: the person who moves it does not take it.
    let free = s.task(old, "Free");
    s.walk(old, free, &["Todo", "Active"]);
    task_claims::release(&mut s.conn, free, s.alice).expect("release");
    s.keep(free, new);
    assert_eq!(s.place(free).1, "Active");
    assert_eq!(s.holder(free), None, "a free task stays free");

    // --- Blocked keeps its claim.
    let blocked = s.task(old, "Blocked");
    s.walk(old, blocked, &["Todo", "Active", "Blocked"]);
    s.keep(blocked, new);
    assert_eq!(s.place(blocked), (new, "Blocked".to_string()));
    assert_eq!(s.holder(blocked), Some(s.alice));

    // --- Completed: refused without the option, done with it, and the
    // dates stay for the metrics, for a range that starts before the start,
    // between the start and the end, and between the end and the move.
    let done = s.task(old, "Finished");
    s.walk(old, done, &["Todo", "Active", "Completed"]);
    s.age(done, 30);
    date_step(&mut s, done, "Active", 25);
    date_step(&mut s, done, "Completed", 20);
    let err = boards::move_task(&mut s.conn, done, new, s.bob).expect_err("a done task");
    assert!(matches!(err, BoardError::TaskDoneOnMove { .. }), "{err}");
    s.keep(done, new);
    assert_eq!(s.place(done), (new, "Completed".to_string()));
    assert_eq!(s.card_age(new, done), 20);
    for days_back in [60, 22] {
        let flow = s.flow(new, days_back);
        assert_eq!(flow.done_count(), 1, "range {days_back}");
        assert_eq!(flow.cycle_times.len(), 1, "range {days_back}");
        assert!(
            (flow.cycle_times[0].days - 5.0).abs() < 0.1,
            "range {days_back}: {:?}",
            flow.cycle_times
        );
    }
    let recent = s.flow(new, 5);
    assert_eq!(recent.done_count(), 0, "it was not completed this week");
    let completed = recent.cfd_columns.iter().position(|c| c == "Completed");
    assert_eq!(
        recent.cfd[0].counts[completed.expect("the column")],
        1,
        "it is in Completed on the first day of the range"
    );
    // "Archive completed" by age reads the same time.
    let older = |s: &mut Stand, days| {
        done_tasks(&mut s.conn, new, Some(days))
            .expect("done tasks")
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    assert_eq!(older(&mut s, 19), vec![done]);
    assert!(older(&mut s, 21).is_empty());

    // --- It moves back, and once more: the first dates stay.
    s.keep(done, old);
    assert_eq!(s.card_age(old, done), 20);
    let flow = s.flow(old, 60);
    assert_eq!(flow.cycle_times.len(), 1);
    assert!((flow.cycle_times[0].days - 5.0).abs() < 0.1);
    let last = flow.cfd.last().expect("today").counts.iter().sum::<i64>();
    assert_eq!(last, 1, "it is on the board today");
    // A move to a done column with a different name keeps the date too.
    let completed = columns(&mut s.conn, new)["Completed"];
    boards::rename_column(&mut s.conn, completed, "Shipped", s.alice).expect("rename column");
    s.keep(done, new);
    assert_eq!(s.place(done), (new, "Shipped".to_string()));
    assert_eq!(s.card_age(new, done), 20);
    let flow = s.flow(new, 60);
    assert_eq!(flow.cycle_times.len(), 1);
    assert!((flow.cycle_times[0].days - 5.0).abs() < 0.1, "{flow:?}");

    // --- A cancelled task keeps its mark.
    let cancelled = s.task(old, "Not needed");
    task_cancellations::cancel_task(&mut s.conn, cancelled, "a copy", s.alice).expect("cancel");
    s.age(cancelled, 7);
    let before = task_cancellations::mark_of(&mut s.conn, cancelled)
        .expect("mark")
        .expect("a mark");
    s.keep(cancelled, new);
    let after = task_cancellations::mark_of(&mut s.conn, cancelled)
        .expect("mark")
        .expect("the mark stays");
    assert_eq!(
        (after.reason, after.cancelled_at),
        (before.reason, before.cancelled_at)
    );
    assert_eq!(s.card_age(new, cancelled), 7);

    // --- A task with no move keeps the date of its creation.
    let backlog = s.task(old, "Backlog");
    s.age(backlog, 12);
    s.keep(backlog, new);
    assert_eq!(s.place(backlog).1, "Backlog");
    assert_eq!(s.card_age(new, backlog), 12);

    // --- No column of the same name: an open task goes to the entry
    // column, a move of today: the claim ends and the time starts again.
    let todo = columns(&mut s.conn, new)["Todo"];
    boards::rename_column(&mut s.conn, todo, "Next", s.alice).expect("rename column");
    let unmatched = s.task(old, "No match");
    s.walk(old, unmatched, &["Todo"]);
    s.age(unmatched, 9);
    let moved = s.keep(unmatched, new);
    assert!(!moved.kept_state);
    assert_eq!(s.place(unmatched).1, "Backlog");
    assert_eq!(s.card_age(new, unmatched), 0);

    // --- The name matches and the done flag does not: the move does not
    // complete an open task.
    let blocked_column = columns(&mut s.conn, new)["Blocked"];
    boards::set_column_done(&mut s.conn, blocked_column, true, s.alice).expect("done flag");
    let open = s.task(old, "Open");
    s.walk(old, open, &["Todo", "Active", "Blocked"]);
    assert!(!s.keep(open, new).kept_state);
    assert_eq!(s.place(open).1, "Backlog");
    assert_eq!(s.holder(open), None);

    // --- A column of the same name that holds no claims ends the claim, and
    // the move says so.
    let active = columns(&mut s.conn, new)["Active"];
    sql_query(format!(
        "UPDATE board_columns SET claims = false, keeps_claims = false WHERE id = '{active}'"
    ))
    .execute(&mut s.conn)
    .expect("a column with no claims");
    let held = s.task(old, "Held");
    s.walk(old, held, &["Todo", "Active"]);
    let moved = s.keep(held, new);
    assert!(moved.kept_state && moved.claim_ended, "{moved:?}");
    assert_eq!(s.place(held).1, "Active");
    assert_eq!(s.holder(held), None);

    // --- A board with no done column refuses a done task and names itself.
    for name in ["Blocked", "Shipped"] {
        let id = columns(&mut s.conn, new)[name];
        boards::set_column_done(&mut s.conn, id, false, s.alice).expect("done flag");
    }
    let last = s.task(old, "Done, nowhere to go");
    s.walk(old, last, &["Todo", "Active", "Completed"]);
    let err = boards::move_task_with(&mut s.conn, last, new, s.bob, KEEP).expect_err("refused");
    assert!(matches!(err, BoardError::NoDoneColumn { .. }), "{err}");
    assert!(err.to_string().contains("new-delivery"), "{err}");
    assert_eq!(s.place(last), (old, "Completed".to_string()));

    drop(s.conn);
    sql_query(format!("DROP DATABASE IF EXISTS {SCRATCH_DB} WITH (FORCE)"))
        .execute(&mut s.admin)
        .expect("dropping scratch database");
}
