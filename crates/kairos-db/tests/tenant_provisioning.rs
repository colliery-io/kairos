//! Integration test for tenant provisioning and fleet migration
//! (KAIROS-T-0008, DDL per KAIROS-S-0004, defaults per KAIROS-A-0002/0003).
//!
//! Runs against the real compose Postgres (`angreal services up` /
//! `angreal test integration` — the database is never mocked, per
//! KAIROS-A-0012). Connection details come from `DATABASE_URL` if set,
//! otherwise the same default the angreal tooling uses.
//!
//! For isolation the test drops and recreates a dedicated scratch database
//! (`kairos_tenant_provisioning_test`) on the same server.
//!
//! Interpretations under test (recorded in KAIROS-T-0008):
//! - S-0004's DDL defines exactly 21 tenant tables + 2 views + 5 sequences
//!   (the spec header's "22 tables" is an off-by-one in the spec, not here).
//!   KAIROS-T-0025 adds `scim_tokens` (A-0016 SCIM provisioning) and
//!   KAIROS-T-0057 adds `api_keys` (A-0017 service-account API keys),
//!   bringing the tenant tree to 23 tables.
//! - Provisioning creates the strategy, initiative, and ADR boards only;
//!   delivery boards are per-team and created later, but all four
//!   `system_board_defaults` rows are seeded.

#[path = "common/scratch.rs"]
mod scratch;

use std::collections::BTreeSet;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::Text;

use diesel_migrations::MigrationHarness;
use kairos_db::migrations::{
    MigrationError, TENANT_MIGRATIONS, check_extensions, check_required_extensions,
};
use kairos_db::tenant::TenantError;
use kairos_db::{drop_tenant, migrate_all_tenants, provision_tenant, run_public_migrations};

/// Same default as `.angreal/task_db.py`'s `DATABASE_URL`.
const DEFAULT_DATABASE_URL: &str = "postgres://kairos:kairos@localhost:41432/kairos";

static SCRATCH_DB: scratch::ScratchName =
    scratch::ScratchName::new("kairos_tenant_provisioning_test");

/// The tenant tables (sorted): the 21 from the KAIROS-S-0004 DDL plus
/// `scim_tokens` (KAIROS-T-0025 / A-0016) and `api_keys` (KAIROS-T-0057 /
/// A-0017 service-account API keys).
const EXPECTED_TABLES: [&str; 85] = [
    "activity_log",
    "adrs",
    "api_keys",
    "board_agent_triage",
    "board_columns",
    "board_member_capabilities",
    "board_transitions",
    "boards",
    // KAIROS-T-0399: the breaker of the code index builder of a repository.
    "code_index_breakers",
    // KAIROS-T-0331: the runs of the code index builder.
    "code_index_builds",
    // KAIROS-T-0703: the ADRs that the code of each indexed commit cites.
    "code_index_citations",
    "code_index_refs",
    // KAIROS-T-0339: the providers of the code index summaries and vectors.
    "code_index_settings",
    // COLLIERY-T-1853: the base code index (the summary pool, the structure
    // of each commit).
    "code_index_summaries",
    "code_indexes",
    "delivery_streams",
    // KAIROS-T-0385: the agent dispatch rules of a board.
    "dispatch_rules",
    "documents",
    // KAIROS-T-0192 (A-0021 rule 6): edges an agent proposed, awaiting a human.
    "edge_proposals",
    // KAIROS-T-0636: the marks of the embedding sweep.
    "embedding_dirty",
    "forge_connections",
    // KAIROS-T-0482, KAIROS-T-0480 (COLLIERY-I-0623).
    "forge_issue_intake",
    // KAIROS-T-0670: the sync state of the issue import.
    "forge_issue_sync",
    "forge_refs",
    // KAIROS-T-0386: the GitHub write-back of a pull request.
    "github_pr_comments",
    "github_pr_writebacks",
    // KAIROS-T-0822: the images of the content of an item, and their bytes.
    "image_bytes",
    // KAIROS-T-0824: the bytes of removed images that another backend holds.
    "image_removals",
    // KAIROS-T-0823: the images that the current content of an item names.
    "image_uses",
    "images",
    "initiatives",
    // KAIROS-T-0187: the two embedding tables (A-0021 rule 2).
    "item_chunks",
    "item_embeddings",
    "item_external_refs",
    "item_history",
    // COLLIERY-T-0269: the `impacts` links of a document or of an ADR.
    "item_impacts",
    "item_links",
    "item_metadata",
    // KAIROS-T-0630: the notes of an item, a row each.
    "item_notes",
    // KAIROS-T-0411: the owner of a strategy or an initiative.
    "item_owners",
    "item_relationships",
    // KAIROS-T-0624: the stored tsvector of each item.
    "item_search",
    // KAIROS-T-0736: the watches of an item.
    "item_watches",
    // KAIROS-T-0201: sessions minted by a password login (KAIROS-I-0018).
    "metadata_definition_scopes",
    "metadata_definitions",
    "metadata_enum_options",
    // KAIROS-T-0737: the agent keys that a person muted, and the notices.
    "notice_mutes",
    "notices",
    // KAIROS-T-0550: the read state of each agent key.
    "notification_reads",
    // KAIROS-T-0381: the notifications of a person, and their settings.
    "notification_settings",
    "notifications",
    // KAIROS-T-0431: the read token of the organization for each forge host.
    "org_read_tokens",
    "repositories",
    // COLLIERY-T-3105: the encrypted read token of a repository.
    "repository_credentials",
    // KAIROS-T-0479.
    "repository_forge_filters",
    // KAIROS-T-0386: the write token of a repository.
    "repository_write_tokens",
    // KAIROS-T-0681 (KAIROS-A-0065): the request keys of the MCP writes.
    "request_keys",
    // COLLIERY-T-3100: the retired short codes.
    "retired_codes",
    "scim_tokens",
    // KAIROS-T-0731: the stored check of the typed sections of a document.
    "section_checks",
    // COLLIERY-T-3099: the sequence of each (prefix, type).
    "short_code_sequences",
    // KAIROS-T-0406: the published sites of the repositories.
    "site_files",
    "site_publishes",
    // KAIROS-T-0764: the groups of the AdHoc stand-up, and their people.
    "standup_group_people",
    "standup_groups",
    "strategies",
    // KAIROS-T-0337: the grants of `manage_structure`.
    "structure_grants",
    // KAIROS-T-0362: the mark of a cancelled task.
    "task_cancellations",
    // KAIROS-T-0359: the claim of a task in Active.
    "task_claims",
    // KAIROS-T-0506: the live state of a task.
    "task_state",
    "tasks",
    "team_announcements",
    "team_delivery_streams",
    "team_members",
    "team_page_history",
    "team_page_placements",
    "team_pages",
    "teams",
    "template_metadata",
    "template_sections",
    "templates",
    // KAIROS-T-0694 (KAIROS-A-0068): the count of the MCP refusals.
    "tool_refusals",
    // KAIROS-T-0384: the webhook targets, the deliveries and their tries.
    "webhook_deliveries",
    "webhook_delivery_tries",
    "webhook_targets",
];

const EXPECTED_VIEWS: [&str; 2] = ["entity_directory", "searchable_items"];

const EXPECTED_SEQUENCES: [&str; 5] = [
    "seq_adr_code",
    "seq_document_code",
    "seq_initiative_code",
    "seq_strategy_code",
    "seq_task_code",
];

/// Every named index a freshly provisioned tenant carries: the S-0004
/// tenant DDL (partial + GIN included) plus the ones later migrations add.
/// `board_columns_live_*` are KAIROS-T-0161's partial unique indexes. This list
/// was where evidence went to survive the fleet-upgrade block's re-pinning; that
/// block no longer re-pins (KAIROS-T-0093), and it now compares the whole schema
/// rather than named objects — so this list is a readable statement of what a
/// tenant carries, not a rescue from a test that kept forgetting.
const EXPECTED_INDEXES: [&str; 20] = [
    "board_columns_live_name_key",
    // COLLIERY-T-3099: (prefix, level) is unique among the live boards.
    "boards_live_code_prefix_key",
    "board_columns_live_position_key",
    "idx_activity_log_actor",
    // KAIROS-T-0628: entity then time; it replaces idx_activity_log_entity.
    "idx_activity_log_entity_time",
    "idx_activity_log_time",
    "idx_initiatives_board",
    "idx_initiatives_column",
    "idx_item_metadata_definition",
    "idx_item_relationships_source",
    "idx_item_relationships_target",
    // KAIROS-T-0624: the GIN index of the stored tsvector.
    "idx_item_search_tsv",
    "idx_strategies_board",
    "idx_strategies_column",
    "idx_tasks_board",
    "idx_tasks_column",
    "idx_tasks_team",
    // KAIROS-T-0411: the items that a person owns.
    "item_owners_user_id_idx",
    // KAIROS-T-0628: the read list of a person.
    "notifications_user_read_idx",
    // KAIROS-T-0359: the claims of a person.
    "task_claims_user_id_idx",
];

/// The indexes KAIROS-T-0628 dropped: each is the prefix of a unique index or
/// of `idx_activity_log_entity_time`, so it only cost writes. And the five
/// expression indexes of the tsvector that KAIROS-T-0624 dropped:
/// `idx_item_search_tsv` over the stored vector replaces them.
const DROPPED_INDEXES: [&str; 9] = [
    "idx_activity_log_entity",
    "idx_adrs_tsv",
    "idx_board_member_cap_board_user",
    "idx_documents_tsv",
    "idx_initiatives_tsv",
    "idx_item_history_item",
    "idx_item_metadata_item",
    "idx_strategies_tsv",
    "idx_tasks_tsv",
];

fn admin_database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string())
}

/// Replace the database name (final path segment) in a postgres URL.
fn with_database(url: &str, db_name: &str) -> String {
    let (base, _) = url
        .rsplit_once('/')
        .expect("DATABASE_URL must contain a database path segment");
    format!("{base}/{}", scratch::scratch_db_name(db_name))
}

#[derive(QueryableByName)]
struct NameRow {
    #[diesel(sql_type = Text)]
    name: String,
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

fn names(conn: &mut PgConnection, query: &str, param: &str) -> Vec<String> {
    let mut rows: Vec<String> = sql_query(query)
        .bind::<Text, _>(param)
        .load::<NameRow>(conn)
        .unwrap_or_else(|e| panic!("query failed: {query}: {e}"))
        .into_iter()
        .map(|r| r.name)
        .collect();
    rows.sort();
    rows
}

fn schema_tables(conn: &mut PgConnection, schema: &str) -> Vec<String> {
    names(
        conn,
        "SELECT table_name::text AS name FROM information_schema.tables \
         WHERE table_schema = $1 AND table_type = 'BASE TABLE' \
           AND table_name <> '__diesel_schema_migrations'",
        schema,
    )
}

fn schema_views(conn: &mut PgConnection, schema: &str) -> Vec<String> {
    names(
        conn,
        "SELECT table_name::text AS name FROM information_schema.views WHERE table_schema = $1",
        schema,
    )
}

fn schema_sequences(conn: &mut PgConnection, schema: &str) -> Vec<String> {
    names(
        conn,
        "SELECT sequence_name::text AS name FROM information_schema.sequences \
         WHERE sequence_schema = $1",
        schema,
    )
}

fn schema_indexes(conn: &mut PgConnection, schema: &str) -> Vec<String> {
    names(
        conn,
        "SELECT indexname::text AS name FROM pg_indexes WHERE schemaname = $1",
        schema,
    )
}

/// Everything about a tenant schema's shape that a migration can change, as one
/// comparable value (KAIROS-T-0093).
///
/// Deliberately includes index *definitions* rather than just index names: two of
/// this month's defects were a plain unique where a partial one was meant
/// (KAIROS-T-0161, KAIROS-T-0184), and a name-only comparison cannot see the
/// difference. Column types and nullability are in for the same reason — a
/// backfilled `NOT NULL` that the upgrade path leaves nullable would otherwise
/// pass.
///
/// The schema name itself is stripped from index definitions, or every row would
/// differ trivially between two tenants.
fn schema_shape(conn: &mut PgConnection, schema: &str) -> Vec<String> {
    let mut shape = Vec::new();

    for table in schema_tables(conn, schema) {
        shape.push(format!("table {table}"));
    }
    for view in schema_views(conn, schema) {
        shape.push(format!("view {view}"));
    }
    for sequence in schema_sequences(conn, schema) {
        shape.push(format!("sequence {sequence}"));
    }

    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        line: String,
    }

    let columns: Vec<Row> = sql_query(
        "SELECT table_name || '.' || column_name || ' ' || data_type || ' ' \
              || is_nullable || ' ' || coalesce(column_default, '-') AS line \
           FROM information_schema.columns \
          WHERE table_schema = $1 \
          ORDER BY table_name, column_name",
    )
    .bind::<diesel::sql_types::Text, _>(schema)
    .load(conn)
    .expect("loading columns");
    for row in columns {
        shape.push(format!("column {}", row.line));
    }

    let indexes: Vec<Row> = sql_query(
        "SELECT indexname || ' :: ' || replace(indexdef, quote_ident($1) || '.', '') AS line \
           FROM pg_indexes WHERE schemaname = $1 ORDER BY indexname",
    )
    .bind::<diesel::sql_types::Text, _>(schema)
    .load(conn)
    .expect("loading indexes");
    for row in indexes {
        shape.push(format!("index {}", row.line));
    }

    shape
}

fn schema_exists(conn: &mut PgConnection, schema: &str) -> bool {
    let rows = names(
        conn,
        "SELECT nspname::text AS name FROM pg_namespace WHERE nspname = $1",
        schema,
    );
    !rows.is_empty()
}

fn count(conn: &mut PgConnection, sql: &str) -> i64 {
    sql_query(sql)
        .get_result::<CountRow>(conn)
        .unwrap_or_else(|e| panic!("count query failed: {sql}: {e}"))
        .count
}

/// Board columns (ordered by position) for a board slug in `org_acme`.
fn board_columns(conn: &mut PgConnection, board_slug: &str) -> Vec<String> {
    sql_query(
        "SELECT c.name::text AS name FROM org_acme.board_columns c \
         JOIN org_acme.boards b ON b.id = c.board_id \
         WHERE b.slug = $1 ORDER BY c.position",
    )
    .bind::<Text, _>(board_slug)
    .load::<NameRow>(conn)
    .expect("loading board columns")
    .into_iter()
    .map(|r| r.name)
    .collect()
}

/// Transition pairs `"From -> To"` for a board slug in `org_acme`.
fn board_transitions(conn: &mut PgConnection, board_slug: &str) -> BTreeSet<String> {
    sql_query(
        "SELECT (f.name || ' -> ' || t.name)::text AS name \
         FROM org_acme.board_transitions tr \
         JOIN org_acme.boards b ON b.id = tr.board_id \
         JOIN org_acme.board_columns f ON f.id = tr.from_column_id \
         JOIN org_acme.board_columns t ON t.id = tr.to_column_id \
         WHERE b.slug = $1",
    )
    .bind::<Text, _>(board_slug)
    .load::<NameRow>(conn)
    .expect("loading board transitions")
    .into_iter()
    .map(|r| r.name)
    .collect()
}

fn transitions(pairs: &[(&str, &str)]) -> BTreeSet<String> {
    pairs.iter().map(|(f, t)| format!("{f} -> {t}")).collect()
}

#[test]
fn tenant_provisioning_lifecycle() {
    let admin_url = admin_database_url();

    // Fresh scratch database for isolation.
    let mut admin_conn = PgConnection::establish(&admin_url).unwrap_or_else(|e| {
        panic!(
            "cannot connect to compose postgres at {admin_url}: {e} \
             (is the stack up? `angreal services up`)"
        )
    });
    sql_query(format!("DROP DATABASE IF EXISTS {SCRATCH_DB} WITH (FORCE)"))
        .execute(&mut admin_conn)
        .expect("dropping scratch database");
    sql_query(format!("CREATE DATABASE {SCRATCH_DB}"))
        .execute(&mut admin_conn)
        .expect("creating scratch database");
    let _scratch_guard = scratch::ScratchGuard::new(&SCRATCH_DB);

    let scratch_url = with_database(&admin_url, &SCRATCH_DB);
    let mut conn = PgConnection::establish(&scratch_url).expect("connecting to scratch database");

    // KAIROS-T-0187: the pre-flight extension check, both ways round. The
    // positive case is what every migration run depends on; the negative case is
    // the one that matters, and it can only be exercised with a name no server
    // has — `vector` is present here by definition or nothing below would run.
    check_required_extensions(&mut conn).expect("pgvector is available on the test server");
    let missing = check_extensions(
        &mut conn,
        &[(
            "kairos_not_a_real_extension",
            "this hint should reach the operator",
        )],
    )
    .expect_err("an absent extension must be refused, not ignored");
    assert!(
        matches!(
            missing,
            MigrationError::MissingExtension {
                name: "kairos_not_a_real_extension",
                ..
            }
        ),
        "expected MissingExtension, got {missing:?}"
    );
    // The message is why the check exists at all: PostgreSQL's own wording
    // arrives from inside a migration run and says nothing about what to do.
    let said = missing.to_string();
    assert!(
        said.contains("kairos_not_a_real_extension"),
        "names it: {said}"
    );
    assert!(
        said.contains("this hint should reach the operator"),
        "carries the hint: {said}"
    );

    // Public migrations first (organizations + system_* tables).
    run_public_migrations(&mut conn).expect("running public migrations");

    // ---- provision `acme` -------------------------------------------------
    let report = provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    assert_eq!(report.schema, "org_acme");
    assert!(
        !report.migrations_applied.is_empty(),
        "first provision should apply the tenant migration tree"
    );
    assert_eq!(report.boards_created, ["strategy", "initiatives", "adrs"]);
    // COLLIERY-T-0269 added the template "Product Vision".
    // KAIROS-T-0790: one template for each item type and task type, and 11
    // document types.
    assert_eq!(
        report.templates_copied,
        kairos_db::default_templates::DEFAULT_TEMPLATES.len(),
        "each default template"
    );
    assert_eq!(
        report.metadata_definitions_copied, 8,
        "A-0003 ships 3 system metadata definitions (KAIROS-T-0078 retired \
         'Document status' — lifecycle is a documents column), and \
         KAIROS-A-0070 adds 3 for ADRs, and KAIROS-A-0089 adds 2 for \
         research work"
    );

    // Every S-0004 tenant table / view / sequence / index exists in org_acme.
    assert_eq!(
        schema_tables(&mut conn, "org_acme"),
        EXPECTED_TABLES,
        "org_acme should contain exactly the expected tenant tables"
    );
    assert_eq!(schema_views(&mut conn, "org_acme"), EXPECTED_VIEWS);
    // Both directory views REPORT liveness rather than enforcing it
    // (KAIROS-T-0156 / KAIROS-A-0020) — the column is what gives
    // "show me archived work" something to widen, and its absence is the
    // shape of the bug that made `--include-deleted` a no-op next to `q`.
    assert_eq!(
        names(
            &mut conn,
            "SELECT table_name::text AS name FROM information_schema.columns \
             WHERE table_schema = $1 AND column_name = 'deleted_at' \
               AND table_name IN ('entity_directory', 'searchable_items')",
            "org_acme",
        ),
        EXPECTED_VIEWS,
        "a freshly provisioned tenant's directory views expose deleted_at"
    );
    // Carried forward from KAIROS-T-0156's fleet-upgrade block when a re-pin
    // retired it: both views read all FIVE entity tables. It was the proof that
    // a view rebuild is a rebuild rather than a patch, and it is just as true of
    // a freshly provisioned tenant. Since KAIROS-T-0624 `searchable_items`
    // also reads `item_search`, for the stored tsvector.
    for (view, tables) in [("entity_directory", 5), ("searchable_items", 6)] {
        assert_eq!(
            count(
                &mut conn,
                &format!(
                    "SELECT count(*) FROM information_schema.view_table_usage \
                     WHERE view_schema = 'org_acme' AND view_name = '{view}'"
                )
            ),
            tables,
            "org_acme's {view} reads all five entity tables"
        );
    }
    assert_eq!(schema_sequences(&mut conn, "org_acme"), EXPECTED_SEQUENCES);
    let indexes = schema_indexes(&mut conn, "org_acme");
    for index in EXPECTED_INDEXES {
        assert!(
            indexes.contains(&index.to_string()),
            "missing index {index} in org_acme"
        );
    }
    for index in DROPPED_INDEXES {
        assert!(
            !indexes.contains(&index.to_string()),
            "index {index} in org_acme was dropped (KAIROS-T-0628, KAIROS-T-0624)"
        );
    }
    // KAIROS-T-0157: the five full-text indexes are WHOLE, not partial. A
    // partial index cannot serve a query that declines its predicate, so
    // `WHERE deleted_at IS NULL` on these would silently turn every
    // include-archived text search into a sequential scan. The name alone
    // does not say this, which is why it is asserted separately from
    // EXPECTED_INDEXES.
    assert_eq!(
        names(
            &mut conn,
            "SELECT indexname::text AS name FROM pg_indexes \
             WHERE schemaname = $1 AND indexname LIKE '%\\_tsv' \
               AND indexdef LIKE '%WHERE%'",
            "org_acme",
        ),
        Vec::<String>::new(),
        "no idx_*_tsv index is partial in a freshly provisioned tenant"
    );
    // KAIROS-T-0159, the same argument one surface over: the three
    // `idx_*_board` indexes are whole, so a board listing that asks for its
    // archived cards is still O(board) rather than O(tenant). `idx_*_column`
    // stays partial on purpose — nothing queries by column, and a narrow
    // index left available to the planner costs the default path nothing.
    assert_eq!(
        names(
            &mut conn,
            "SELECT indexname::text AS name FROM pg_indexes \
             WHERE schemaname = $1 AND indexname LIKE 'idx\\_%\\_board' \
               AND indexdef LIKE '%WHERE%'",
            "org_acme",
        ),
        Vec::<String>::new(),
        "no idx_*_board index is partial in a freshly provisioned tenant"
    );
    // KAIROS-T-0186: the vector is WEIGHTED, title above content. Since
    // KAIROS-T-0624 it is stored: the trigger function writes it, and the
    // view reads it from `item_search`, whose GIN index serves the match.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = 'org_acme' AND p.proname = 'item_search_write' \
               AND p.prosrc LIKE '%item_search_vector%'"
        ),
        1,
        "the trigger function writes the vector of item_search_vector in a freshly provisioned tenant"
    );
    // KAIROS-T-0630: the vector is weighted, and it has the text of the
    // notes; a trigger on item_notes writes it again.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = 'org_acme' AND p.proname = 'item_search_vector' \
               AND p.prosrc LIKE '%setweight%' AND p.prosrc LIKE '%item_notes%'"
        ),
        1,
        "the vector is weighted and has the notes in a freshly provisioned tenant"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'org_acme' AND c.relname = 'item_notes' \
               AND t.tgname = 'item_notes_search'"
        ),
        1,
        "a note writes the vector of its item again"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM pg_views \
             WHERE schemaname = 'org_acme' AND viewname = 'searchable_items' \
               AND definition LIKE '%item_search%'"
        ),
        1,
        "the searchable_items view reads the stored vector in a freshly provisioned tenant"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'org_acme' AND t.tgname LIKE '%\\_item\\_search\\_%'"
        ),
        15,
        "each item table has the insert, update and delete triggers of item_search"
    );
    // KAIROS-T-0187: the `vector` extension is installed once at DATABASE scope,
    // in `public` — not per tenant. Two tenants exist by the end of this test
    // and there is still exactly one extension.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace \
             WHERE e.extname = 'vector' AND n.nspname = 'public'"
        ),
        1,
        "pgvector is installed exactly once, in public"
    );
    // And the embedding columns carry the pgvector type rather than something
    // that merely parses. `udt_name` is what distinguishes them.
    assert_eq!(
        names(
            &mut conn,
            "SELECT table_name::text AS name FROM information_schema.columns \
             WHERE table_schema = $1 AND column_name = 'embedding' \
               AND udt_name = 'vector'",
            "org_acme",
        ),
        ["item_chunks", "item_embeddings"],
        "both embedding columns are the pgvector type in a freshly provisioned tenant"
    );
    // The chunk heading is NULLABLE on purpose: a sliding-window chunk from
    // text with no headings has none (A-0021 rule 3). A NOT NULL here would
    // force the chunker to invent a label, which is the one thing the rule
    // forbids.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM information_schema.columns \
             WHERE table_schema = 'org_acme' AND table_name = 'item_chunks' \
               AND column_name = 'heading' AND is_nullable = 'YES'"
        ),
        1,
        "item_chunks.heading is nullable, for chunks that sit under no heading"
    );
    // KAIROS-T-0187: the tables are not just shaped right, they WORK — vectors
    // round-trip and the distance operator is available. There is no diesel
    // model yet (KAIROS-T-0190 writes the read/write paths), so this is raw SQL
    // on purpose: it tests the schema, which is what this task delivers.
    //
    // Two rows at width 3 and one at width 4, because the column type is
    // deliberately unpinned `vector` until T-0190 knows the model. If a future
    // migration pins it to a fixed width, this insert starts failing and that is
    // the right place to find out.
    sql_query(
        "INSERT INTO org_acme.item_embeddings \
             (item_id, entity_type, embedding, provider, model, dimension, content_hash) \
         VALUES \
             ('00000000-0000-4000-8000-000000000001', 'task', '[1,0,0]', 'test', 'm3', 3, 'h1'), \
             ('00000000-0000-4000-8000-000000000002', 'task', '[0,1,0]', 'test', 'm3', 3, 'h2'), \
             ('00000000-0000-4000-8000-000000000003', 'adr',  '[1,0,0,0]', 'test', 'm4', 4, 'h3')",
    )
    .execute(&mut conn)
    .expect("vectors of differing widths insert into the unpinned column");
    // Cosine distance between two orthogonal unit vectors is exactly 1. If the
    // extension were missing or the column were text, this would not parse.
    let orthogonal = count(
        &mut conn,
        "SELECT count(*)::bigint AS count FROM org_acme.item_embeddings a, org_acme.item_embeddings b \
         WHERE a.content_hash = 'h1' AND b.content_hash = 'h2' \
           AND (a.embedding <=> b.embedding) = 1.0",
    );
    assert_eq!(
        orthogonal, 1,
        "pgvector's cosine distance operator works on the stored column"
    );
    // And the per-row dimension is what makes a model change detectable rather
    // than a silent comparison across two vector spaces.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(DISTINCT dimension)::bigint AS count FROM org_acme.item_embeddings"
        ),
        2,
        "two vector widths coexist, each recording its own dimension"
    );
    sql_query("DELETE FROM org_acme.item_embeddings")
        .execute(&mut conn)
        .expect("cleaning up the round-trip rows");

    // system_board_defaults seeded with all FOUR level configs (A-0002).
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM public.system_board_defaults"
        ),
        4
    );

    // Boards: strategy/initiative/adr present, NO delivery board at
    // provision time (delivery boards are per-team; created with teams).
    assert_eq!(
        names(
            &mut conn,
            "SELECT board_level::text AS name FROM org_acme.boards WHERE board_level <> $1",
            "__none__",
        ),
        ["adr", "initiative", "strategy"],
        "provisioning creates exactly the strategy, initiative, and adr boards"
    );

    // Columns and transitions match the A-0002 defaults exactly.
    assert_eq!(
        board_columns(&mut conn, "strategy"),
        ["Draft", "Review", "Active", "Monitoring", "Completed"]
    );
    assert_eq!(
        board_transitions(&mut conn, "strategy"),
        transitions(&[
            ("Draft", "Review"),
            ("Review", "Active"),
            ("Active", "Monitoring"),
            ("Monitoring", "Completed"),
        ])
    );
    assert_eq!(
        board_columns(&mut conn, "initiatives"),
        [
            "Discovery",
            "Design",
            "Decompose",
            "Ready",
            "Active",
            "Monitoring",
            "Completed"
        ]
    );
    assert_eq!(
        board_transitions(&mut conn, "initiatives"),
        transitions(&[
            ("Discovery", "Design"),
            ("Design", "Decompose"),
            ("Decompose", "Ready"),
            ("Ready", "Active"),
            ("Active", "Monitoring"),
            ("Monitoring", "Completed"),
        ])
    );
    assert_eq!(
        board_columns(&mut conn, "adrs"),
        ["Draft", "Discussion", "Decided", "Superseded"]
    );
    assert_eq!(
        board_transitions(&mut conn, "adrs"),
        transitions(&[
            ("Draft", "Discussion"),
            ("Discussion", "Decided"),
            ("Decided", "Superseded"),
        ])
    );

    // Templates / metadata copied from the system defaults (A-0003).
    assert_eq!(
        names(
            &mut conn,
            "SELECT slug::text AS name FROM org_acme.templates WHERE is_system_default AND slug <> $1",
            "__none__",
        ),
        {
            // KAIROS-T-0790: each default template.
            let mut slugs: Vec<&str> = kairos_db::default_templates::DEFAULT_TEMPLATES
                .iter()
                .map(|t| t.slug)
                .collect();
            slugs.sort_unstable();
            slugs
        }
    );
    assert_eq!(
        names(
            &mut conn,
            "SELECT slug::text AS name FROM org_acme.metadata_definitions \
             WHERE is_system_default AND slug <> $1",
            "__none__",
        ),
        [
            "accepted_commit",
            "complexity",
            "document_type",
            "initiative_kind",
            "priority",
            "revisit_on",
            "revisit_when",
            "timebox_end"
        ]
    );
    // KAIROS-T-0078: entity-type scopes travel with the definitions —
    // document_type is documents-only, complexity excludes initiatives.
    assert_eq!(
        names(
            &mut conn,
            "SELECT md.slug || ':' || s.entity_type AS name \
             FROM org_acme.metadata_definition_scopes s \
             JOIN org_acme.metadata_definitions md ON md.id = s.metadata_definition_id \
             WHERE md.slug <> $1 ORDER BY name",
            "__none__",
        ),
        [
            "accepted_commit:adr",
            "complexity:adr",
            "complexity:document",
            "complexity:strategy",
            "complexity:task",
            "document_type:document",
            "initiative_kind:initiative",
            "revisit_on:adr",
            "revisit_when:adr",
            "timebox_end:initiative",
            "timebox_end:task",
        ]
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM org_acme.metadata_enum_options"
        ),
        16
    );
    assert_eq!(
        count(&mut conn, "SELECT count(*) FROM org_acme.template_metadata"),
        // COLLIERY-T-0269: 7 templates, with "Product Vision". KAIROS-T-0798:
        // and `timebox_end` on the spike template.
        8,
        "one document_type association per document template ('status' retired), \
         and timebox_end on the spike template"
    );

    // ---- provisioning an existing slug: typed error, no partial state -----
    let err = provision_tenant(&mut conn, "acme", "Acme Again")
        .expect_err("re-provisioning acme must fail");
    assert!(
        matches!(&err, TenantError::AlreadyExists(slug) if slug == "acme"),
        "expected TenantError::AlreadyExists(\"acme\"), got {err:?}"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM public.organizations WHERE slug = 'acme'"
        ),
        1,
        "no duplicate organization row after failed re-provision"
    );

    // Invalid slug is also a typed error, before touching the database.
    let err = provision_tenant(&mut conn, "ACME", "Shouty").expect_err("invalid slug must fail");
    assert!(matches!(&err, TenantError::InvalidSlug(slug) if slug == "ACME"));

    // ---- fleet migration across 3 tenants ---------------------------------
    provision_tenant(&mut conn, "widgets", "Widgets LLC").expect("provisioning widgets");
    provision_tenant(&mut conn, "globex", "Globex Corp").expect("provisioning globex");

    // Marker row in acme: fleet migration must not disturb tenant data.
    sql_query(
        "INSERT INTO org_acme.teams (name, slug, team_type) \
         VALUES ('Platform', 'platform', 'platform')",
    )
    .execute(&mut conn)
    .expect("inserting marker team into acme");

    let outcomes = migrate_all_tenants(&mut conn).expect("fleet migration");
    let summary: Vec<(String, usize)> = outcomes
        .iter()
        .map(|o| (o.slug.clone(), o.applied.len()))
        .collect();
    assert_eq!(
        summary,
        [
            ("acme".to_string(), 0),
            ("globex".to_string(), 0),
            ("widgets".to_string(), 0),
        ],
        "all three tenants report up-to-date (no pending tenant migrations)"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM org_acme.teams WHERE slug = 'platform'"
        ),
        1,
        "marker row survives fleet migration"
    );

    // ---- fleet migration applies a NEW migration to an EXISTING tenant ----
    //
    // KAIROS-T-0025 pattern check: `migrate_all_tenants` is how already
    // provisioned schemas pick up later tenant migrations. Simulate a tenant
    // that predates the newest one, fleet-migrate, and require it to catch up.
    //
    // KAIROS-T-0093: the target migration is DERIVED, not named. This block was
    // hand-re-pinned on five schema waves (T-0156, T-0159, T-0186, T-0187,
    // T-0192/T-0182), and each re-pin had the same two costs: someone had to
    // remember, and if they did not, the test silently exercised a stale
    // migration instead of the newest — which is the one that most needs
    // covering. There is nothing left here to re-pin.
    //
    // `revert_last_migration` runs the newest migration's OWN `down.sql` and
    // removes its bookkeeping row, so this also became the only thing that
    // exercises a down script. That is worth having: down scripts are written,
    // reviewed, committed and never run.
    let reverted = conn
        .transaction::<String, diesel::result::Error, _>(|conn| {
            // SET LOCAL, so the pin reverts with the transaction — the same way
            // provision_tenant does it.
            sql_query("SET LOCAL search_path TO \"org_widgets\"").execute(conn)?;
            let name = MigrationHarness::revert_last_migration(conn, TENANT_MIGRATIONS)
                .expect("reverting widgets' newest tenant migration");
            Ok(name.to_string())
        })
        .expect("reverting the newest migration in widgets");
    println!("simulated an old tenant by reverting {reverted} in org_widgets");

    let outcomes = migrate_all_tenants(&mut conn).expect("fleet migration (upgrade path)");
    let summary: Vec<(String, usize)> = outcomes
        .iter()
        .map(|o| (o.slug.clone(), o.applied.len()))
        .collect();
    assert_eq!(
        summary,
        [
            ("acme".to_string(), 0),
            ("globex".to_string(), 0),
            ("widgets".to_string(), 1),
        ],
        "only the out-of-date tenant applies the pending migration"
    );
    assert_eq!(
        count(&mut conn, "SELECT count(*) FROM org_widgets.scim_tokens"),
        0,
        "scim_tokens exists (and is empty) in widgets after the fleet upgrade"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM information_schema.columns \
             WHERE table_schema = 'org_widgets' \
               AND table_name IN ('entity_directory', 'searchable_items') \
               AND column_name = 'deleted_at'"
        ),
        2,
        "both directory views report deleted_at in widgets after the fleet upgrade \
         (KAIROS-T-0156)"
    );
    // KAIROS-T-0157: the upgraded tenant's full-text indexes are whole, not
    // partial — an existing tenant gets the same include-archived search
    // performance a freshly provisioned one does, rather than quietly
    // seq-scanning for the rest of its life.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM pg_indexes \
             WHERE schemaname = 'org_widgets' AND indexname LIKE '%\\_tsv' \
               AND indexdef NOT LIKE '%WHERE%'"
        ),
        1,
        "the idx_item_search_tsv index is non-partial in widgets after the fleet upgrade"
    );
    // KAIROS-T-0093: the assertion that replaces every per-migration one this
    // block used to carry — an UPGRADED tenant's schema must equal a
    // never-touched one's.
    //
    // `globex` is the reference: provisioned in the same run, fully migrated,
    // and the summary above already asserts it applied nothing. So any
    // difference here is the upgrade path producing a schema that fresh
    // provisioning does not, which is the real risk and is what no amount of
    // per-migration table-name checking covers.
    //
    // It is also migration-agnostic, which is the point: a new migration gets
    // upgrade-path coverage the moment it lands, with no edit here, whether it
    // adds a table, an index, a column, or a predicate on an existing index.
    // Reported as a symmetric difference, not as two whole schemas. A full
    // dump is over four hundred lines per side, and a reader who has to find
    // the one differing row themselves will not thank anyone.
    let upgraded: BTreeSet<String> = schema_shape(&mut conn, "org_widgets").into_iter().collect();
    let fresh: BTreeSet<String> = schema_shape(&mut conn, "org_globex").into_iter().collect();
    let only_upgraded: Vec<&String> = upgraded.difference(&fresh).collect();
    let only_fresh: Vec<&String> = fresh.difference(&upgraded).collect();
    assert!(
        only_upgraded.is_empty() && only_fresh.is_empty(),
        "an upgraded tenant's schema must be indistinguishable from a freshly \
         provisioned one, and these differ.\n\
         \n\
         Only in the UPGRADED tenant (org_widgets): {only_upgraded:#?}\n\
         Only in the FRESH tenant (org_globex):    {only_fresh:#?}\n\
         \n\
         `migrate_all_tenants` and `provision_tenant` disagree. Usual causes: a \
         migration whose up.sql does not reproduce what the initial tree \
         creates; an index created without the predicate its fresh counterpart \
         has; or a down.sql that leaves residue behind, since this test reverts \
         the newest migration and re-applies it."
    );
    // KAIROS-T-0187's evidence, carried up rather than deleted when a re-pin
    // retired its block. The schema comparison above now covers this class of
    // check generically; these stay because a named assertion says WHY a table
    // matters, which a set difference cannot.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM information_schema.tables \
             WHERE table_schema = 'org_widgets' \
               AND table_name IN ('item_embeddings', 'item_chunks')"
        ),
        2,
        "both embedding tables are still there after the fleet upgrade"
    );
    // And their vector columns really are `vector`, not text that looks like it.
    // The type resolves from `public` while tenant migrations pin `search_path`
    // to the tenant schema alone, so an unqualified `VECTOR` in the DDL fails —
    // it did, on the first run. A migration that "ran" is not the same claim as
    // a column of the right type.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM information_schema.columns \
             WHERE table_schema = 'org_widgets' \
               AND table_name IN ('item_embeddings', 'item_chunks') \
               AND column_name = 'embedding' AND udt_name = 'vector'"
        ),
        2,
        "both embedding columns are the pgvector type in widgets after the fleet upgrade"
    );

    // ---- drop-tenant -------------------------------------------------------
    // Without --confirm: refused, nothing removed.
    let err = drop_tenant(&mut conn, "widgets", false).expect_err("drop without confirm must fail");
    assert!(matches!(&err, TenantError::ConfirmationRequired(slug) if slug == "widgets"));
    assert!(schema_exists(&mut conn, "org_widgets"));
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM public.organizations WHERE slug = 'widgets'"
        ),
        1
    );

    // With confirm: schema gone, org row gone, acme untouched.
    drop_tenant(&mut conn, "widgets", true).expect("dropping widgets with confirm");
    assert!(!schema_exists(&mut conn, "org_widgets"));
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM public.organizations WHERE slug = 'widgets'"
        ),
        0
    );
    assert!(
        schema_exists(&mut conn, "org_acme"),
        "acme schema untouched by dropping widgets"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) FROM org_acme.teams WHERE slug = 'platform'"
        ),
        1,
        "acme data untouched by dropping widgets"
    );

    // Dropping a non-existent tenant is a typed NotFound.
    let err = drop_tenant(&mut conn, "widgets", true).expect_err("double drop must fail");
    assert!(matches!(&err, TenantError::NotFound(slug) if slug == "widgets"));

    // Clean up the scratch database.
    drop(conn);
    sql_query(format!("DROP DATABASE IF EXISTS {SCRATCH_DB} WITH (FORCE)"))
        .execute(&mut admin_conn)
        .expect("dropping scratch database after test");
}
