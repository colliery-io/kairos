//! KAIROS-T-0819 (COLLIERY-I-0726, KAIROS-A-0090): a strategy has no
//! hypothesis. The tenant migration `strategy_no_hypothesis` keeps each
//! stored hypothesis as a note of its strategy, then drops the column.
//!
//! - A new tenant has no column `strategies.hypothesis`.
//! - A strategy with a hypothesis gets 1 note with the text, as its next
//!   note. A strategy with none, or with spaces only, gets no note.
//! - The content and the version of the strategy do not change.
//! - A second run changes nothing.
//!
//! Against real Postgres from the compose stack (A-0012 tier 2). The test
//! owns a scratch database.

#[path = "common/scratch.rs"]
mod scratch;

use diesel::connection::SimpleConnection;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{BigInt, Integer, Nullable, Text, Uuid as SqlUuid};
use uuid::Uuid;

use kairos_db::items::{self, CreateStrategy};
use kairos_db::models::{NewUser, User};
use kairos_db::{provision_tenant, run_public_migrations};

const UP: &str =
    include_str!("../migrations/tenant/2026-12-23-000100_strategy_no_hypothesis/up.sql");
const DOWN: &str =
    include_str!("../migrations/tenant/2026-12-23-000100_strategy_no_hypothesis/down.sql");

const DEFAULT_DATABASE_URL: &str = "postgres://kairos:kairos@localhost:41432/kairos";

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName, Debug, PartialEq)]
struct Note {
    #[diesel(sql_type = Integer)]
    seq: i32,
    #[diesel(sql_type = Nullable<Text>)]
    author_name: Option<String>,
    #[diesel(sql_type = Text)]
    text: String,
}

fn has_column(conn: &mut PgConnection) -> bool {
    sql_query(
        "SELECT count(*) AS count FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = 'strategies' \
         AND column_name = 'hypothesis'",
    )
    .get_result::<Count>(conn)
    .expect("the columns")
    .count
        == 1
}

fn notes(conn: &mut PgConnection, item: Uuid) -> Vec<Note> {
    sql_query("SELECT seq, author_name, text FROM item_notes WHERE item_id = $1 ORDER BY seq")
        .bind::<SqlUuid, _>(item)
        .load(conn)
        .expect("the notes")
}

#[test]
fn the_migration_keeps_each_hypothesis_as_a_note_and_drops_the_column() {
    let name = scratch::scratch_db_name("strategy_no_hypothesis");
    let _guard = scratch::ScratchGuard::new(&name);
    let admin_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let mut admin = PgConnection::establish(&admin_url).unwrap_or_else(|e| {
        panic!(
            "cannot connect to compose postgres at {admin_url}: {e} \
             (is the stack up? `angreal services up`)"
        )
    });
    sql_query(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .execute(&mut admin)
        .expect("dropping scratch database");
    sql_query(format!("CREATE DATABASE {name}"))
        .execute(&mut admin)
        .expect("creating scratch database");
    let (base, _) = admin_url.rsplit_once('/').expect("a database path");
    let mut conn =
        PgConnection::establish(&format!("{base}/{name}")).expect("the scratch database");
    run_public_migrations(&mut conn).expect("running public migrations");
    provision_tenant(&mut conn, "colliery", "Colliery").expect("provisioning colliery");
    sql_query("SET search_path TO org_colliery, public")
        .execute(&mut conn)
        .expect("pinning search_path");

    // A new tenant has no column.
    assert!(!has_column(&mut conn), "a new tenant has no hypothesis");

    let user: Uuid = {
        use kairos_db::schema::users;
        diesel::insert_into(users::table)
            .values(NewUser {
                external_id: "dex|robin".into(),
                user_name: "dex|robin".into(),
                email: "robin@colliery.test".into(),
                display_name: "Robin".into(),
            })
            .returning(User::as_returning())
            .get_result(&mut conn)
            .expect("inserting user")
            .id
    };
    let board: Uuid = {
        use kairos_db::schema::boards::dsl;
        dsl::boards
            .filter(dsl::slug.eq("strategy"))
            .select(dsl::id)
            .first(&mut conn)
            .expect("the strategy board")
    };
    let mut strategy = |title: &str| -> Uuid {
        items::create_strategy(
            &mut conn,
            CreateStrategy {
                board_id: board,
                column_id: None,
                title,
                content: "",
            },
            user,
        )
        .expect("creating a strategy")
        .id
    };
    let with_text = strategy("With a hypothesis");
    let with_note = strategy("With a hypothesis and a note");
    let with_spaces = strategy("With spaces");
    let with_none = strategy("With none");

    // The state of a tenant of the release before: the column, and values.
    conn.batch_execute(DOWN)
        .expect("the column of the release before");
    assert!(has_column(&mut conn));
    for (item, text) in [
        (with_text, "  Demand exists.  "),
        (with_note, "Costs fall."),
        (with_spaces, "   "),
    ] {
        sql_query("UPDATE strategies SET hypothesis = $1 WHERE id = $2")
            .bind::<Text, _>(text)
            .bind::<SqlUuid, _>(item)
            .execute(&mut conn)
            .expect("a stored hypothesis");
    }
    sql_query(
        "INSERT INTO item_notes (item_id, seq, author_id, text) VALUES ($1, 1, $2, 'A note.')",
    )
    .bind::<SqlUuid, _>(with_note)
    .bind::<SqlUuid, _>(user)
    .execute(&mut conn)
    .expect("a note of a person");
    let before: Vec<(Uuid, i32, String)> = {
        use kairos_db::schema::strategies::dsl;
        dsl::strategies
            .order(dsl::short_code.asc())
            .select((dsl::id, dsl::version, dsl::content))
            .load(&mut conn)
            .expect("the strategies")
    };

    for _ in 0..2 {
        conn.batch_execute(UP).expect("the migration");
        assert!(!has_column(&mut conn), "the column is gone");
        let found = notes(&mut conn, with_text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].seq, 1);
        assert_eq!(found[0].author_name.as_deref(), Some("Kairos"));
        assert!(
            found[0]
                .text
                .starts_with("Hypothesis\n\nDemand exists.\n\n"),
            "{}",
            found[0].text
        );
        assert!(found[0].text.contains("KAIROS-A-0090"));
        let found = notes(&mut conn, with_note);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!((found[0].seq, found[0].text.as_str()), (1, "A note."));
        assert_eq!(found[1].seq, 2);
        assert!(found[1].text.starts_with("Hypothesis\n\nCosts fall.\n\n"));
        assert!(notes(&mut conn, with_spaces).is_empty());
        assert!(notes(&mut conn, with_none).is_empty());
    }
    let after: Vec<(Uuid, i32, String)> = {
        use kairos_db::schema::strategies::dsl;
        dsl::strategies
            .order(dsl::short_code.asc())
            .select((dsl::id, dsl::version, dsl::content))
            .load(&mut conn)
            .expect("the strategies")
    };
    assert_eq!(before, after, "no content and no version changes");

    drop(conn);
    sql_query(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .execute(&mut admin)
        .expect("dropping scratch database");
}
