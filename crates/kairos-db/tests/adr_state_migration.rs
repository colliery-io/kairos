//! KAIROS-T-0894 — the migrations `adr_state` and `adrs_have_no_board`, on the
//! data of a tenant: a board with the default columns, a board with other
//! names, an archived ADR, an ADR on no board, the edges, the grants, a key
//! and a dispatch target of an ADR board.
//!
//! The tenant is made with each migration of today. The two down migrations
//! then give the old tables back, and the test fills them.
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

const STATE_UP: &str = include_str!("../migrations/tenant/2026-12-28-000600_adr_state/up.sql");
const STATE_DOWN: &str = include_str!("../migrations/tenant/2026-12-28-000600_adr_state/down.sql");
const BOARD_UP: &str =
    include_str!("../migrations/tenant/2026-12-28-000700_adrs_have_no_board/up.sql");
const BOARD_DOWN: &str =
    include_str!("../migrations/tenant/2026-12-28-000700_adrs_have_no_board/down.sql");

/// The boards, and an ADR for each case. `code|column|maker|date|archived`.
const DATA: &str = "
    INSERT INTO teams (name, slug, team_type) VALUES
        ('Web', 'web', 'stream_aligned'), ('Data', 'data', 'stream_aligned');
    INSERT INTO boards (name, slug, board_level, team_id, code_prefix) VALUES
        ('Decisions', 'adrs', 'adr', NULL, 'ACME'),
        ('Web decisions', 'web-adrs', 'adr', (SELECT id FROM teams WHERE slug = 'web'), 'WEB'),
        ('Data decisions', 'data-adrs', 'adr', (SELECT id FROM teams WHERE slug = 'data'), 'DATA');
    INSERT INTO board_columns (board_id, name, position, is_done)
    SELECT b.id, c.name, c.position, c.is_done
      FROM boards b, (VALUES ('Draft', 0, false), ('Discussion', 1, false),
                             ('Decided', 2, true), ('Superseded', 3, true))
                     AS c (name, position, is_done)
     WHERE b.slug IN ('adrs', 'web-adrs');
    INSERT INTO board_columns (board_id, name, position, is_done)
    SELECT b.id, c.name, c.position, c.is_done
      FROM boards b, (VALUES ('Ideas', 0, false), ('Accepted', 1, true))
                     AS c (name, position, is_done)
     WHERE b.slug = 'data-adrs';
    INSERT INTO board_transitions (board_id, from_column_id, to_column_id)
    SELECT f.board_id, f.id, t.id FROM board_columns f JOIN board_columns t
        ON t.board_id = f.board_id AND t.position = f.position + 1
      JOIN boards b ON b.id = f.board_id AND b.board_level = 'adr';
    INSERT INTO adrs (short_code, title, board_id, column_id, team_id, decision_maker,
                      decision_date, deleted_at, created_by, updated_by, updated_at)
    SELECT v.code, 'An ADR', b.id, c.id, b.team_id, v.maker, v.day::date,
           CASE WHEN v.archived THEN now() END,
           gen_random_uuid(), gen_random_uuid(), '2026-10-01'
      FROM (VALUES
        ('WEB-A-0001', 'web-adrs', 'Draft', NULL, NULL, false),
        ('WEB-A-0002', 'web-adrs', 'Discussion', NULL, NULL, false),
        ('WEB-A-0003', 'web-adrs', 'Decided', NULL, NULL, false),
        ('WEB-A-0004', 'web-adrs', 'Superseded', 'Sam', '2026-10-01', false),
        ('WEB-A-0005', 'web-adrs', 'Draft', 'Robin', '2026-10-02', false),
        ('WEB-A-0006', 'web-adrs', 'Draft', NULL, '2026-10-03', false),
        ('WEB-A-0007', 'web-adrs', 'Draft', '  ', '2026-10-03', false),
        ('WEB-A-0008', 'web-adrs', 'Draft', 'Robin', NULL, false),
        ('WEB-A-0009', 'web-adrs', 'Draft', 'Robin', '2026-10-04', true),
        ('WEB-A-0010', 'web-adrs', 'Superseded', NULL, NULL, false),
        ('WEB-A-0011', 'web-adrs', 'Decided', NULL, NULL, false),
        ('WEB-A-0012', 'web-adrs', 'Decided', NULL, NULL, false),
        ('DATA-A-0001', 'data-adrs', 'Ideas', NULL, NULL, false),
        ('DATA-A-0002', 'data-adrs', 'Accepted', NULL, NULL, false),
        ('ACME-A-0001', NULL, NULL, NULL, NULL, false),
        ('ACME-A-0002', 'adrs', 'Decided', NULL, NULL, false))
        AS v (code, board, col, maker, day, archived)
      LEFT JOIN boards b ON b.slug = v.board
      LEFT JOIN board_columns c ON c.board_id = b.id AND c.name = v.col;
    -- 0003 supersedes 0010. The promoted draft 0005 supersedes 0011. The draft
    -- 0001 supersedes 0012, and the archived 0009 supersedes 0003.
    INSERT INTO item_relationships (source_id, target_id, relationship)
    SELECT s.id, t.id, 'supersedes'
      FROM (VALUES ('WEB-A-0003', 'WEB-A-0010'), ('WEB-A-0005', 'WEB-A-0011'),
                   ('WEB-A-0001', 'WEB-A-0012'), ('WEB-A-0009', 'WEB-A-0003'))
           AS e (source, target)
      JOIN adrs s ON s.short_code = e.source
      JOIN adrs t ON t.short_code = e.target;
    INSERT INTO public.users (id, external_id, user_name, email, display_name) VALUES
        ('00000000-0000-7000-8000-000000000001', 'robin', 'robin', 'robin@example.test', 'Robin');
    INSERT INTO board_member_capabilities (board_id, user_id, capability, granted_by)
    SELECT id, '00000000-0000-7000-8000-000000000001', 'approve_proposals',
           '00000000-0000-7000-8000-000000000001'
      FROM boards WHERE slug IN ('web-adrs', 'strategy');
    INSERT INTO webhook_targets (board_id, name, url, secret_ciphertext, secret_nonce,
                                 secret_key_id, created_by)
    SELECT id, 'Decision bot', 'https://example.test/hook', '', '', 'k', gen_random_uuid()
      FROM boards WHERE slug = 'adrs';
    INSERT INTO api_keys (user_id, name, token_hash, prefix, created_by, scope_capabilities,
                          scope_boards)
    SELECT '00000000-0000-7000-8000-000000000001', 'decisions', 'h', 'p',
           '00000000-0000-7000-8000-000000000001', ARRAY['write_docs'], ARRAY[id]
      FROM boards WHERE slug = 'web-adrs';
";

#[derive(QueryableByName, Debug, PartialEq, Eq)]
struct Row {
    #[diesel(sql_type = Text)]
    code: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<Text>)]
    before: Option<String>,
}

#[derive(QueryableByName)]
struct One {
    #[diesel(sql_type = Text)]
    one: String,
}

fn one(conn: &mut PgConnection, sql: &str) -> String {
    sql_query(format!("SELECT COALESCE(({sql})::text, '') AS one"))
        .get_result::<One>(conn)
        .expect("one value")
        .one
}

fn states(conn: &mut PgConnection) -> Vec<(String, String, Option<String>)> {
    sql_query(
        "SELECT short_code AS code, state, superseded_from AS before FROM adrs ORDER BY short_code",
    )
    .load::<Row>(conn)
    .expect("the states")
    .into_iter()
    .map(|row| (row.code, row.state, row.before))
    .collect()
}

/// A tenant on the migration before the two, with [`DATA`].
fn tenant(base_name: &str) -> (PgConnection, String, scratch::ScratchGuard) {
    let admin_url = scratch::admin_database_url();
    let name: &'static str = Box::leak(scratch::scratch_db_name(base_name).into_boxed_str());
    let mut admin = PgConnection::establish(&admin_url)
        .expect("compose postgres (is the stack up? `angreal services up`)");
    for sql in [
        format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        format!("CREATE DATABASE {name}"),
    ] {
        sql_query(sql).execute(&mut admin).expect("scratch");
    }
    let guard = scratch::ScratchGuard::new(name);
    let (base, _) = admin_url.rsplit_once('/').expect("a database in the URL");
    let url = format!("{base}/{name}");
    let mut conn = PgConnection::establish(&url).expect("scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    conn.batch_execute("SET search_path TO org_acme, public")
        .expect("the tenant");
    conn.batch_execute(BOARD_DOWN).expect("down: the board");
    conn.batch_execute(STATE_DOWN).expect("down: the state");
    conn.batch_execute(DATA).expect("the data");
    (conn, url, guard)
}

/// Run a migration and give the text of each NOTICE, with no prefix.
async fn notices(url: &str, sql: &str) -> Vec<String> {
    use tokio_postgres::{AsyncMessage, NoTls};
    let (client, mut connection) = tokio_postgres::connect(url, NoTls).await.expect("connect");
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
        if let Some(text) = text.strip_prefix("KAIROS-T-0894: ") {
            texts.push(text.to_string());
        }
    }
    texts
}

fn expected() -> Vec<(String, String, Option<String>)> {
    [
        ("ACME-A-0001", "draft", None),
        ("ACME-A-0002", "decided", None),
        ("DATA-A-0001", "draft", None),
        ("DATA-A-0002", "decided", None),
        ("WEB-A-0001", "draft", None),
        ("WEB-A-0002", "draft", None),
        // An archived ADR supersedes nothing.
        ("WEB-A-0003", "decided", None),
        ("WEB-A-0004", "superseded", Some("decided")),
        ("WEB-A-0005", "decided", None),
        ("WEB-A-0006", "draft", None),
        ("WEB-A-0007", "draft", None),
        ("WEB-A-0008", "draft", None),
        ("WEB-A-0009", "decided", None),
        ("WEB-A-0010", "superseded", Some("decided")),
        // The source was a draft with a decision, so it is decided now.
        ("WEB-A-0011", "superseded", Some("decided")),
        // The source stays a draft.
        ("WEB-A-0012", "decided", None),
    ]
    .map(|(code, state, before)| (code.into(), state.into(), before.map(str::to_string)))
    .to_vec()
}

#[tokio::test]
async fn each_adr_gets_the_state_of_its_column_and_the_notices_name_the_rest() {
    let (mut conn, url, _guard) = tenant("kairos_adr_state_migration_t0894");
    let said = notices(&url, STATE_UP).await;
    assert_eq!(states(&mut conn), expected());
    assert_eq!(
        said,
        [
            "the ADR board data-adrs has the column \"Accepted\", which is no default name. Its 1 \
             ADR(s) get the state decided.",
            "the ADR board data-adrs has the column \"Ideas\", which is no default name. Its 1 \
             ADR(s) get the state draft.",
            "WEB-A-0005 is decided now: Robin decided it on 2026-10-02.",
            "WEB-A-0006 stays a draft: it has the decision date 2026-10-03 and names no person.",
            "WEB-A-0007 stays a draft: it has the decision date 2026-10-03 and names no person.",
            "WEB-A-0009 is decided now: Robin decided it on 2026-10-04.",
            "WEB-A-0011 is superseded now, and was decided: WEB-A-0005 supersedes it.",
            "WEB-A-0004 stays superseded: no decided ADR supersedes it.",
            "6 ADR(s) in the state decided.",
            "7 ADR(s) in the state draft.",
            "3 ADR(s) in the state superseded.",
            "1 ADR(s) were on no board.",
        ]
    );
    // A second run changes nothing, also after a change by a person.
    conn.batch_execute("UPDATE adrs SET state = 'decided' WHERE short_code = 'WEB-A-0001'")
        .expect("a change");
    assert!(notices(&url, STATE_UP).await.is_empty());
    assert_eq!(states(&mut conn)[4].1, "decided");
    assert_eq!(
        one(&mut conn, "SELECT max(updated_at)::date FROM adrs"),
        "2026-10-01"
    );
}

#[tokio::test]
async fn the_adr_boards_go_and_the_way_back_gives_each_adr_a_column() {
    let (mut conn, url, _guard) = tenant("kairos_adr_boards_go_t0894");
    conn.batch_execute(STATE_UP).expect("the state");
    let robin = "00000000-0000-7000-8000-000000000001";
    assert_eq!(
        notices(&url, BOARD_UP).await,
        [
            format!(
                "deleted the grant approve_proposals on the ADR board web-adrs of the user {robin}."
            ),
            "the dispatch target \"Decision bot\" of the ADR board adrs sends nothing now."
                .to_string(),
            format!(
                "the agent key \"decisions\" of the user {robin} is limited to the ADR board(s) \
                 web-adrs. It writes no ADR now. Make a new key."
            ),
            "deleted the ADR board adrs (owner: the organization).".to_string(),
            "deleted the ADR board data-adrs (owner: data).".to_string(),
            "deleted the ADR board web-adrs (owner: web).".to_string(),
        ]
    );
    let live = "SELECT string_agg(slug, ',' ORDER BY slug) FROM boards WHERE deleted_at IS NULL";
    assert_eq!(one(&mut conn, live), "initiatives,strategy");
    // The rows stay, for an old link and for an old activity entry.
    assert_eq!(
        one(
            &mut conn,
            "SELECT t.slug FROM boards b JOIN teams t ON t.id = b.team_id WHERE b.slug = 'web-adrs'"
        ),
        "web"
    );
    let left = "SELECT count(*) FROM board_transitions t JOIN boards b ON b.id = t.board_id \
                 WHERE b.board_level = 'adr'";
    assert_eq!(one(&mut conn, left), "0");
    // The grant on a board of a different level stays.
    assert_eq!(
        one(&mut conn, "SELECT count(*) FROM board_member_capabilities"),
        "1"
    );
    let insert = conn.batch_execute(
        "INSERT INTO boards (name, slug, board_level, code_prefix) VALUES ('x', 'x', 'adr', 'XX')",
    );
    assert!(insert.is_err(), "no live ADR board can be made");
    assert_eq!(states(&mut conn), expected());
    assert_eq!(
        one(
            &mut conn,
            "SELECT count(*) FROM entity_directory WHERE entity_type = 'adr' AND board_id IS NULL"
        ),
        "16"
    );
    for up in [STATE_UP, BOARD_UP] {
        assert!(notices(&url, up).await.is_empty(), "a second run");
    }

    // The way back, and forward again: the states are the same.
    conn.batch_execute(BOARD_DOWN).expect("down");
    let column = |conn: &mut PgConnection, code: &str| {
        one(
            conn,
            &format!(
                "SELECT b.slug || '/' || c.name FROM adrs a JOIN boards b ON b.id = a.board_id \
                   JOIN board_columns c ON c.id = a.column_id WHERE a.short_code = '{code}'"
            ),
        )
    };
    assert_eq!(column(&mut conn, "WEB-A-0011"), "web-adrs/Superseded");
    assert_eq!(column(&mut conn, "WEB-A-0002"), "web-adrs/Draft");
    assert_eq!(column(&mut conn, "ACME-A-0001"), "adrs/Draft");
    assert_eq!(one(&mut conn, left), "7", "the transitions in order");
}
