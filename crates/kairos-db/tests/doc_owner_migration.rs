//! KAIROS-T-0893 — the migration `doc_owner_team`, on the data of a tenant.
//!
//! - a document and an ADR of a delivery board or an ADR board get the team
//!   of the board, an archived one too,
//! - a document of a strategy board and an ADR with no team belong to the
//!   organization (`team_id` NULL),
//! - nothing else of a row changes,
//! - a second run does not take back a later change of owner.
//!
//! Against real Postgres from the compose stack. Each test owns a scratch
//! database.

#[path = "common/scratch.rs"]
mod scratch;

use diesel::connection::SimpleConnection;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{Nullable, Text};

use kairos_db::{provision_tenant, run_public_migrations};

const DEFAULT_DATABASE_URL: &str = "postgres://kairos:kairos@localhost:41432/kairos";
const UP: &str = include_str!("../migrations/tenant/2026-12-28-000100_doc_owner_team/up.sql");
const DOWN: &str = include_str!("../migrations/tenant/2026-12-28-000100_doc_owner_team/down.sql");
const VALIDATE: &str =
    include_str!("../migrations/tenant/2026-12-28-000200_doc_owner_team_validate/up.sql");

/// Two teams with their boards, and an item for each case. The code of an
/// item says what its owner must be.
const DATA: &str = "
INSERT INTO teams (id, name, slug, team_type) VALUES
  ('00000000-0000-7000-8000-00000000000a', 'A', 'a', 'stream_aligned'),
  ('00000000-0000-7000-8000-00000000000b', 'B', 'b', 'stream_aligned');
INSERT INTO boards (id, name, slug, board_level, team_id, code_prefix) VALUES
  ('00000000-0000-7000-8000-0000000000a1', 'A', 'a-work', 'delivery',
   '00000000-0000-7000-8000-00000000000a', 'AAA'),
  ('00000000-0000-7000-8000-0000000000a2', 'A ADRs', 'a-adrs', 'adr',
   '00000000-0000-7000-8000-00000000000a', 'AAA'),
  ('00000000-0000-7000-8000-0000000000c1', 'Bets', 'bets', 'strategy',
   '00000000-0000-7000-8000-00000000000b', 'BET'),
  ('00000000-0000-7000-8000-0000000000c2', 'Shared ADRs', 'shared-adrs', 'adr', NULL, 'SHR');
INSERT INTO board_columns (id, board_id, name, position) VALUES
  ('00000000-0000-7000-8000-0000000000d2', '00000000-0000-7000-8000-0000000000a2', 'Draft', 0),
  ('00000000-0000-7000-8000-0000000000d3', '00000000-0000-7000-8000-0000000000c2', 'Draft', 0);
INSERT INTO documents (id, short_code, title, content, board_id, created_by, updated_by, deleted_at)
SELECT gen_random_uuid(), v.code, v.code, 'text', v.board::uuid, u.id, u.id, v.gone::timestamptz
  FROM (VALUES
    ('TEAM-D-0001', '00000000-0000-7000-8000-0000000000a1', NULL),
    ('TEAM-D-0002', '00000000-0000-7000-8000-0000000000a1', '2026-01-01'),
    ('TEAM-D-0003', '00000000-0000-7000-8000-0000000000a2', NULL),
    ('ORG-D-0001', '00000000-0000-7000-8000-0000000000c1', NULL)
  ) AS v (code, board, gone), public.users u;
INSERT INTO adrs (id, short_code, title, content, board_id, column_id, created_by, updated_by,
                  deleted_at)
SELECT gen_random_uuid(), v.code, v.code, 'text', v.board::uuid,
       (SELECT c.id FROM board_columns c WHERE c.board_id = v.board::uuid),
       u.id, u.id, v.gone::timestamptz
  FROM (VALUES
    ('TEAM-A-0001', '00000000-0000-7000-8000-0000000000a2', NULL),
    ('TEAM-A-0002', '00000000-0000-7000-8000-0000000000a2', '2026-01-01'),
    ('ORG-A-0001', '00000000-0000-7000-8000-0000000000c2', NULL),
    ('ORG-A-0002', NULL, NULL)
  ) AS v (code, board, gone), public.users u;
";

#[derive(QueryableByName, Debug)]
struct Row {
    #[diesel(sql_type = Text)]
    short_code: String,
    #[diesel(sql_type = Nullable<Text>)]
    team: Option<String>,
}

fn owners(conn: &mut PgConnection) -> Vec<Row> {
    sql_query(
        "SELECT i.short_code, t.slug AS team \
           FROM (SELECT short_code, team_id FROM documents \
                 UNION ALL SELECT short_code, team_id FROM adrs) AS i \
           LEFT JOIN teams t ON t.id = i.team_id ORDER BY i.short_code",
    )
    .load(conn)
    .expect("reading the owners")
}

#[derive(QueryableByName)]
struct Rows {
    #[diesel(sql_type = Text)]
    rows: String,
}

/// Each document and ADR with each column but the owner, as text.
fn rest(conn: &mut PgConnection) -> String {
    sql_query(
        "SELECT jsonb_agg(r ORDER BY r->>'short_code')::text AS rows \
           FROM (SELECT to_jsonb(d) - 'team_id' AS r FROM documents d \
                 UNION ALL SELECT to_jsonb(a) - 'team_id' FROM adrs a) AS x",
    )
    .get_result::<Rows>(conn)
    .expect("reading the items")
    .rows
}

#[test]
fn a_doc_gets_the_team_of_its_board_or_the_organization() {
    let admin_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let name: &'static str =
        Box::leak(scratch::scratch_db_name("kairos_doc_owner_t0893_test").into_boxed_str());
    let mut admin = PgConnection::establish(&admin_url)
        .expect("compose postgres (is the stack up? `angreal services up`)");
    for sql in [
        format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        format!("CREATE DATABASE {name}"),
    ] {
        sql_query(sql)
            .execute(&mut admin)
            .expect("scratch database");
    }
    let _guard = scratch::ScratchGuard::new(name);
    let (base, _) = admin_url.rsplit_once('/').expect("a database in the URL");
    let mut conn = PgConnection::establish(&format!("{base}/{name}")).expect("scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    conn.batch_execute(
        "SET search_path TO org_acme, public; \
         INSERT INTO public.users (id, external_id, user_name, email, display_name) \
         VALUES (gen_random_uuid(), 'dex|robin', 'robin', 'robin@example.test', 'Robin');",
    )
    .expect("a user");
    conn.batch_execute(DATA).expect("the data");
    conn.batch_execute(DOWN).expect("the state before");
    let before = rest(&mut conn);

    conn.batch_execute(UP).expect("the migration");
    conn.batch_execute(VALIDATE).expect("the validation");
    let after = owners(&mut conn);
    assert_eq!(after.len(), 8, "{after:?}");
    for row in &after {
        let expected = row.short_code.starts_with("TEAM-").then_some("a");
        assert_eq!(row.team.as_deref(), expected, "{}", row.short_code);
    }
    assert_eq!(rest(&mut conn), before, "only the owner is new");

    // A later change of owner stays after a second run.
    conn.batch_execute("UPDATE documents SET team_id = NULL WHERE short_code = 'TEAM-D-0001'")
        .expect("a change of owner");
    conn.batch_execute(UP).expect("the second run");
    conn.batch_execute(VALIDATE).expect("the second validation");
    let again = owners(&mut conn);
    let moved = again.iter().find(|r| r.short_code == "TEAM-D-0001");
    assert_eq!(moved.expect("the document").team, None);
}
