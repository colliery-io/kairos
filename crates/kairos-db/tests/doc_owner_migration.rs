//! KAIROS-T-0893 — the migration `doc_owner_team`, on the data of a tenant.
//!
//! - a document and an ADR of a delivery board or an ADR board get the team
//!   of the board, an archived one too,
//! - a document of a strategy board and an ADR with no team belong to the
//!   organization (`team_id` NULL),
//! - nothing else of a row changes,
//! - a second run does not take back a later change of owner.
//!
//! The next migrations: the board of a document goes, and `write_docs` takes
//! the place of two board capabilities.
//!
//! Against real Postgres from the compose stack. Each test owns a scratch
//! database.

#[path = "common/adr_boards.rs"]
mod adr_boards;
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

/// The migration that removes `documents.board_id`, after the two above.
const NO_BOARD_UP: &str =
    include_str!("../migrations/tenant/2026-12-28-000400_documents_have_no_board/up.sql");
const NO_BOARD_DOWN: &str =
    include_str!("../migrations/tenant/2026-12-28-000400_documents_have_no_board/down.sql");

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

/// A scratch database with the tenant `acme` and one user, pinned.
fn tenant(base_name: &str) -> (PgConnection, scratch::ScratchGuard) {
    let admin_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let name: &'static str = Box::leak(scratch::scratch_db_name(base_name).into_boxed_str());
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
    let guard = scratch::ScratchGuard::new(name);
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
    // The migrations of this file ran before KAIROS-T-0894.
    adr_boards::back(&mut conn);
    conn.batch_execute(
        "INSERT INTO boards (name, slug, board_level, code_prefix) \
         VALUES ('Decisions', 'adrs', 'adr', 'ACME')",
    )
    .expect("the ADR board of the organization");
    (conn, guard)
}

#[test]
fn a_doc_gets_the_team_of_its_board_or_the_organization() {
    let (mut conn, _guard) = tenant("kairos_doc_owner_t0893_test");
    // The state before KAIROS-T-0893: a document has a board, and no team.
    conn.batch_execute(NO_BOARD_DOWN)
        .expect("the column of the board");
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

    // The board of a document goes, and its owner and the rest stay.
    let owned = format!("{:?}", owners(&mut conn));
    conn.batch_execute(NO_BOARD_UP).expect("no board");
    conn.batch_execute(NO_BOARD_UP).expect("no board, again");
    assert!(!rest(&mut conn).contains("\"board_id\": \"00000000-0000-7000-8000-0000000000a1\""));
    assert_eq!(format!("{:?}", owners(&mut conn)), owned);

    // The way back: the delivery board of the team, and a strategy board for
    // the organization.
    conn.batch_execute(NO_BOARD_DOWN).expect("down");
    let boards: Vec<Row> = sql_query(
        "SELECT d.short_code, b.slug AS team FROM documents d \
           JOIN boards b ON b.id = d.board_id ORDER BY 1",
    )
    .load(&mut conn)
    .expect("reading the boards");
    let boards: Vec<(&str, &str)> = boards
        .iter()
        .map(|r| (r.short_code.as_str(), r.team.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        boards,
        [
            ("ORG-D-0001", "strategy"),
            ("TEAM-D-0001", "strategy"),
            ("TEAM-D-0002", "a-work"),
            ("TEAM-D-0003", "a-work"),
        ]
    );
}

const CAPABILITY_UP: &str =
    include_str!("../migrations/tenant/2026-12-28-000300_write_docs_capability/up.sql");
const CAPABILITY_DOWN: &str =
    include_str!("../migrations/tenant/2026-12-28-000300_write_docs_capability/down.sql");

#[derive(QueryableByName)]
struct NameAndList {
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Nullable<Text>)]
    list: Option<String>,
}

/// `name -> the capabilities of the scope`, `None` for no scope.
fn scopes(conn: &mut PgConnection) -> Vec<(String, Option<String>)> {
    sql_query(
        "SELECT name, array_to_string(scope_capabilities, ',') AS list FROM api_keys ORDER BY name",
    )
    .load::<NameAndList>(conn)
    .expect("reading the scopes")
    .into_iter()
    .map(|r| (r.name, r.list))
    .collect()
}

/// A key that could write documents or ADRs can still write docs, and a key
/// that could not does not get the right. The board grants of the two names
/// go, and no other grant does.
#[test]
fn write_docs_takes_the_place_of_the_two_capabilities() {
    let (mut conn, _guard) = tenant("kairos_write_docs_t0893_test");
    conn.batch_execute(
        "INSERT INTO api_keys (user_id, name, token_hash, prefix, created_by, scope_capabilities, \
                               scope_boards) \
         SELECT u.id, v.name, v.name, 'p', u.id, v.scope, \
                CASE WHEN v.name = 'on a board' \
                     THEN ARRAY(SELECT id FROM boards WHERE slug = 'strategy') END \
           FROM (VALUES \
             ('both', ARRAY['manage_adrs','manage_documents','purge']), \
             ('documents', ARRAY['manage_documents','manage_tasks']), \
             ('adrs', ARRAY['manage_adrs']), \
             ('on a board', ARRAY['manage_documents']), \
             ('neither', ARRAY['manage_tasks']), \
             ('glob', ARRAY['*','manage_*']), \
             ('read only', ARRAY[]::text[]), \
             ('no scope', NULL)) AS v (name, scope), public.users u; \
         INSERT INTO board_member_capabilities (board_id, user_id, capability, granted_by) \
         SELECT b.id, u.id, c, u.id FROM boards b, public.users u, \
                unnest(ARRAY['manage_documents','manage_adrs','manage_*','*','member']) AS c \
          WHERE b.slug = 'strategy';",
    )
    .expect("the keys and the grants");
    // Each user of the scratch database holds the grants; one user is there.
    let after = |list: Option<&str>| list.map(str::to_string);
    let expected = [
        ("adrs", after(Some("write_docs"))),
        ("both", after(Some("purge,write_docs"))),
        ("documents", after(Some("manage_tasks,write_docs"))),
        ("glob", after(Some("*,manage_*"))),
        ("neither", after(Some("manage_tasks"))),
        ("no scope", None),
        ("on a board", after(Some("write_docs"))),
        ("read only", after(Some(""))),
    ]
    .map(|(name, list)| (name.to_string(), list));
    for run in ["first", "second"] {
        conn.batch_execute(CAPABILITY_UP).expect("the migration");
        assert_eq!(scopes(&mut conn), expected, "the {run} run");
        let grants: Vec<NameAndList> = sql_query(
            "SELECT DISTINCT capability AS name, NULL::text AS list \
               FROM board_member_capabilities ORDER BY 1",
        )
        .load(&mut conn)
        .expect("reading the grants");
        let mut grants: Vec<&str> = grants.iter().map(|g| g.name.as_str()).collect();
        grants.sort_unstable();
        assert_eq!(grants, ["*", "manage_*", "member"], "the {run} run");
    }
    // The boards of a scope stay.
    let limited: Vec<NameAndList> = sql_query(
        "SELECT name, array_length(scope_boards, 1)::text AS list FROM api_keys \
          WHERE scope_boards IS NOT NULL",
    )
    .load(&mut conn)
    .expect("the boards");
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].list.as_deref(), Some("1"));

    // The way back gives the two names to a key with the new one.
    conn.batch_execute(CAPABILITY_DOWN).expect("down");
    let back = scopes(&mut conn);
    assert!(back.contains(&(
        "both".to_string(),
        Some("manage_adrs,manage_documents,purge".to_string())
    )));
    assert!(back.contains(&("neither".to_string(), Some("manage_tasks".to_string()))));
}

/// Run the statements of a migration and give the text of each NOTICE.
async fn notices(url: &str, sql: &str) -> Vec<String> {
    use tokio_postgres::{AsyncMessage, NoTls};
    let (client, mut connection) = tokio_postgres::connect(url, NoTls)
        .await
        .expect("a connection");
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    let reader = tokio::spawn(async move {
        while let Some(message) = std::future::poll_fn(|cx| connection.poll_message(cx)).await {
            if let AsyncMessage::Notice(notice) = message.expect("a message") {
                let _ = send.send(notice.message().to_string());
            }
        }
    });
    client
        .batch_execute("SET search_path TO org_acme, public")
        .await
        .expect("the tenant");
    client.batch_execute(sql).await.expect("the migration");
    drop(client);
    reader.await.expect("the reader");
    let mut texts = Vec::new();
    while let Some(text) = receive.recv().await {
        texts.push(text);
    }
    texts
}

/// The operator gets a line for each deleted grant, and the line says when
/// the person has no other grant on a strategy or an initiative board: such
/// a person was a member of the board through that grant.
#[tokio::test]
async fn the_migration_names_each_deleted_grant() {
    let (mut conn, _guard) = tenant("kairos_write_docs_notice_t0893_test");
    conn.batch_execute(
        "INSERT INTO public.users (external_id, user_name, email, display_name) VALUES \
            ('n-robin', 'n-robin', 'n-robin@example.test', 'Robin'), \
            ('n-sam', 'n-sam', 'n-sam@example.test', 'Sam'); \
         DELETE FROM board_member_capabilities; \
         INSERT INTO board_member_capabilities (board_id, user_id, capability, granted_by) \
         SELECT b.id, u.id, v.capability, u.id \
           FROM (VALUES ('strategy', 'n-robin', 'manage_documents'), \
                        ('strategy', 'n-robin', 'manage_adrs'), \
                        ('strategy', 'n-sam', 'manage_documents'), \
                        ('strategy', 'n-sam', 'member'), \
                        ('initiatives', 'n-sam', 'manage_documents'), \
                        ('adrs', 'n-sam', 'manage_adrs')) AS v (board, person, capability) \
           JOIN boards b ON b.slug = v.board \
           JOIN public.users u ON u.external_id = v.person;",
    )
    .expect("the grants");
    let read = |conn: &mut PgConnection, sql: &str| -> String {
        sql_query(sql)
            .get_result::<NameAndList>(conn)
            .expect("one value")
            .name
    };
    let id = |conn: &mut PgConnection, person: &str| {
        read(
            conn,
            &format!(
                "SELECT id::text AS name, NULL::text AS list FROM public.users \
                  WHERE external_id = '{person}'"
            ),
        )
    };
    let (robin, sam) = (id(&mut conn, "n-robin"), id(&mut conn, "n-sam"));
    let database = read(
        &mut conn,
        "SELECT current_database()::text AS name, NULL::text AS list",
    );
    let admin_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let (base, _) = admin_url.rsplit_once('/').expect("a database in the URL");
    let url = format!("{base}/{database}");

    let line = |capability: &str, board: &str, user: &str| {
        format!(
            "KAIROS-T-0893: deleted the grant {capability} on the board {board} of the user {user}."
        )
    };
    let only = |line: String, level: &str| {
        format!(
            "{line} ONLY GRANT: this user has no other grant on this {level} board, and cannot \
             own its items now."
        )
    };
    let mut expected = vec![
        line("manage_adrs", "adrs", &sam),
        only(line("manage_documents", "initiatives", &sam), "initiative"),
        only(line("manage_adrs", "strategy", &robin), "strategy"),
        only(line("manage_documents", "strategy", &robin), "strategy"),
        line("manage_documents", "strategy", &sam),
        "KAIROS-T-0893: deleted 5 board grant(s) of manage_documents and manage_adrs".to_string(),
    ];
    expected.sort();
    let mut said = notices(&url, CAPABILITY_UP).await;
    said.sort();
    assert_eq!(said, expected);
    // Re-runnable: a second run has nothing to name.
    assert_eq!(
        notices(&url, CAPABILITY_UP).await,
        ["KAIROS-T-0893: deleted 0 board grant(s) of manage_documents and manage_adrs"]
    );
}
