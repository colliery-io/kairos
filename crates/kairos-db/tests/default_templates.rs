//! KAIROS-T-0790 (COLLIERY-I-0683, KAIROS-A-0087): the default templates.
//!
//! - A new organization gets each default template, with the text of the
//!   files of `kairos_db::default_templates`, its type and its use_when.
//! - The tenant migration `templates_with_guidance` is an in-place upgrade:
//!   a system template with the old seed content gets the new content; a
//!   changed one keeps its content (and gets a use_when); a missing default
//!   type is added. The migration can run 2 times.
//! - The public migration `system_templates_with_guidance` does the same to
//!   `public.system_templates`.
//!
//! Against real Postgres from the compose stack (A-0012 tier 2). Each test
//! owns a scratch database.

#[path = "common/scratch.rs"]
mod scratch;

use diesel::connection::SimpleConnection;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{Nullable, Text};

use kairos_db::default_templates::{
    DEFAULT_TEMPLATES, DefaultTemplate, REPLACED_0_25, REPLACED_0_26, STRATEGY_DOCUMENT_SLUGS,
};
use kairos_db::{provision_tenant, run_public_migrations};

const DEFAULT_DATABASE_URL: &str = "postgres://kairos:kairos@localhost:41432/kairos";

/// The migrations under test, verbatim.
const TENANT_UP: &str =
    include_str!("../migrations/tenant/2026-11-25-000200_templates_with_guidance/up.sql");
const PUBLIC_UP: &str =
    include_str!("../migrations/public/2026-11-25-000200_system_templates_with_guidance/up.sql");

/// KAIROS-T-0810: the migrations that replace the text of 0.25.0.
const TENANT_DESIGN_PACK_UP: &str =
    include_str!("../migrations/tenant/2026-12-21-000100_templates_design_pack/up.sql");
const PUBLIC_DESIGN_PACK_UP: &str =
    include_str!("../migrations/public/2026-12-21-000100_system_templates_design_pack/up.sql");

/// KAIROS-T-0854: the migrations that replace the text of 0.26.0.
const TENANT_SUPPORT_PLAIN_UP: &str =
    include_str!("../migrations/tenant/2026-12-26-000100_support_template_plain/up.sql");
const PUBLIC_SUPPORT_PLAIN_UP: &str =
    include_str!("../migrations/public/2026-12-26-000100_system_support_template_plain/up.sql");

fn admin_database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string())
}

fn with_database(url: &str, db_name: &str) -> String {
    let (base, _) = url
        .rsplit_once('/')
        .expect("DATABASE_URL must contain a database path segment");
    format!("{base}/{db_name}")
}

/// A scratch database with the tenant `colliery`, pinned to its schema.
fn tenant(scratch_db: &str) -> (PgConnection, PgConnection, String) {
    let scratch_db = scratch::scratch_db_name(scratch_db);
    let admin_url = admin_database_url();
    let mut admin_conn = PgConnection::establish(&admin_url).unwrap_or_else(|e| {
        panic!(
            "cannot connect to compose postgres at {admin_url}: {e} \
             (is the stack up? `angreal services up`)"
        )
    });
    sql_query(format!("DROP DATABASE IF EXISTS {scratch_db} WITH (FORCE)"))
        .execute(&mut admin_conn)
        .expect("dropping scratch database");
    sql_query(format!("CREATE DATABASE {scratch_db}"))
        .execute(&mut admin_conn)
        .expect("creating scratch database");
    let mut conn = PgConnection::establish(&with_database(&admin_url, &scratch_db))
        .expect("connecting to scratch database");
    run_public_migrations(&mut conn).expect("running public migrations");
    provision_tenant(&mut conn, "colliery", "Colliery").expect("provisioning colliery");
    sql_query("SET search_path TO org_colliery, public")
        .execute(&mut conn)
        .expect("pinning search_path");
    (admin_conn, conn, scratch_db)
}

fn drop_database(mut admin_conn: PgConnection, conn: PgConnection, scratch_db: &str) {
    drop(conn);
    sql_query(format!("DROP DATABASE IF EXISTS {scratch_db} WITH (FORCE)"))
        .execute(&mut admin_conn)
        .expect("dropping scratch database");
}

#[derive(QueryableByName, Debug, PartialEq)]
struct Row {
    #[diesel(sql_type = Text)]
    content: String,
    #[diesel(sql_type = Text)]
    item_type: String,
    #[diesel(sql_type = Nullable<Text>)]
    task_type: Option<String>,
    #[diesel(sql_type = Text)]
    use_when: String,
}

fn row(conn: &mut PgConnection, table: &str, slug: &str) -> Option<Row> {
    sql_query(format!(
        "SELECT content, item_type, task_type, use_when FROM {table} WHERE slug = $1"
    ))
    .bind::<Text, _>(slug)
    .get_result(conn)
    .optional()
    .expect("reading a template")
}

fn expected(template: &DefaultTemplate) -> Row {
    Row {
        content: template.content.to_string(),
        item_type: template.item_type.to_string(),
        task_type: template.task_type.map(str::to_string),
        use_when: template.use_when.to_string(),
    }
}

fn by_slug(slug: &str) -> &'static DefaultTemplate {
    DEFAULT_TEMPLATES
        .iter()
        .find(|t| t.slug == slug)
        .unwrap_or_else(|| panic!("no default template {slug}"))
}

/// A new organization has each default template, as the files say.
#[test]
fn a_new_organization_gets_each_default_template() {
    let (admin_conn, mut conn, db) = tenant("default_templates_new");
    for template in DEFAULT_TEMPLATES {
        for table in ["templates", "public.system_templates"] {
            assert_eq!(
                row(&mut conn, table, template.slug),
                Some(expected(&template)),
                "{table}: {}",
                template.slug
            );
        }
    }
    drop_database(admin_conn, conn, &db);
}

/// The tenant upgrade: the old seed content is replaced, a changed template
/// stays, a missing type is added, and a second run changes nothing.
#[test]
fn the_tenant_upgrade_replaces_only_unchanged_templates() {
    let (admin_conn, mut conn, db) = tenant("default_templates_upgrade");
    // The state of a tenant before the migration: the old seed content, no
    // use_when, a template that an admin changed, and no task templates.
    let prd = by_slug("prd");
    let charter = by_slug("team_charter");
    sql_query("UPDATE templates SET content = $1, use_when = '' WHERE slug = 'prd'")
        .bind::<Text, _>(prd.replaces.expect("prd replaces the old seed"))
        .execute(&mut conn)
        .expect("old prd");
    sql_query(
        "UPDATE templates SET content = '## Our charter\n', use_when = '' \
         WHERE slug = 'team_charter'",
    )
    .execute(&mut conn)
    .expect("changed charter");
    sql_query("DELETE FROM templates WHERE item_type = 'task'")
        .execute(&mut conn)
        .expect("no task templates");

    for _ in 0..2 {
        conn.batch_execute(TENANT_UP).expect("the tenant migration");
        // KAIROS-T-0810: the text of the prd changed after 0.25.0, and the
        // next migration takes the old seed all the way to the file.
        conn.batch_execute(TENANT_DESIGN_PACK_UP)
            .expect("the design pack migration");
        // KAIROS-T-0854: the text of support changed after 0.26.0, and its
        // migration takes the added template to the file.
        conn.batch_execute(TENANT_SUPPORT_PLAIN_UP)
            .expect("the support migration");
        assert_eq!(row(&mut conn, "templates", "prd"), Some(expected(prd)));
        let changed = row(&mut conn, "templates", "team_charter").expect("charter");
        assert_eq!(changed.content, "## Our charter\n", "a changed one stays");
        assert_eq!(changed.use_when, charter.use_when, "it gets a use_when");
        for slug in ["task", "bug", "tech_debt", "support"] {
            assert_eq!(
                row(&mut conn, "templates", slug),
                Some(expected(by_slug(slug))),
                "{slug} added"
            );
        }
    }
    drop_database(admin_conn, conn, &db);
}

/// The public upgrade does the same to `public.system_templates`.
#[test]
fn the_public_upgrade_replaces_only_unchanged_templates() {
    let (admin_conn, mut conn, db) = tenant("default_templates_public");
    let vision = by_slug("company_vision");
    sql_query(
        "UPDATE public.system_templates SET content = $1, use_when = '' \
         WHERE slug = 'company_vision'",
    )
    .bind::<Text, _>(vision.replaces.expect("the old seed"))
    .execute(&mut conn)
    .expect("old vision");
    sql_query(
        "UPDATE public.system_templates SET content = '## Ours\n' WHERE slug = 'social_contract'",
    )
    .execute(&mut conn)
    .expect("changed contract");
    sql_query("DELETE FROM public.system_templates WHERE slug = 'runbook'")
        .execute(&mut conn)
        .expect("no runbook");

    conn.batch_execute(PUBLIC_UP).expect("the public migration");
    assert_eq!(
        row(&mut conn, "public.system_templates", "company_vision"),
        Some(expected(vision))
    );
    assert_eq!(
        row(&mut conn, "public.system_templates", "social_contract")
            .expect("contract")
            .content,
        "## Ours\n"
    );
    assert_eq!(
        row(&mut conn, "public.system_templates", "runbook"),
        Some(expected(by_slug("runbook")))
    );
    drop_database(admin_conn, conn, &db);
}

// ---------------------------------------------------------------------------
// KAIROS-T-0810 (COLLIERY-I-0726): the templates of the design doc set take
// the content of the design doc pack. An organization of 0.25.0 gets the new
// text for each template that nobody changed.
// ---------------------------------------------------------------------------

/// Puts each template of [`REPLACED_0_25`] back to its state in 0.25.0, in
/// `table`, but for `changed`: that one gets the text of an admin.
fn as_in_0_25(conn: &mut PgConnection, table: &str, changed: &str) {
    for replaced in REPLACED_0_25 {
        let content = if replaced.slug == changed {
            "## Ours\n"
        } else {
            replaced.content
        };
        let use_when = replaced.use_when.unwrap_or(by_slug(replaced.slug).use_when);
        let rows = sql_query(format!(
            "UPDATE {table} SET content = $1, use_when = $2 WHERE slug = $3"
        ))
        .bind::<Text, _>(content)
        .bind::<Text, _>(use_when)
        .bind::<Text, _>(replaced.slug)
        .execute(conn)
        .expect("the state of 0.25.0");
        assert_eq!(rows, 1, "{table}: {}", replaced.slug);
    }
}

/// After the migration: each unchanged template has the text of its file
/// and the new use_when; the changed one keeps its content, and gets the
/// new use_when (its line was the old one).
fn assert_design_pack(conn: &mut PgConnection, table: &str, changed: &str) {
    for replaced in REPLACED_0_25 {
        let template = by_slug(replaced.slug);
        let found = row(conn, table, replaced.slug).expect("the template");
        if replaced.slug == changed {
            assert_eq!(found.content, "## Ours\n", "{table}: a changed one stays");
        } else {
            assert_eq!(
                found.content, template.content,
                "{table}: {}",
                replaced.slug
            );
        }
        assert_eq!(
            found.use_when, template.use_when,
            "{table}: {}",
            replaced.slug
        );
    }
}

/// The tenant upgrade of KAIROS-T-0810, run 2 times.
#[test]
fn the_tenant_design_pack_upgrade_replaces_the_text_of_0_25() {
    let (admin_conn, mut conn, db) = tenant("default_templates_design_pack");
    as_in_0_25(&mut conn, "templates", "adr");
    // A use_when that an admin changed stays.
    sql_query("UPDATE templates SET use_when = 'Use when we say so.' WHERE slug = 'design_doc'")
        .execute(&mut conn)
        .expect("a changed use_when");
    for _ in 0..2 {
        conn.batch_execute(TENANT_DESIGN_PACK_UP)
            .expect("the tenant migration");
        let design_doc = row(&mut conn, "templates", "design_doc").expect("design_doc");
        assert_eq!(design_doc.content, by_slug("design_doc").content);
        assert_eq!(design_doc.use_when, "Use when we say so.");
        for slug in ["prd", "architecture_framing", "strategy"] {
            assert_eq!(
                row(&mut conn, "templates", slug),
                Some(expected(by_slug(slug))),
                "{slug}"
            );
        }
        let adr = row(&mut conn, "templates", "adr").expect("adr");
        assert_eq!(adr.content, "## Ours\n", "a changed one stays");
        assert_eq!(adr.use_when, by_slug("adr").use_when);
    }
    drop_database(admin_conn, conn, &db);
}

/// The public upgrade of KAIROS-T-0810 does the same to
/// `public.system_templates`.
#[test]
fn the_public_design_pack_upgrade_replaces_the_text_of_0_25() {
    let (admin_conn, mut conn, db) = tenant("default_templates_design_pack_public");
    as_in_0_25(&mut conn, "public.system_templates", "prd");
    for _ in 0..2 {
        conn.batch_execute(PUBLIC_DESIGN_PACK_UP)
            .expect("the public migration");
        assert_design_pack(&mut conn, "public.system_templates", "prd");
    }
    drop_database(admin_conn, conn, &db);
}

/// KAIROS-T-0811: the migrations add the documents of a strategy where
/// they are missing, one time, and leave a template of the organization
/// that has the slug.
#[test]
fn the_design_pack_migrations_add_the_documents_of_a_strategy() {
    let (admin_conn, mut conn, db) = tenant("default_templates_strategy_documents");
    for (table, migration) in [
        ("templates", TENANT_DESIGN_PACK_UP),
        ("public.system_templates", PUBLIC_DESIGN_PACK_UP),
    ] {
        sql_query(format!(
            "DELETE FROM {table} WHERE slug IN ('platform_design', 'principles', 'open_questions')"
        ))
        .execute(&mut conn)
        .expect("an organization of 0.25.0 has none of them");
        sql_query(format!(
            "UPDATE {table} SET content = '## Our words\n' WHERE slug = 'glossary'"
        ))
        .execute(&mut conn)
        .expect("a glossary of the organization");
        for _ in 0..2 {
            conn.batch_execute(migration).expect("the migration");
            for slug in STRATEGY_DOCUMENT_SLUGS {
                let found = row(&mut conn, table, slug).expect("the template");
                if slug == "glossary" {
                    assert_eq!(found.content, "## Our words\n", "{table}: it stays");
                } else {
                    assert_eq!(found, expected(by_slug(slug)), "{table}: {slug}");
                }
                let count: Count = sql_query(format!(
                    "SELECT count(*) AS count FROM {table} WHERE slug = $1"
                ))
                .bind::<Text, _>(slug)
                .get_result(&mut conn)
                .expect("the count");
                assert_eq!(count.count, 1, "{table}: one {slug}");
            }
        }
    }
    drop_database(admin_conn, conn, &db);
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

// ---------------------------------------------------------------------------
// KAIROS-T-0797, KAIROS-T-0798 (COLLIERY-I-0702, KAIROS-A-0089): the metadata
// and the templates of research work reach an organization that exists.
// ---------------------------------------------------------------------------

const TENANT_METADATA_UP: &str =
    include_str!("../migrations/tenant/2026-12-01-000200_research_metadata/up.sql");
const TENANT_RESEARCH_UP: &str =
    include_str!("../migrations/tenant/2026-12-01-000300_research_templates/up.sql");
const PUBLIC_RESEARCH_UP: &str =
    include_str!("../migrations/public/2026-12-01-000200_system_research_templates/up.sql");

const RESEARCH_SLUGS: [&str; 3] = ["spike", "research_brief", "research_findings"];

#[derive(QueryableByName)]
struct Name {
    #[diesel(sql_type = Text)]
    name: String,
}

/// The `name` column of each row of a query, in its order.
fn names(conn: &mut PgConnection, sql: &str) -> Vec<String> {
    sql_query(sql)
        .load::<Name>(conn)
        .expect("reading names")
        .into_iter()
        .map(|row| row.name)
        .collect()
}

/// `slug:default:required` of each metadata field of the spike template.
const SPIKE_FIELDS: &str = "SELECT md.slug || ':' || COALESCE(tm.default_value, 'none') || ':' \
     || tm.required::text AS name \
     FROM template_metadata tm \
     JOIN templates t ON t.id = tm.template_id \
     JOIN metadata_definitions md ON md.id = tm.metadata_definition_id \
     WHERE t.slug = 'spike' ORDER BY name";

/// `slug:type:scope` of each scope of the two definitions.
const RESEARCH_SCOPES: &str = "SELECT md.slug || ':' || md.field_type || ':' || s.entity_type AS name \
     FROM metadata_definitions md \
     JOIN metadata_definition_scopes s ON s.metadata_definition_id = md.id \
     WHERE md.slug IN ('timebox_end', 'initiative_kind') ORDER BY name";

const RESEARCH_OPTIONS: &str = "SELECT md.slug || ':' || o.value AS name \
     FROM metadata_definitions md \
     JOIN metadata_enum_options o ON o.metadata_definition_id = md.id \
     WHERE md.slug = 'initiative_kind' ORDER BY name";

fn assert_research_metadata(conn: &mut PgConnection) {
    assert_eq!(names(conn, SPIKE_FIELDS), ["timebox_end:none:true"]);
    assert_eq!(
        names(conn, RESEARCH_SCOPES),
        [
            "initiative_kind:enum:initiative",
            "timebox_end:date:initiative",
            "timebox_end:date:task",
        ]
    );
    assert_eq!(names(conn, RESEARCH_OPTIONS), ["initiative_kind:research"]);
}

/// A new organization has the metadata of research work, and the spike
/// template names the end of the timebox as required, with no default.
#[test]
fn a_new_organization_gets_the_metadata_of_research_work() {
    let (admin_conn, mut conn, db) = tenant("research_metadata_new");
    assert_research_metadata(&mut conn);
    drop_database(admin_conn, conn, &db);
}

/// The tenant migrations add what an organization from before does not
/// have, keep a template of the organization, and can run 2 times.
#[test]
fn the_research_migrations_add_what_an_organization_does_not_have() {
    let (admin_conn, mut conn, db) = tenant("research_templates_tenant");
    sql_query(
        "DELETE FROM templates WHERE slug IN ('spike', 'research_brief', 'research_findings')",
    )
    .execute(&mut conn)
    .expect("no research templates");
    sql_query("DELETE FROM metadata_definitions WHERE slug IN ('timebox_end', 'initiative_kind')")
        .execute(&mut conn)
        .expect("no research metadata");
    sql_query(
        "INSERT INTO templates (name, slug, content, is_system_default, item_type, use_when) \
         VALUES ('Ours', 'research_findings', '## Ours\n', false, 'document', '')",
    )
    .execute(&mut conn)
    .expect("a template of the organization");

    for _ in 0..2 {
        conn.batch_execute(TENANT_METADATA_UP)
            .expect("the metadata migration");
        conn.batch_execute(TENANT_RESEARCH_UP)
            .expect("the templates migration");
        for slug in ["spike", "research_brief"] {
            assert_eq!(
                row(&mut conn, "templates", slug),
                Some(expected(by_slug(slug))),
                "{slug} added"
            );
        }
        let ours = row(&mut conn, "templates", "research_findings").expect("findings");
        assert_eq!(
            ours.content, "## Ours\n",
            "a template of the organization stays"
        );
        assert_research_metadata(&mut conn);
    }
    drop_database(admin_conn, conn, &db);
}

/// A definition that the organization made with the slug of a research
/// definition stays as it is: no scope, no option, and no field on the
/// spike template.
#[test]
fn a_definition_of_the_organization_keeps_its_slug() {
    let (admin_conn, mut conn, db) = tenant("research_metadata_own");
    sql_query("DELETE FROM metadata_definitions WHERE slug IN ('timebox_end', 'initiative_kind')")
        .execute(&mut conn)
        .expect("no research metadata");
    sql_query(
        "INSERT INTO metadata_definitions (name, slug, field_type, is_system_default) VALUES \
         ('Our timebox', 'timebox_end', 'string', false), \
         ('Our kind', 'initiative_kind', 'string', false)",
    )
    .execute(&mut conn)
    .expect("definitions of the organization");

    conn.batch_execute(TENANT_METADATA_UP)
        .expect("the metadata migration");
    conn.batch_execute(TENANT_RESEARCH_UP)
        .expect("the templates migration");
    assert_eq!(
        names(
            &mut conn,
            "SELECT slug || ':' || name || ':' || field_type AS name FROM metadata_definitions \
             WHERE slug IN ('timebox_end', 'initiative_kind') ORDER BY name"
        ),
        [
            "initiative_kind:Our kind:string",
            "timebox_end:Our timebox:string"
        ]
    );
    assert!(names(&mut conn, RESEARCH_SCOPES).is_empty());
    assert!(names(&mut conn, RESEARCH_OPTIONS).is_empty());
    assert!(names(&mut conn, SPIKE_FIELDS).is_empty());
    drop_database(admin_conn, conn, &db);
}

/// The public migration adds each research template that
/// `public.system_templates` does not have, and can run 2 times.
#[test]
fn the_public_research_migration_adds_the_missing_templates() {
    let (admin_conn, mut conn, db) = tenant("research_templates_public");
    sql_query("DELETE FROM public.system_templates WHERE slug IN ('spike', 'research_brief')")
        .execute(&mut conn)
        .expect("no spike and no brief");
    for _ in 0..2 {
        conn.batch_execute(PUBLIC_RESEARCH_UP)
            .expect("the public migration");
        for slug in RESEARCH_SLUGS {
            assert_eq!(
                row(&mut conn, "public.system_templates", slug),
                Some(expected(by_slug(slug))),
                "{slug}"
            );
        }
    }
    drop_database(admin_conn, conn, &db);
}

// ---------------------------------------------------------------------------
// KAIROS-T-0854 (COLLIERY-I-0734): one sentence of the guidance of the
// `support` template had a semicolon. An organization of 0.26.0 gets the new
// text when nobody changed the template.
// ---------------------------------------------------------------------------

/// The tenant upgrade and the public upgrade of KAIROS-T-0854, each run 2
/// times: a template with the text of 0.26.0 gets the text of the file, a
/// changed one stays, and no other template changes.
#[test]
fn the_support_upgrade_replaces_the_text_of_0_26_and_leaves_a_changed_one() {
    let (admin_conn, mut conn, db) = tenant("default_templates_support_plain");
    let [replaced] = REPLACED_0_26;
    assert_eq!(replaced.slug, "support");
    let new = by_slug("support");
    for (table, migration) in [
        ("templates", TENANT_SUPPORT_PLAIN_UP),
        ("public.system_templates", PUBLIC_SUPPORT_PLAIN_UP),
    ] {
        let set = |conn: &mut PgConnection, content: &str| {
            let rows = sql_query(format!(
                "UPDATE {table} SET content = $1 WHERE slug = 'support'"
            ))
            .bind::<Text, _>(content)
            .execute(conn)
            .expect("the state before the upgrade");
            assert_eq!(rows, 1, "{table}");
        };
        let task_before = row(&mut conn, table, "task").expect("the task template");

        // The text of 0.26.0: the upgrade gives the text of the file.
        set(&mut conn, replaced.content);
        for _ in 0..2 {
            conn.batch_execute(migration).expect("the migration");
            let found = row(&mut conn, table, "support").expect("the template");
            assert_eq!(found.content, new.content, "{table}");
            assert!(!found.content.contains(';'), "{table}: a semicolon");
            assert_eq!(found.use_when, new.use_when, "{table}");
        }

        // The text of an admin: the upgrade leaves it.
        set(&mut conn, "## Ours; and it stays\n");
        for _ in 0..2 {
            conn.batch_execute(migration).expect("the migration");
            let found = row(&mut conn, table, "support").expect("the template");
            assert_eq!(found.content, "## Ours; and it stays\n", "{table}");
        }

        assert_eq!(
            row(&mut conn, table, "task"),
            Some(task_before),
            "{table}: no other template changes"
        );
    }
    drop_database(admin_conn, conn, &db);
}

/// KAIROS-T-0854: a new organization gets the new text of `support`.
#[test]
fn a_new_organization_gets_the_support_template_with_no_semicolon() {
    let (admin_conn, mut conn, db) = tenant("default_templates_support_new");
    for table in ["templates", "public.system_templates"] {
        let found = row(&mut conn, table, "support").expect("the template");
        assert_eq!(found.content, by_slug("support").content, "{table}");
        assert!(
            found
                .content
                .contains("A person on the board decides. An agent writes a proposal."),
            "{table}"
        );
    }
    drop_database(admin_conn, conn, &db);
}
