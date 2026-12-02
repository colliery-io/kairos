//! Tenant provisioning and fleet migration (KAIROS-T-0008).
//!
//! Per KAIROS-A-0001 provisioning is an application-level operation: create
//! the `public.organizations` row, create the `org_{slug}` schema, run the
//! embedded tenant migration tree (KAIROS-S-0004) with `search_path` pinned
//! to that schema, and seed defaults (KAIROS-A-0002 board configs,
//! KAIROS-A-0003 system templates/metadata).
//!
//! # Transactionality
//!
//! [`provision_tenant`] runs in ONE outer transaction: the org insert,
//! `CREATE SCHEMA`, every tenant migration (diesel nests each migration's
//! transaction as a savepoint), and all default seeding either commit
//! together or roll back together — a failed provision leaves no partial
//! state. `search_path` is pinned with `SET LOCAL`, so it reverts
//! automatically when the transaction ends.
//!
//! # Which boards exist after provisioning?
//!
//! Delivery boards are per-team (`boards.team_id` is "set for delivery
//! boards" per KAIROS-A-0002/S-0004), and a fresh tenant has no teams yet.
//! Provisioning therefore creates the strategy board, one initiative board,
//! and the ADR board; delivery boards are created later, alongside teams,
//! from the same seeded `system_board_defaults` row. All FOUR default
//! configs (including `delivery`) are seeded into
//! `public.system_board_defaults` so that later step needs no extra data.
//! (Interpretation recorded in KAIROS-T-0008.)

use std::collections::BTreeSet;

use diesel::connection::SimpleConnection;
use diesel::migration::{Migration, MigrationSource};
use diesel::pg::{Pg, PgConnection};
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel::sql_query;
use diesel::sql_types::{Array, BigInt, Bool, Text};
use diesel_migrations::MigrationHarness;

use crate::boards::{BoardError, CodePrefix, create_board};
use crate::migrations::{TENANT_MIGRATIONS, TENANT_NO_TRANSACTION_SQL, without_concurrently};
use crate::models::enums::BoardLevel;

/// Errors from tenant provisioning, fleet migration, or teardown.
#[derive(Debug, thiserror::Error)]
pub enum TenantError {
    /// The slug does not match the KAIROS-S-0004 organization slug pattern.
    #[error(
        "The tenant slug {0:?} is not correct. A tenant slug must match ^[a-z][a-z0-9_-]{{1,62}}$."
    )]
    InvalidSlug(String),
    /// An organization with this slug is already provisioned.
    #[error("The tenant {0:?} exists already.")]
    AlreadyExists(String),
    /// No organization with this slug exists.
    #[error("The tenant {0:?} does not exist.")]
    NotFound(String),
    /// `drop_tenant` was called without `confirm = true`.
    #[error(
        "The delete of the tenant {0:?} removes all its data. To delete the tenant, send \
         confirm = true or use --confirm."
    )]
    ConfirmationRequired(String),
    /// The tenant migration tree failed to apply for one schema.
    #[error("The migrations of the tenant {slug:?} did not complete: {message}.")]
    Migration { slug: String, message: String },
    /// Creating a default board from the seeded `system_board_defaults`
    /// failed (missing/malformed defaults row, or any board-layer error).
    #[error("The server cannot make the default board: {0}.")]
    Board(#[from] BoardError),
    /// Any other database error.
    #[error("The database gave an error: {0}.")]
    Database(#[from] DieselError),
}

/// What [`provision_tenant`] created.
#[derive(Debug)]
pub struct TenantProvisionReport {
    /// The organization slug.
    pub slug: String,
    /// The created schema name (`org_{slug}`).
    pub schema: String,
    /// Tenant migration versions applied inside the new schema.
    pub migrations_applied: Vec<String>,
    /// Slugs of the default boards created (strategy/initiatives/adrs).
    pub boards_created: Vec<String>,
    /// System templates copied into the tenant `templates` table.
    pub templates_copied: usize,
    /// System metadata definitions copied into the tenant
    /// `metadata_definitions` table.
    pub metadata_definitions_copied: usize,
}

/// One tenant's outcome from [`migrate_all_tenants`].
#[derive(Debug)]
pub struct TenantMigrationOutcome {
    /// The organization slug.
    pub slug: String,
    /// The schema the migrations ran in.
    pub schema: String,
    /// Migration versions applied by this run (empty = already up to date).
    pub applied: Vec<String>,
}

/// A row from [`list_tenants`].
#[derive(Debug)]
pub struct TenantInfo {
    /// The organization slug.
    pub slug: String,
    /// The organization display name.
    pub name: String,
    /// Whether the `org_{slug}` schema actually exists.
    pub schema_exists: bool,
}

/// The default boards created at provision time: `(board_level, name, slug)`.
///
/// No `delivery` entry on purpose — delivery boards are per-team and are
/// created when teams are (see module docs).
const PROVISION_BOARDS: [(BoardLevel, &str, &str); 3] = [
    (BoardLevel::Strategy, "Strategy", "strategy"),
    (BoardLevel::Initiative, "Initiatives", "initiatives"),
    (BoardLevel::Adr, "Architecture Decisions", "adrs"),
];

/// Idempotent seed of the `public.system_*` default rows (KAIROS-A-0002
/// board configs, KAIROS-A-0003 templates + metadata definitions).
///
/// T-0007's public migration created these tables empty, so provisioning
/// seeds them on demand; every statement is `ON CONFLICT DO NOTHING` keyed
/// on the natural key (`board_level` / `slug`), so re-running never
/// duplicates and never overwrites operator customizations.
const SEED_SYSTEM_DEFAULTS_SQL: &str = r#"
-- KAIROS-A-0002 default board configurations (all four levels; delivery is
-- consumed later when teams/delivery boards are created).
INSERT INTO public.system_board_defaults (board_level, columns, transitions) VALUES
    ('strategy',
     E'Draft\nReview\nActive\nMonitoring\nCompleted',
     E'Draft -> Review\nReview -> Active\nActive -> Monitoring\nMonitoring -> Completed'),
    ('initiative',
     -- KAIROS-T-0773: Decompose before Ready. The migrations
     -- `initiative_flow_decompose_first` (public) and
     -- `initiative_boards_decompose_first` (tenant) change what exists.
     E'Discovery\nDesign\nDecompose\nReady\nActive\nMonitoring\nCompleted',
     E'Discovery -> Design\nDesign -> Decompose\nDecompose -> Ready\nReady -> Active\nActive -> Monitoring\nMonitoring -> Completed'),
    ('delivery',
     E'Backlog\nTodo\nBlocked\nActive\nCompleted',
     E'Backlog -> Todo\nTodo -> Active\nActive -> Completed\nTodo -> Blocked\nBlocked -> Todo\nActive -> Blocked\nBlocked -> Active'),
    ('adr',
     E'Draft\nDiscussion\nDecided\nSuperseded',
     E'Draft -> Discussion\nDiscussion -> Decided\nDecided -> Superseded')
ON CONFLICT (board_level) DO NOTHING;

-- KAIROS-A-0003 default metadata definitions.
INSERT INTO public.system_metadata_definitions (name, slug, field_type) VALUES
    ('Priority', 'priority', 'enum'),
    ('Complexity', 'complexity', 'enum'),
    ('Document Type', 'document_type', 'enum'),
    -- KAIROS-T-0705, KAIROS-A-0070: when to look at an ADR again, and the
    -- main commit when it was accepted. The tenant migration
    -- `adr_revisit_metadata` adds them to the tenants that exist.
    ('Revisit when', 'revisit_when', 'string'),
    ('Revisit on', 'revisit_on', 'date'),
    ('Accepted commit', 'accepted_commit', 'string'),
    -- KAIROS-T-0797, KAIROS-A-0089: the end of the timebox of research work,
    -- and the mark of a research initiative. The tenant migration
    -- `research_metadata` adds them to the tenants that exist.
    ('Timebox end', 'timebox_end', 'date'),
    ('Initiative kind', 'initiative_kind', 'enum')
ON CONFLICT (slug) DO NOTHING;

-- KAIROS-T-0078 entity-type scopes: no rows = applies to all types.
-- document_type is documents-only; complexity excludes initiatives
-- (their native column is the source of truth there); priority is
-- unscoped. 'Document status' is gone — document lifecycle is a typed
-- documents column, never metadata.
INSERT INTO public.system_metadata_definition_scopes (metadata_definition_id, entity_type)
SELECT d.id, s.entity_type
FROM (VALUES
    ('document_type', 'document'),
    ('complexity', 'strategy'),
    ('complexity', 'task'),
    ('complexity', 'document'),
    ('complexity', 'adr'),
    ('revisit_when', 'adr'),
    ('revisit_on', 'adr'),
    ('accepted_commit', 'adr'),
    ('timebox_end', 'task'),
    ('timebox_end', 'initiative'),
    ('initiative_kind', 'initiative')
) AS s(slug, entity_type)
JOIN public.system_metadata_definitions d ON d.slug = s.slug
ON CONFLICT DO NOTHING;

INSERT INTO public.system_metadata_enum_options (metadata_definition_id, value, position)
SELECT d.id, o.value, o.position
FROM (VALUES
    ('priority', 'low', 0),
    ('priority', 'medium', 1),
    ('priority', 'high', 2),
    ('priority', 'critical', 3),
    ('complexity', 'xs', 0),
    ('complexity', 's', 1),
    ('complexity', 'm', 2),
    ('complexity', 'l', 3),
    ('complexity', 'xl', 4),
    ('document_type', 'prd', 0),
    ('document_type', 'system_context', 1),
    ('document_type', 'architecture', 2),
    ('document_type', 'charter', 3),
    ('document_type', 'social_contract', 4),
    ('document_type', 'vision', 5),
    ('initiative_kind', 'research', 0)
) AS o(slug, value, position)
JOIN public.system_metadata_definitions d ON d.slug = o.slug
ON CONFLICT (metadata_definition_id, value) DO NOTHING;

-- KAIROS-T-0790: the default templates are written by
-- `seed_system_defaults` from `crate::default_templates`, before the
-- associations below (SEED_TEMPLATE_METADATA_SQL).
"#;

/// The metadata of the default document templates (KAIROS-A-0003). It runs
/// after the templates are written ([`seed_system_defaults`]).
const SEED_TEMPLATE_METADATA_SQL: &str = r#"
-- KAIROS-A-0003 template-to-metadata associations.
INSERT INTO public.system_template_metadata (template_id, metadata_definition_id, default_value, required)
SELECT t.id, d.id, a.default_value, false
FROM (VALUES
    ('prd', 'document_type', 'prd'),
    ('system_context', 'document_type', 'system_context'),
    ('architecture_framing', 'document_type', 'architecture'),
    ('team_charter', 'document_type', 'charter'),
    ('social_contract', 'document_type', 'social_contract'),
    ('company_vision', 'document_type', 'vision'),
    ('product_vision', 'document_type', 'vision')
) AS a(template_slug, def_slug, default_value)
JOIN public.system_templates t ON t.slug = a.template_slug
JOIN public.system_metadata_definitions d ON d.slug = a.def_slug
ON CONFLICT (template_id, metadata_definition_id) DO NOTHING;

-- KAIROS-T-0798, KAIROS-A-0089: the spike template names the end of the
-- timebox as required. It has no default, so a create stamps no value.
INSERT INTO public.system_template_metadata (template_id, metadata_definition_id, default_value, required)
SELECT t.id, d.id, NULL, true
FROM public.system_templates t
JOIN public.system_metadata_definitions d ON d.slug = 'timebox_end'
WHERE t.slug = 'spike'
ON CONFLICT (template_id, metadata_definition_id) DO NOTHING;
"#;

#[derive(QueryableByName)]
struct BoolRow {
    #[diesel(sql_type = Bool)]
    present: bool,
}

#[derive(QueryableByName)]
struct TenantRow {
    #[diesel(sql_type = Text)]
    slug: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Bool)]
    schema_exists: bool,
}

/// Whether `slug` matches the KAIROS-S-0004 organization slug pattern
/// (`^[a-z][a-z0-9_-]{1,62}$` — same CHECK as `public.organizations.slug`).
///
/// Validated slugs contain no quoting metacharacters, which is what makes
/// interpolating `org_{slug}` into DDL identifiers safe.
///
/// This rule is for the slug of an organization ONLY (COLLIERY-T-0265).
/// A board, a team and a delivery stream have the rule of
/// `kairos_core::slug::is_valid_slug`, which refuses a slug with the form
/// of a UUID too. A repository has `kairos_core::repositories::is_valid_slug`.
pub fn is_valid_tenant_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    (2..=63).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

fn validated_slug(slug: &str) -> Result<(), TenantError> {
    if is_valid_tenant_slug(slug) {
        Ok(())
    } else {
        Err(TenantError::InvalidSlug(slug.to_string()))
    }
}

/// The schema name for an organization slug: `org_{slug}`.
pub fn tenant_schema_name(slug: &str) -> String {
    format!("org_{slug}")
}

fn schema_exists(conn: &mut PgConnection, schema: &str) -> Result<bool, TenantError> {
    let row: BoolRow =
        sql_query("SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = $1) AS present")
            .bind::<Text, _>(schema)
            .get_result(conn)?;
    Ok(row.present)
}

/// Idempotently seed the `public.system_*` default rows (see
/// [`SEED_SYSTEM_DEFAULTS_SQL`]). Called automatically by
/// [`provision_tenant`]; exposed for tooling that wants the defaults
/// without provisioning a tenant.
pub fn seed_system_defaults(conn: &mut PgConnection) -> Result<(), TenantError> {
    conn.batch_execute(SEED_SYSTEM_DEFAULTS_SQL)?;
    // KAIROS-T-0790: the default templates, from the files of
    // `crate::default_templates`. A template that the table has (the slug,
    // or the fixed type) stays as it is.
    for template in crate::default_templates::DEFAULT_TEMPLATES {
        sql_query(
            "INSERT INTO public.system_templates \
             (name, slug, content, item_type, task_type, use_when) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind::<Text, _>(template.name)
        .bind::<Text, _>(template.slug)
        .bind::<Text, _>(template.content)
        .bind::<Text, _>(template.item_type)
        .bind::<diesel::sql_types::Nullable<Text>, _>(template.task_type)
        .bind::<Text, _>(template.use_when)
        .execute(conn)?;
    }
    conn.batch_execute(SEED_TEMPLATE_METADATA_SQL)?;
    Ok(())
}

/// Provision a new tenant (KAIROS-A-0001 application-level provisioning):
///
/// 1. idempotently seed `public.system_*` defaults,
/// 2. insert the `public.organizations` row,
/// 3. `CREATE SCHEMA org_{slug}`,
/// 4. run the embedded tenant migration tree with `search_path` pinned to
///    the new schema,
/// 5. copy system templates + metadata definitions into the tenant tables
///    (KAIROS-A-0003) and create the default strategy/initiative/ADR boards
///    from `system_board_defaults` (KAIROS-A-0002; delivery boards are
///    per-team and created later — see module docs).
///
/// All of it runs in a single transaction: on any failure (including
/// [`TenantError::AlreadyExists`]) nothing is left behind.
///
/// KAIROS-T-0639: a migration with `run_in_transaction = false` runs its
/// SQL from [`TENANT_NO_TRANSACTION_SQL`] without `CONCURRENTLY`, in the
/// same transaction. The schema is new, so no other session waits for it.
pub fn provision_tenant(
    conn: &mut PgConnection,
    slug: &str,
    name: &str,
) -> Result<TenantProvisionReport, TenantError> {
    provision_tenant_from(
        conn,
        slug,
        name,
        &TENANT_MIGRATIONS,
        TENANT_NO_TRANSACTION_SQL,
    )
}

/// [`provision_tenant`] with a given migration tree and no-transaction SQL
/// list. For tests of the tree runner (KAIROS-T-0639).
#[doc(hidden)]
pub fn provision_tenant_from(
    conn: &mut PgConnection,
    slug: &str,
    name: &str,
    source: &dyn MigrationSource<Pg>,
    no_transaction_sql: &[(&str, &str)],
) -> Result<TenantProvisionReport, TenantError> {
    validated_slug(slug)?;
    let schema = tenant_schema_name(slug);

    conn.transaction::<_, TenantError, _>(|conn| {
        seed_system_defaults(conn)?;

        if schema_exists(conn, &schema)? {
            return Err(TenantError::AlreadyExists(slug.to_string()));
        }
        let org_insert = sql_query("INSERT INTO public.organizations (name, slug) VALUES ($1, $2)")
            .bind::<Text, _>(name)
            .bind::<Text, _>(slug)
            .execute(conn);
        match org_insert {
            Err(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _)) => {
                return Err(TenantError::AlreadyExists(slug.to_string()));
            }
            other => {
                other?;
            }
        }

        sql_query(format!("CREATE SCHEMA \"{schema}\"")).execute(conn)?;
        // SET LOCAL: reverts automatically when this transaction ends, so
        // the connection's default search_path is untouched afterwards.
        sql_query(format!("SET LOCAL search_path TO \"{schema}\"")).execute(conn)?;

        let migrations_applied = run_tree_in_transaction(conn, source, no_transaction_sql)
            .map_err(|message| TenantError::Migration {
                slug: slug.to_string(),
                message,
            })?;

        // KAIROS-A-0003: copy system defaults into the tenant schema
        // (unqualified names resolve to the tenant schema via search_path).
        // COLLIERY-T-0269: a tenant migration can make a template (the
        // migration `document_board_and_impacts` makes "Product Vision"
        // for the tenants that exist), and it runs before this copy. The
        // copy does not make that template again, and the count is the
        // count of the system templates that the tenant has. KAIROS-T-0787:
        // the copy takes the item type, the task type and use_when, and it
        // skips a template of a fixed type that the tenant has (the slug or
        // the type: one template for each type).
        sql_query(
            "INSERT INTO templates (name, slug, content, is_system_default, item_type, task_type, use_when) \
             SELECT name, slug, content, true, item_type, task_type, use_when FROM public.system_templates \
             ON CONFLICT DO NOTHING",
        )
        .execute(conn)?;
        let templates_copied = {
            use crate::schema::templates::dsl;
            let count: i64 = dsl::templates
                .filter(dsl::is_system_default.eq(true))
                .count()
                .get_result(conn)?;
            count as usize
        };
        // KAIROS-T-0705: the tenant migration `adr_revisit_metadata` makes
        // three system definitions, and it runs before this copy. The copy
        // skips them, and the count is the count of the system definitions
        // that the tenant has.
        sql_query(
            "INSERT INTO metadata_definitions (name, slug, field_type, is_system_default) \
             SELECT name, slug, field_type, true FROM public.system_metadata_definitions \
             ON CONFLICT (slug) DO NOTHING",
        )
        .execute(conn)?;
        let metadata_definitions_copied = {
            use crate::schema::metadata_definitions::dsl;
            let count: i64 = dsl::metadata_definitions
                .filter(dsl::is_system_default.eq(true))
                .count()
                .get_result(conn)?;
            count as usize
        };
        sql_query(
            "INSERT INTO metadata_enum_options (metadata_definition_id, value, position) \
             SELECT md.id, seo.value, seo.position \
             FROM public.system_metadata_enum_options seo \
             JOIN public.system_metadata_definitions smd ON smd.id = seo.metadata_definition_id \
             JOIN metadata_definitions md ON md.slug = smd.slug \
             ON CONFLICT (metadata_definition_id, value) DO NOTHING",
        )
        .execute(conn)?;
        // KAIROS-T-0078: entity-type scopes travel with the definitions.
        sql_query(
            "INSERT INTO metadata_definition_scopes (metadata_definition_id, entity_type) \
             SELECT md.id, sds.entity_type \
             FROM public.system_metadata_definition_scopes sds \
             JOIN public.system_metadata_definitions smd ON smd.id = sds.metadata_definition_id \
             JOIN metadata_definitions md ON md.slug = smd.slug \
             ON CONFLICT DO NOTHING",
        )
        .execute(conn)?;
        sql_query(
            "INSERT INTO template_metadata (template_id, metadata_definition_id, default_value, required) \
             SELECT t.id, md.id, stm.default_value, stm.required \
             FROM public.system_template_metadata stm \
             JOIN public.system_templates st ON st.id = stm.template_id \
             JOIN public.system_metadata_definitions smd ON smd.id = stm.metadata_definition_id \
             JOIN templates t ON t.slug = st.slug \
             JOIN metadata_definitions md ON md.slug = smd.slug \
             ON CONFLICT (template_id, metadata_definition_id) DO NOTHING",
        )
        .execute(conn)?;

        // KAIROS-A-0002: default boards (strategy/initiative/adr; delivery
        // boards are created per-team later — see module docs). Seeding is
        // owned by crate::boards::create_board (KAIROS-T-0010); actor is
        // None because no user exists at provision time. Each of them has
        // the prefix of the tenant (COLLIERY-T-3099): each holds a
        // different type, so they can share it.
        let mut boards_created = Vec::new();
        let prefix = kairos_core::short_code::tenant_prefix(slug);
        for (level, board_name, board_slug) in PROVISION_BOARDS {
            create_board(
                conn,
                level,
                board_name,
                board_slug,
                CodePrefix::Given(&prefix),
                None,
                None,
            )?;
            boards_created.push(board_slug.to_string());
        }

        Ok(TenantProvisionReport {
            slug: slug.to_string(),
            schema: schema.clone(),
            migrations_applied,
            boards_created,
            templates_copied,
            metadata_definitions_copied,
        })
    })
}

/// Drop a tenant: remove the `org_{slug}` schema (CASCADE) and delete the
/// `public.organizations` row, in one transaction.
///
/// Destructive and unrecoverable, so it refuses to act unless `confirm` is
/// `true` ([`TenantError::ConfirmationRequired`]).
pub fn drop_tenant(conn: &mut PgConnection, slug: &str, confirm: bool) -> Result<(), TenantError> {
    validated_slug(slug)?;
    if !confirm {
        return Err(TenantError::ConfirmationRequired(slug.to_string()));
    }
    let schema = tenant_schema_name(slug);

    conn.transaction::<_, TenantError, _>(|conn| {
        let deleted = sql_query("DELETE FROM public.organizations WHERE slug = $1")
            .bind::<Text, _>(slug)
            .execute(conn)?;
        if deleted == 0 && !schema_exists(conn, &schema)? {
            return Err(TenantError::NotFound(slug.to_string()));
        }
        sql_query(format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE")).execute(conn)?;
        Ok(())
    })
}

/// List provisioned tenants from `public.organizations`, with a
/// schema-existence check to surface drift (org row without schema).
pub fn list_tenants(conn: &mut PgConnection) -> Result<Vec<TenantInfo>, TenantError> {
    let rows: Vec<TenantRow> = sql_query(
        "SELECT o.slug AS slug, o.name AS name, \
                EXISTS (SELECT 1 FROM pg_namespace n WHERE n.nspname = 'org_' || o.slug) AS schema_exists \
         FROM public.organizations o ORDER BY o.slug",
    )
    .load(conn)?;
    Ok(rows
        .into_iter()
        .map(|r| TenantInfo {
            slug: r.slug,
            name: r.name,
            schema_exists: r.schema_exists,
        })
        .collect())
}

/// Fleet operation: run pending tenant migrations in every provisioned
/// tenant schema (iterates `public.organizations`, pins `search_path` per
/// schema). Returns one [`TenantMigrationOutcome`] per tenant, in slug
/// order; stops at the first failing tenant with a [`TenantError::Migration`]
/// naming it.
pub fn migrate_all_tenants(
    conn: &mut PgConnection,
) -> Result<Vec<TenantMigrationOutcome>, TenantError> {
    let tenants = list_tenants(conn)?;
    let mut outcomes = Vec::with_capacity(tenants.len());

    for tenant in tenants {
        let schema = tenant_schema_name(&tenant.slug);
        if !tenant.schema_exists {
            return Err(TenantError::Migration {
                slug: tenant.slug,
                message: format!(
                    "schema \"{schema}\" does not exist (organization row present without schema)"
                ),
            });
        }
        sql_query(format!("SET search_path TO \"{schema}\"")).execute(conn)?;
        let applied: Result<Vec<String>, TenantError> = conn
            .run_pending_migrations(TENANT_MIGRATIONS)
            .map(|versions| versions.iter().map(|v| v.to_string()).collect())
            .map_err(|e| TenantError::Migration {
                slug: tenant.slug.clone(),
                message: e.to_string(),
            });
        // Always restore the connection's default search_path, even when a
        // migration failed, before surfacing the error.
        let reset = sql_query("SET search_path TO DEFAULT").execute(conn);
        let applied = applied?;
        reset?;
        outcomes.push(TenantMigrationOutcome {
            slug: tenant.slug,
            schema,
            applied,
        });
    }
    Ok(outcomes)
}

/// The key of the Postgres advisory lock that serializes migrations
/// (KAIROS-T-0330): "kairos" in ASCII. Replicas that start together, and a
/// `migrate-tenants` run, take it in turn.
pub const MIGRATION_LOCK_KEY: i64 = 0x6b61_6972_6f73;

/// Run `f` while this connection holds the migration lock (a session-level
/// advisory lock, [`MIGRATION_LOCK_KEY`]). The call waits for a holder on a
/// different connection to finish. The lock is released after `f`, also
/// when `f` fails.
///
/// KAIROS-T-0614: the wait for the holder has no `lock_timeout`, however
/// long the holder migrates. `f` runs with the `lock_timeout` of
/// [`crate::pool::LOCK_TIMEOUT`], so a migration that waits for a table
/// lock fails with the reason.
pub fn with_migration_lock<T, E>(
    conn: &mut PgConnection,
    f: impl FnOnce(&mut PgConnection) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<DieselError>,
{
    sql_query("SET lock_timeout = 0").execute(conn)?;
    sql_query("SELECT pg_advisory_lock($1)")
        .bind::<diesel::sql_types::BigInt, _>(MIGRATION_LOCK_KEY)
        .execute(conn)?;
    sql_query(crate::pool::lock_timeout_sql()).execute(conn)?;
    let result = f(conn);
    let unlocked = sql_query("SELECT pg_advisory_unlock($1)")
        .bind::<diesel::sql_types::BigInt, _>(MIGRATION_LOCK_KEY)
        .execute(conn);
    let value = result?;
    unlocked?;
    Ok(value)
}

/// The migration of one tenant at startup (KAIROS-T-0330).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantMigrationReport {
    /// The organization slug.
    pub slug: String,
    /// The schema the migrations ran in.
    pub schema: String,
    /// The versions applied (empty = up to date), or why the tenant could
    /// not migrate.
    pub result: Result<Vec<String>, String>,
}

/// Run the pending tenant migrations in EACH tenant schema, and go on after
/// a tenant that fails (KAIROS-T-0330): the server starts with the tenants
/// that migrated, and refuses the requests of a tenant that did not. Diesel
/// runs each migration in its own transaction, so a failed migration leaves
/// the schema at the last migration that worked.
///
/// KAIROS-T-0639: one query finds the stale schemas first
/// ([`stale_tenants`]). A current tenant gets `Ok` with no versions, and
/// no other statement. When that query fails, each tenant migrates as
/// before, and the log has the reason.
///
/// The error is only for a failure to list the tenants.
pub fn migrate_each_tenant(
    conn: &mut PgConnection,
) -> Result<Vec<TenantMigrationReport>, TenantError> {
    migrate_each_tenant_from(conn, &TENANT_MIGRATIONS)
}

/// [`migrate_each_tenant`] with a given migration tree. For tests of the
/// tree runner (KAIROS-T-0639).
#[doc(hidden)]
pub fn migrate_each_tenant_from(
    conn: &mut PgConnection,
    source: &dyn MigrationSource<Pg>,
) -> Result<Vec<TenantMigrationReport>, TenantError> {
    let tenants = list_tenants(conn)?;
    let stale = match stale_slugs(conn, &tenants, source) {
        Ok(stale) => Some(stale),
        Err(reason) => {
            // stderr, not tracing: at boot this runs before tracing starts.
            eprintln!(
                "The check for stale tenant schemas did not complete: {reason}. \
                 Each tenant migrates."
            );
            None
        }
    };
    let mut reports = Vec::with_capacity(tenants.len());
    for tenant in tenants {
        let schema = tenant_schema_name(&tenant.slug);
        let current = tenant.schema_exists
            && stale
                .as_ref()
                .is_some_and(|stale| !stale.contains(&tenant.slug));
        let result = if current {
            Ok(Vec::new())
        } else if tenant.schema_exists {
            migrate_schema(conn, &schema, source)
        } else {
            Err(format!(
                "schema \"{schema}\" does not exist (organization row present without schema)"
            ))
        };
        reports.push(TenantMigrationReport {
            slug: tenant.slug,
            schema,
            result,
        });
    }
    Ok(reports)
}

/// A [`MigrationSource`] by reference: the harness of diesel takes its
/// source by value.
struct SourceRef<'a>(&'a dyn MigrationSource<Pg>);

impl MigrationSource<Pg> for SourceRef<'_> {
    fn migrations(&self) -> diesel::migration::Result<Vec<Box<dyn Migration<Pg>>>> {
        self.0.migrations()
    }
}

#[derive(QueryableByName)]
struct AppliedRow {
    #[diesel(sql_type = Text)]
    slug: String,
    #[diesel(sql_type = BigInt)]
    applied: i64,
}

/// The slugs of the tenants whose schema does not have each migration of
/// `source` (KAIROS-T-0639). One query reads the bookkeeping table of
/// each schema. A tenant without a schema is not in the set:
/// [`migrate_each_tenant`] reports it on its own.
///
/// The query counts the versions of `source` that each schema has. A
/// compare of the newest version alone is not enough: a migration can
/// merge after a migration with a later version, and diesel runs it.
#[doc(hidden)]
pub fn stale_tenants(
    conn: &mut PgConnection,
    source: &dyn MigrationSource<Pg>,
) -> Result<BTreeSet<String>, String> {
    let tenants = list_tenants(conn).map_err(|e| e.to_string())?;
    stale_slugs(conn, &tenants, source)
}

fn stale_slugs(
    conn: &mut PgConnection,
    tenants: &[TenantInfo],
    source: &dyn MigrationSource<Pg>,
) -> Result<BTreeSet<String>, String> {
    let versions: Vec<String> = source
        .migrations()
        .map_err(|e| e.to_string())?
        .iter()
        .map(|m| m.name().version().to_string())
        .collect();
    let mut stale = BTreeSet::new();
    let mut parts = Vec::new();
    for tenant in tenants.iter().filter(|t| t.schema_exists) {
        // A validated slug has no quote, so it can go into the SQL text.
        if !is_valid_tenant_slug(&tenant.slug) {
            stale.insert(tenant.slug.clone());
            continue;
        }
        parts.push(format!(
            "SELECT '{slug}'::text AS slug, \
             (SELECT count(*) FROM \"{schema}\".__diesel_schema_migrations \
              WHERE version = ANY($1)) AS applied",
            slug = tenant.slug,
            schema = tenant_schema_name(&tenant.slug),
        ));
    }
    if parts.is_empty() {
        return Ok(stale);
    }
    let rows: Vec<AppliedRow> = sql_query(parts.join(" UNION ALL "))
        .bind::<Array<Text>, _>(&versions)
        .load(conn)
        .map_err(|e| e.to_string())?;
    let expected = versions.len() as i64;
    stale.extend(
        rows.into_iter()
            .filter(|row| row.applied < expected)
            .map(|row| row.slug),
    );
    Ok(stale)
}

/// Run the pending migrations of `source` in the current transaction
/// (KAIROS-T-0639). A migration that runs in a transaction runs as diesel
/// runs it, as a savepoint. A no-transaction migration runs its SQL from
/// `no_transaction_sql` without `CONCURRENTLY`, and its version goes into
/// the bookkeeping table. Returns the versions applied.
fn run_tree_in_transaction(
    conn: &mut PgConnection,
    source: &dyn MigrationSource<Pg>,
    no_transaction_sql: &[(&str, &str)],
) -> Result<Vec<String>, String> {
    let pending = conn
        .pending_migrations(SourceRef(source))
        .map_err(|e| e.to_string())?;
    let mut applied = Vec::with_capacity(pending.len());
    for migration in pending {
        let version = migration.name().version().to_string();
        if migration.metadata().run_in_transaction() {
            conn.run_migration(migration.as_ref())
                .map_err(|e| e.to_string())?;
        } else {
            let Some((_, sql)) = no_transaction_sql.iter().find(|(v, _)| *v == version) else {
                return Err(format!(
                    "the migration {} runs outside a transaction, and \
                     TENANT_NO_TRANSACTION_SQL has no SQL for it",
                    migration.name()
                ));
            };
            conn.batch_execute(&without_concurrently(sql))
                .map_err(|e| format!("the migration {}: {e}", migration.name()))?;
            sql_query("INSERT INTO __diesel_schema_migrations (version) VALUES ($1)")
                .bind::<Text, _>(&version)
                .execute(conn)
                .map_err(|e| e.to_string())?;
        }
        applied.push(version);
    }
    Ok(applied)
}

/// The pending tenant migrations of one schema, with the default
/// `search_path` restored afterwards.
fn migrate_schema(
    conn: &mut PgConnection,
    schema: &str,
    source: &dyn MigrationSource<Pg>,
) -> Result<Vec<String>, String> {
    sql_query(format!("SET search_path TO \"{schema}\""))
        .execute(conn)
        .map_err(|e| e.to_string())?;
    let applied = conn
        .run_pending_migrations(SourceRef(source))
        .map(|versions| versions.iter().map(|v| v.to_string()).collect())
        .map_err(|e| e.to_string());
    let reset = sql_query("SET search_path TO DEFAULT")
        .execute(conn)
        .map_err(|e| e.to_string());
    let applied = applied?;
    reset?;
    Ok(applied)
}

/// Is the schema of tenant `slug` at the newest tenant migration
/// (KAIROS-T-0330)? `false` for a missing schema. The default `search_path`
/// is restored afterwards.
pub fn tenant_schema_is_current(conn: &mut PgConnection, slug: &str) -> Result<bool, TenantError> {
    let schema = tenant_schema_name(slug);
    let exists = list_tenants(conn)?
        .into_iter()
        .any(|t| t.slug == slug && t.schema_exists);
    if !exists {
        return Ok(false);
    }
    sql_query(format!("SET search_path TO \"{schema}\"")).execute(conn)?;
    let pending =
        conn.has_pending_migration(TENANT_MIGRATIONS)
            .map_err(|e| TenantError::Migration {
                slug: slug.to_string(),
                message: e.to_string(),
            });
    sql_query("SET search_path TO DEFAULT").execute(conn)?;
    Ok(!pending?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_validation_matches_s0004_pattern() {
        // valid: starts lowercase, then [a-z0-9_-], total length 2..=63
        for slug in ["acme", "a1", "acme-co", "acme_co", "a23456789"] {
            assert!(is_valid_tenant_slug(slug), "{slug:?} should be valid");
        }
        let max = format!("a{}", "b".repeat(62));
        assert!(is_valid_tenant_slug(&max), "63 chars is valid");

        // invalid
        let too_long = format!("a{}", "b".repeat(63));
        for slug in [
            "",
            "a",
            "A",
            "ACME",
            "1acme",
            "-acme",
            "_acme",
            "acme co",
            "acme.co",
            "org acme",
            "acme;drop",
            too_long.as_str(),
        ] {
            assert!(!is_valid_tenant_slug(slug), "{slug:?} should be invalid");
        }
    }

    #[test]
    fn tenant_schema_name_prefixes_org() {
        assert_eq!(tenant_schema_name("acme"), "org_acme");
    }
}
