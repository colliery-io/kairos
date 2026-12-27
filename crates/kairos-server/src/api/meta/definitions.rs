//! `/api/metadata-definitions` (KAIROS-S-0005, model per KAIROS-A-0003):
//! CRUD over the tenant's reusable typed metadata fields.
//!
//! Reads are open tenant-wide; writes are org-admin only (A-0006). Enum
//! definitions carry their option list (`metadata_enum_options`); DELETE
//! is refused with 409 `DEFINITION_IN_USE` while any `item_metadata`
//! value or `template_metadata` association references the definition —
//! the FKs are `ON DELETE CASCADE`, so the application check is the
//! enforcement (S-0005 "fails if in use").
//!
//! That refusal **names** its blockers (KAIROS-T-0162): the short codes
//! of the work carrying a value, archived carriers marked as such, and
//! the slugs of the templates that collect the field. Counting an
//! archived carrier is legitimate under ADR-20 rule 6 — archived work is
//! still content — but only because rule 1 makes it reachable again
//! (KAIROS-T-0154/0155). A count alone left the admin nowhere to go,
//! which is what made KAIROS-T-0152 a trap.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use kairos_client::types as dto_base;
use kairos_client::types_meta as dto;
use kairos_db::models::enums::FieldType;
use kairos_db::models::templates::{
    MetadataDefinition, MetadataDefinitionChangeset, MetadataDefinitionScope,
    NewMetadataDefinition, NewMetadataEnumOption,
};
use serde_json::json;
use uuid::Uuid;

use super::{enum_option_values, require_org_admin};
use crate::api::convert_meta::definition_dto;
use crate::api::{clamp_pagination, parse_enum};
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/metadata-definitions",
            get(list_definitions).post(create_definition),
        )
        .route(
            "/api/metadata-definitions/{id}",
            get(get_definition)
                .patch(update_definition)
                .delete(delete_definition),
        )
}

/// Load a definition by id, or 404.
fn load(conn: &mut PgConnection, id: Uuid) -> Result<MetadataDefinition, ApiError> {
    use kairos_db::schema::metadata_definitions as definitions;
    definitions::table
        .filter(definitions::id.eq(id))
        .select(MetadataDefinition::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(format!("The metadata definition {id} does not exist."))
                .with_details(json!({ "field": "definition" }))
        })
}

/// The id of the definition that `reference` names, or 404
/// (KAIROS-T-0644). The reference is the slug or the id, as for a team
/// ([`crate::api::org::teams::team_by_ref`]): a reference with the form
/// of a UUID is an id, each other reference is a slug. Each
/// `/api/metadata-definitions/{id}` route takes it, so that a client that
/// has the slug makes one call.
pub(crate) fn definition_by_ref(
    conn: &mut PgConnection,
    reference: &str,
) -> Result<Uuid, ApiError> {
    use kairos_db::schema::metadata_definitions as definitions;
    if let Ok(id) = Uuid::parse_str(reference) {
        return load(conn, id).map(|definition| definition.id);
    }
    definitions::table
        .filter(definitions::slug.eq(reference))
        .select(definitions::id)
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "No metadata definition has the slug or the id {reference:?}."
            ))
            .with_details(json!({ "field": "definition" }))
        })
}

/// The entity-type vocabulary for scope rows (KAIROS-T-0078) — matches
/// the DDL CHECK and `kairos_core::short_code::ItemType::entity_type()`.
pub(crate) const ENTITY_TYPES: &[&str] = &["strategy", "initiative", "task", "document", "adr"];

/// Load a definition's scope rows in vocabulary order (empty = applies
/// to every entity type).
fn scopes_of(conn: &mut PgConnection, definition_id: Uuid) -> Result<Vec<String>, ApiError> {
    use kairos_db::schema::metadata_definition_scopes as scopes;
    let mut rows: Vec<String> = scopes::table
        .filter(scopes::metadata_definition_id.eq(definition_id))
        .select(scopes::entity_type)
        .load(conn)
        .map_err(ApiError::internal)?;
    rows.sort_by_key(|t| ENTITY_TYPES.iter().position(|v| v == t));
    Ok(rows)
}

/// Validate an entity_types list: known values, no duplicates.
fn check_entity_types(entity_types: &[String]) -> Result<(), ApiError> {
    for entity_type in entity_types {
        if !ENTITY_TYPES.contains(&entity_type.as_str()) {
            return Err(ApiError::validation(format!(
                "The value {entity_type:?} of entity_types is not an entity type. The \
                 entity types are: {}.",
                ENTITY_TYPES.join(", ")
            ))
            .with_details(json!({ "field": "entity_types" })));
        }
    }
    let mut deduped = entity_types.to_vec();
    deduped.sort();
    deduped.dedup();
    if deduped.len() != entity_types.len() {
        return Err(ApiError::validation(
            "The list entity_types has the same entity type two times. Send each entity \
             type one time.",
        )
        .with_details(json!({ "field": "entity_types" })));
    }
    Ok(())
}

/// Replace a definition's scope rows (delete + insert, caller's
/// transaction). An empty list clears the scopes — applies-to-all.
fn replace_scopes(
    conn: &mut PgConnection,
    definition_id: Uuid,
    entity_types: &[String],
) -> Result<(), DieselError> {
    use kairos_db::schema::metadata_definition_scopes as scopes;
    diesel::delete(scopes::table.filter(scopes::metadata_definition_id.eq(definition_id)))
        .execute(conn)?;
    let rows: Vec<MetadataDefinitionScope> = entity_types
        .iter()
        .map(|entity_type| MetadataDefinitionScope {
            metadata_definition_id: definition_id,
            entity_type: entity_type.clone(),
        })
        .collect();
    if !rows.is_empty() {
        diesel::insert_into(scopes::table)
            .values(&rows)
            .execute(conn)?;
    }
    Ok(())
}

/// Hydrate a definition row with its option values and scopes.
pub(crate) fn hydrate(
    conn: &mut PgConnection,
    definition: MetadataDefinition,
) -> Result<dto::MetadataDefinition, ApiError> {
    let options = enum_option_values(conn, definition.id)?;
    let entity_types = scopes_of(conn, definition.id)?;
    Ok(definition_dto(definition, options, entity_types))
}

/// The option-list rules shared by create and update: enum definitions
/// need at least one option; other types must not carry any.
fn check_option_rules(field_type: FieldType, options: &[String]) -> Result<(), ApiError> {
    match field_type {
        FieldType::Enum if options.is_empty() => Err(ApiError::validation(
            "A metadata definition of the type enum must have one value or more in \
             enum_options.",
        )
        .with_details(json!({ "field": "enum_options" }))),
        FieldType::String | FieldType::Date if !options.is_empty() => {
            Err(ApiError::validation(format!(
                "The request has enum_options, and the field_type is {field_type}. Only a \
                 definition of the type enum has enum_options."
            ))
            .with_details(json!({ "field": "enum_options" })))
        }
        _ => Ok(()),
    }
}

/// Replace a definition's option list (delete + insert, caller's
/// transaction).
fn replace_options(
    conn: &mut PgConnection,
    definition_id: Uuid,
    options: &[String],
) -> Result<(), DieselError> {
    use kairos_db::schema::metadata_enum_options as option_rows;
    diesel::delete(
        option_rows::table.filter(option_rows::metadata_definition_id.eq(definition_id)),
    )
    .execute(conn)?;
    let rows: Vec<NewMetadataEnumOption> = options
        .iter()
        .enumerate()
        .map(|(position, value)| NewMetadataEnumOption {
            metadata_definition_id: definition_id,
            value: value.clone(),
            position: position as i32,
        })
        .collect();
    if !rows.is_empty() {
        diesel::insert_into(option_rows::table)
            .values(&rows)
            .execute(conn)?;
    }
    Ok(())
}

/// Map the unique violations a definition write can hit (`slug` UNIQUE,
/// duplicate option values) to 422; everything else is internal.
fn map_write_error(e: DieselError) -> ApiError {
    match e {
        DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, info) => {
            // The two unique keys: `slug` on the definition, and the
            // option value on its enum options.
            let field = if info
                .constraint_name()
                .is_some_and(|name| name.contains("slug"))
            {
                "slug"
            } else {
                "enum_options"
            };
            ApiError::validation(format!(
                "The metadata definition is in conflict with a definition that exists: {}.",
                info.message()
            ))
            .with_details(json!({ "field": field }))
        }
        e => ApiError::internal(e),
    }
}

/// How many blockers a `DEFINITION_IN_USE` refusal names before it falls
/// back to "and N more" — the `BOARD_NOT_EMPTY` guard's precedent
/// (`api/org/mod.rs`), so a field stamped on 4,000 items does not answer
/// with 4,000 short codes.
const NAMED_BLOCKER_LIMIT: i64 = 20;

/// One work item carrying a definition's value: its short code, and
/// whether it is archived (`deleted_at` set).
struct Carrier {
    short_code: String,
    archived: bool,
}

impl Carrier {
    /// `ACME-T-0007`, or `ACME-T-0007 (archived)` — the marking is the
    /// point: it tells the admin the value is there but the item is
    /// hidden by default, so they know to go looking past the default
    /// listings (ADR-20 rule 3).
    fn label(&self) -> String {
        if self.archived {
            format!("{} (archived)", self.short_code)
        } else {
            self.short_code.clone()
        }
    }
}

/// The work items carrying `definition_id`'s values (at most `limit`),
/// live and archived alike, for a refusal that names what to clear.
///
/// `item_metadata.item_id` carries no FK — item ids span the five entity
/// tables in one shared UUID space — so this is one query per table, the
/// same shape as `live_board_item_codes`. Unlike that guard this one does
/// **not** filter on `deleted_at`: it asks "does anything still refer to
/// this definition?", not "is there still live work here?" (ADR-20
/// rules 5 and 6 are different questions).
fn carrying_items(
    conn: &mut PgConnection,
    definition_id: Uuid,
    limit: i64,
) -> Result<Vec<Carrier>, ApiError> {
    use kairos_db::schema::{adrs, documents, initiatives, item_metadata, strategies, tasks};

    /// The carriers in one entity table, cheapest form: the id subquery
    /// is repeated per table because it borrows nothing reusable.
    macro_rules! carriers_in {
        ($table:ident) => {{
            $table::table
                .filter(
                    $table::id.eq_any(
                        item_metadata::table
                            .select(item_metadata::item_id)
                            .filter(item_metadata::metadata_definition_id.eq(definition_id)),
                    ),
                )
                .order($table::short_code.asc())
                .limit(limit)
                .select(($table::short_code, $table::deleted_at))
                .load::<(String, Option<chrono::DateTime<chrono::Utc>>)>(conn)
                .map_err(ApiError::internal)?
                .into_iter()
                .map(|(short_code, deleted_at)| Carrier {
                    short_code,
                    archived: deleted_at.is_some(),
                })
        }};
    }

    let mut carriers: Vec<Carrier> = carriers_in!(strategies).collect();
    carriers.extend(carriers_in!(initiatives));
    carriers.extend(carriers_in!(tasks));
    carriers.extend(carriers_in!(documents));
    carriers.extend(carriers_in!(adrs));
    carriers.truncate(limit.max(0) as usize);
    Ok(carriers)
}

/// The slugs of the templates that collect `definition_id` (at most
/// `limit`). Templates are hard-deleted, so there is nothing to mark.
fn carrying_templates(
    conn: &mut PgConnection,
    definition_id: Uuid,
    limit: i64,
) -> Result<Vec<String>, ApiError> {
    use kairos_db::schema::{template_metadata, templates};
    templates::table
        .filter(
            templates::id.eq_any(
                template_metadata::table
                    .select(template_metadata::template_id)
                    .filter(template_metadata::metadata_definition_id.eq(definition_id)),
            ),
        )
        .order(templates::slug.asc())
        .limit(limit.max(0))
        .select(templates::slug)
        .load::<String>(conn)
        .map_err(ApiError::internal)
}

/// `[a, b, and 3 more]` — the named blockers plus however many were left
/// unnamed, so the admin knows the list is not the whole story.
fn blocker_list(labels: &[String], total: i64) -> String {
    let unnamed = total - labels.len() as i64;
    let mut rendered = labels.join(", ");
    if unnamed > 0 {
        if !rendered.is_empty() {
            rendered.push_str(", ");
        }
        rendered.push_str(&format!("and {unnamed} more"));
    }
    format!("[{rendered}]")
}

/// Query of [`list_definitions`]: pagination plus the KAIROS-T-0078
/// entity-type filter. (A local struct rather than `#[serde(flatten)]`
/// over [`dto_base::Pagination`] — serde_urlencoded does not flatten.)
#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(crate) struct DefinitionListQuery {
    /// Page size (default 50, max 200).
    #[serde(default)]
    limit: Option<i64>,
    /// Rows to skip (default 0).
    #[serde(default)]
    offset: Option<i64>,
    /// Only definitions applying to this entity type
    /// (`strategy|initiative|task|document|adr`): unscoped definitions
    /// plus those whose scopes include it.
    #[serde(default)]
    entity_type: Option<String>,
}

/// List metadata definitions with their enum options and scopes (open
/// tenant-wide), optionally filtered to one entity type's catalog.
#[utoipa::path(
    get,
    path = "/api/metadata-definitions",
    tag = "metadata-definitions",
    params(DefinitionListQuery),
    responses(
        (status = 200, description = "Page of definitions", body = dto_base::ListEnvelope<dto::MetadataDefinition>),
        (status = 422, description = "Bad entity_type value", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_definitions(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<DefinitionListQuery>,
) -> Result<Json<dto_base::ListEnvelope<dto::MetadataDefinition>>, ApiError> {
    let pagination = dto_base::Pagination {
        limit: query.limit,
        offset: query.offset,
    };
    let (limit, offset) = clamp_pagination(&pagination);
    if let Some(entity_type) = &query.entity_type
        && !ENTITY_TYPES.contains(&entity_type.as_str())
    {
        return Err(ApiError::validation(format!(
            "The value {entity_type:?} of entity_type is not an entity type. The entity \
             types are: {}.",
            ENTITY_TYPES.join(", ")
        ))
        .with_details(json!({ "parameter": "entity_type" })));
    }
    let entity_type = query.entity_type;
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::metadata_definition_scopes as scopes;
            use kairos_db::schema::metadata_definitions as definitions;
            let mut base = definitions::table.into_boxed();
            let mut count = definitions::table.into_boxed();
            if let Some(entity_type) = &entity_type {
                // In scope = unscoped (no rows at all) OR a scope row for
                // this type exists.
                base = base.filter(
                    definitions::id
                        .eq_any(
                            scopes::table
                                .select(scopes::metadata_definition_id)
                                .filter(scopes::entity_type.eq(entity_type.clone())),
                        )
                        .or(definitions::id
                            .ne_all(scopes::table.select(scopes::metadata_definition_id))),
                );
                count = count.filter(
                    definitions::id
                        .eq_any(
                            scopes::table
                                .select(scopes::metadata_definition_id)
                                .filter(scopes::entity_type.eq(entity_type.clone())),
                        )
                        .or(definitions::id
                            .ne_all(scopes::table.select(scopes::metadata_definition_id))),
                );
            }
            let total: i64 = count.count().get_result(conn).map_err(ApiError::internal)?;
            let rows: Vec<MetadataDefinition> = base
                .order(definitions::slug.asc())
                .limit(limit)
                .offset(offset)
                .select(MetadataDefinition::as_select())
                .load(conn)
                .map_err(ApiError::internal)?;
            let items = rows
                .into_iter()
                .map(|row| hydrate(conn, row))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(dto_base::ListEnvelope {
                items,
                total,
                limit,
                offset,
            })
        })
        .await?;
    Ok(Json(envelope))
}

/// Create a metadata definition (org admin only, A-0006).
#[utoipa::path(
    post,
    path = "/api/metadata-definitions",
    tag = "metadata-definitions",
    request_body = dto::CreateMetadataDefinitionRequest,
    responses(
        (status = 201, description = "Created", body = dto::MetadataDefinition),
        (status = 403, description = "Caller is not an org admin", body = dto_base::ErrorEnvelope),
        (status = 422, description = "Bad field_type, option rules, or duplicate slug", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn create_definition(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiJson(body): ApiJson<dto::CreateMetadataDefinitionRequest>,
) -> Result<(StatusCode, Json<dto::MetadataDefinition>), ApiError> {
    require_org_admin(&tenant)?;
    let created = state
        .blocking
        .run(&tenant.slug, move |conn| create_definition_in(conn, &body))
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// The ONE implementation of `POST /api/metadata-definitions`
/// and of the MCP tool `save_metadata_definition` (KAIROS-T-0443).
/// The caller checks that the person is an organization admin.
pub(crate) fn create_definition_in(
    conn: &mut PgConnection,
    body: &dto::CreateMetadataDefinitionRequest,
) -> Result<dto::MetadataDefinition, ApiError> {
    let field_type = parse_enum(&body.field_type, "field_type", FieldType::ALL)?;
    check_option_rules(field_type, &body.enum_options)?;
    check_entity_types(&body.entity_types)?;
    use kairos_db::schema::metadata_definitions as definitions;
    crate::api::org::note_loose_slug("metadata definition", &body.slug);
    let created = conn
        .transaction::<MetadataDefinition, DieselError, _>(|conn| {
            let created: MetadataDefinition = diesel::insert_into(definitions::table)
                .values(NewMetadataDefinition {
                    name: body.name.clone(),
                    slug: body.slug.clone(),
                    field_type,
                    is_system_default: false,
                })
                .returning(MetadataDefinition::as_returning())
                .get_result(conn)?;
            replace_options(conn, created.id, &body.enum_options)?;
            replace_scopes(conn, created.id, &body.entity_types)?;
            Ok(created)
        })
        .map_err(map_write_error)?;
    hydrate(conn, created)
}

/// Get one definition with its enum options (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/metadata-definitions/{id}",
    tag = "metadata-definitions",
    params(("id" = String, Path, description = "The slug or the id (UUID) of the definition")),
    responses(
        (status = 200, description = "The definition", body = dto::MetadataDefinition),
        (status = 404, description = "Unknown slug or id", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn get_definition(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
) -> Result<Json<dto::MetadataDefinition>, ApiError> {
    let definition = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let id = definition_by_ref(conn, &id)?;
            let definition = load(conn, id)?;
            hydrate(conn, definition)
        })
        .await?;
    Ok(Json(definition))
}

/// Update a definition (org admin only): rename, re-slug, and/or replace
/// the enum option list. The field type is immutable — existing
/// `item_metadata` values were validated against it (A-0003).
///
/// A body with no field is a 422 `VALIDATION`. A body whose values are
/// equal to the stored values writes nothing and makes no activity entry.
/// A real change makes an activity entry (KAIROS-T-0268).
#[utoipa::path(
    patch,
    path = "/api/metadata-definitions/{id}",
    tag = "metadata-definitions",
    params(("id" = String, Path, description = "The slug or the id (UUID) of the definition")),
    request_body = dto::UpdateMetadataDefinitionRequest,
    responses(
        (status = 200, description = "Updated", body = dto::MetadataDefinition),
        (status = 403, description = "Caller is not an org admin", body = dto_base::ErrorEnvelope),
        (status = 404, description = "Unknown slug or id", body = dto_base::ErrorEnvelope),
        (status = 422, description = "No field to change, option rules, or duplicate slug", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_definition(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateMetadataDefinitionRequest>,
) -> Result<Json<dto::MetadataDefinition>, ApiError> {
    require_org_admin(&tenant)?;
    let user = auth.user_id;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let id = definition_by_ref(conn, &id)?;
            update_definition_in(conn, user, id, &body)
        })
        .await?;
    Ok(Json(updated))
}

/// The ONE implementation of `PATCH /api/metadata-definitions/{id}`
/// and of the MCP tool `save_metadata_definition` (KAIROS-T-0443).
/// The caller checks that the person is an organization admin.
pub(crate) fn update_definition_in(
    conn: &mut PgConnection,
    user: Uuid,
    id: Uuid,
    body: &dto::UpdateMetadataDefinitionRequest,
) -> Result<dto::MetadataDefinition, ApiError> {
    if body.name.is_none()
        && body.slug.is_none()
        && body.enum_options.is_none()
        && body.entity_types.is_none()
    {
        return Err(ApiError::validation(
            "The request has no field to change. Send one or more of name, slug, enum_options \
             and entity_types.",
        )
        .with_details(json!({
            "field": "name",
            "fields": ["name", "slug", "enum_options", "entity_types"],
        })));
    }
    if let Some(entity_types) = &body.entity_types {
        check_entity_types(entity_types)?;
    }
    use kairos_db::schema::metadata_definitions as definitions;
    let existing = load(conn, id)?;
    if let Some(options) = &body.enum_options {
        if existing.field_type != FieldType::Enum {
            return Err(ApiError::validation(format!(
                "The request has enum_options, and the field_type is {}. Only a \
                 definition of the type enum has enum_options.",
                existing.field_type
            ))
            .with_details(json!({ "field": "enum_options" })));
        }
        check_option_rules(FieldType::Enum, options)?;
    }
    // KAIROS-T-0268: only a value that is different from the stored
    // value goes to the write. The options are a list in sequence;
    // the entity types are a set.
    let options = match body.enum_options.clone() {
        Some(options) if options == enum_option_values(conn, id)? => None,
        options => options,
    };
    let entity_types = match body.entity_types.clone() {
        Some(sent) => {
            let mut sorted = sent.clone();
            sorted.sort_by_key(|t| ENTITY_TYPES.iter().position(|v| v == t));
            (sorted != scopes_of(conn, id)?).then_some(sent)
        }
        None => None,
    };
    let changes = MetadataDefinitionChangeset {
        name: body.name.clone().filter(|name| *name != existing.name),
        slug: body.slug.clone().filter(|slug| *slug != existing.slug),
        field_type: None,
        is_system_default: None,
        updated_at: Some(chrono::Utc::now()),
    };
    if changes.name.is_none()
        && changes.slug.is_none()
        && options.is_none()
        && entity_types.is_none()
    {
        return hydrate(conn, existing);
    }
    // Only a new slug: a definition with an old one that breaks the rule
    // can change its other fields with no warning.
    if let Some(slug) = &changes.slug {
        crate::api::org::note_loose_slug("metadata definition", slug);
    }
    let updated = conn
        .transaction::<MetadataDefinition, DieselError, _>(|conn| {
            let updated: MetadataDefinition =
                diesel::update(definitions::table.filter(definitions::id.eq(id)))
                    .set(changes)
                    .returning(MetadataDefinition::as_returning())
                    .get_result(conn)?;
            if let Some(options) = &options {
                replace_options(conn, id, options)?;
            }
            if let Some(entity_types) = &entity_types {
                replace_scopes(conn, id, entity_types)?;
            }
            // KAIROS-T-0636: the name is a label in the embedded text of
            // each item with a value of the definition.
            if updated.name != existing.name {
                kairos_db::embeddings::mark_definition_dirty(conn, id)?;
            }
            super::log_meta_activity(
                conn,
                user,
                "metadata_definition",
                id,
                format!("metadata_definition_settings:{}", updated.slug),
            )?;
            Ok(updated)
        })
        .map_err(map_write_error)?;
    hydrate(conn, updated)
}

/// Delete a definition (org admin only). Refused with 409
/// `DEFINITION_IN_USE` while any item value or template association
/// references it (S-0005 "fails if in use") — and the refusal names the
/// carrying work and templates, archived carriers marked (KAIROS-T-0162).
#[utoipa::path(
    delete,
    path = "/api/metadata-definitions/{id}",
    tag = "metadata-definitions",
    params(("id" = String, Path, description = "The slug or the id (UUID) of the definition")),
    responses(
        (status = 200, description = "Deleted", body = dto::DeletedResponse),
        (status = 403, description = "Caller is not an org admin", body = dto_base::ErrorEnvelope),
        (status = 404, description = "Unknown slug or id", body = dto_base::ErrorEnvelope),
        (status = 409, description = "Definition is in use; the message names the carrying items and templates", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn delete_definition(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
) -> Result<Json<dto::DeletedResponse>, ApiError> {
    require_org_admin(&tenant)?;
    let deleted = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let id = definition_by_ref(conn, &id)?;
            delete_definition_in(conn, id)
        })
        .await?;
    Ok(Json(deleted))
}

/// The ONE implementation of `DELETE /api/metadata-definitions/{id}`
/// and of the MCP tool `delete_metadata_definition` (KAIROS-T-0443).
/// The caller checks that the person is an organization admin.
pub(crate) fn delete_definition_in(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<dto::DeletedResponse, ApiError> {
    use kairos_db::schema::{item_metadata, metadata_definitions, template_metadata};
    let definition = load(conn, id)?;
    let item_values: i64 = item_metadata::table
        .filter(item_metadata::metadata_definition_id.eq(id))
        .count()
        .get_result(conn)
        .map_err(ApiError::internal)?;
    let template_fields: i64 = template_metadata::table
        .filter(template_metadata::metadata_definition_id.eq(id))
        .count()
        .get_result(conn)
        .map_err(ApiError::internal)?;
    if item_values + template_fields > 0 {
        let carriers = carrying_items(conn, id, NAMED_BLOCKER_LIMIT)?;
        let templates = carrying_templates(conn, id, NAMED_BLOCKER_LIMIT)?;
        let has_archived = carriers.iter().any(|carrier| carrier.archived);
        let mut blockers: Vec<String> = Vec::new();
        if item_values > 0 {
            let labels: Vec<String> = carriers.iter().map(|carrier| carrier.label()).collect();
            blockers.push(format!(
                "These items have a value: {}",
                blocker_list(&labels, item_values)
            ));
        }
        if template_fields > 0 {
            blockers.push(format!(
                "These templates have the field: {}",
                blocker_list(&templates, template_fields)
            ));
        }
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "DEFINITION_IN_USE",
            format!(
                "The metadata definition {:?} is in use. The number of item \
                 values is {item_values}, and the number of template fields is \
                 {template_fields}. {}. Remove each value and each field. Then \
                 delete the definition.{}",
                definition.slug,
                blockers.join(". "),
                if has_archived {
                    " You can read an archived item by its short code. Restore \
                     the item, and then remove its value."
                } else {
                    ""
                }
            ),
        )
        .with_details(json!({
            "item_values": item_values,
            "template_fields": template_fields,
            "items": carriers
                .iter()
                .map(|carrier| json!({
                    "short_code": carrier.short_code,
                    "archived": carrier.archived,
                }))
                .collect::<Vec<_>>(),
            "templates": templates,
        })));
    }
    diesel::delete(metadata_definitions::table.filter(metadata_definitions::id.eq(id)))
        .execute(conn)
        .map_err(ApiError::internal)?;
    Ok(dto::DeletedResponse { id: id.to_string() })
}

#[cfg(test)]
mod tests {
    use super::blocker_list;

    /// The cap is what makes naming blockers affordable, so the remainder
    /// has to be visible: a field stamped on thousands of items must
    /// still answer with something readable, and the admin must know the
    /// list is partial. (`tests/meta.rs` covers the query itself against
    /// a live stack.)
    #[test]
    fn blocker_list_names_what_it_can_and_counts_the_rest() {
        assert_eq!(blocker_list(&["ACME-T-0001".into()], 1), "[ACME-T-0001]");
        assert_eq!(
            blocker_list(&["ACME-T-0001".into(), "ACME-T-0002 (archived)".into()], 5),
            "[ACME-T-0001, ACME-T-0002 (archived), and 3 more]"
        );
        // A carrier id that resolves to none of the five entity tables
        // cannot be named; the count still has to own up to it.
        assert_eq!(blocker_list(&[], 4), "[and 4 more]");
    }
}
