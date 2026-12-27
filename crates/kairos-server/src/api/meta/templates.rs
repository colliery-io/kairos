//! `/api/templates` (KAIROS-S-0005, model per KAIROS-A-0003): CRUD over
//! the tenant's templates and their metadata-field associations. Each
//! template has an item type, one for each fixed type (KAIROS-A-0087).
//!
//! Reads are open tenant-wide; writes are org-admin only (A-0006). The
//! detail response carries the template content plus its associated
//! metadata definitions with defaults/required flags (what create-from-
//! template stamps). DELETE is a hard delete: templates have no ongoing
//! relationship to documents (A-0003 — `documents.template_id` is `ON
//! DELETE SET NULL`, associations cascade).

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use kairos_client::types as dto_base;
use kairos_client::types_meta as dto;
use kairos_core::sections::{SectionType, normalize_heading};
use kairos_db::models::templates::{
    MetadataDefinition, NewTemplate, NewTemplateMetadata, NewTemplateSection, Template,
    TemplateChangeset, TemplateMetadata, TemplateSection,
};
use uuid::Uuid;

use super::{enum_option_values, require_org_admin, validate_metadata_value};
use crate::api::clamp_pagination;
use crate::api::convert::IntoDto;
use crate::api::convert_meta::template_detail_dto;
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/templates", get(list_templates).post(create_template))
        .route(
            "/api/templates/{id}",
            get(get_template)
                .patch(update_template)
                .delete(delete_template),
        )
}

/// Load a template by id, or 404.
fn load(conn: &mut PgConnection, id: Uuid) -> Result<Template, ApiError> {
    use kairos_db::schema::templates;
    templates::table
        .filter(templates::id.eq(id))
        .select(Template::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(format!("The template {id} does not exist."))
                .with_details(serde_json::json!({ "field": "template" }))
        })
}

/// The id of the template that `reference` names, or 404 (KAIROS-T-0644).
/// The reference is the slug or the id, as for a team
/// ([`crate::api::org::teams::team_by_ref`]): a reference with the form
/// of a UUID is an id, each other reference is a slug. Each
/// `/api/templates/{id}` route takes it, so that a client that has the
/// slug makes one call.
pub(crate) fn template_by_ref(conn: &mut PgConnection, reference: &str) -> Result<Uuid, ApiError> {
    use kairos_db::schema::templates;
    if let Ok(id) = Uuid::parse_str(reference) {
        return load(conn, id).map(|template| template.id);
    }
    templates::table
        .filter(templates::slug.eq(reference))
        .select(templates::id)
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(format!("No template has the slug or the id {reference:?}."))
                .with_details(serde_json::json!({ "field": "template" }))
        })
}

/// The template's associated metadata fields, hydrated with their
/// definitions (ordered by definition slug).
fn metadata_fields(
    conn: &mut PgConnection,
    template_id: Uuid,
) -> Result<Vec<dto::TemplateMetadataField>, ApiError> {
    use kairos_db::schema::{metadata_definitions, template_metadata};
    let rows: Vec<(TemplateMetadata, MetadataDefinition)> = template_metadata::table
        .inner_join(metadata_definitions::table)
        .filter(template_metadata::template_id.eq(template_id))
        .order(metadata_definitions::slug.asc())
        .select((
            TemplateMetadata::as_select(),
            MetadataDefinition::as_select(),
        ))
        .load(conn)
        .map_err(ApiError::internal)?;
    rows.into_iter()
        .map(|(association, definition)| {
            let enum_options = enum_option_values(conn, definition.id)?;
            Ok(dto::TemplateMetadataField {
                definition_id: definition.id.to_string(),
                slug: definition.slug,
                name: definition.name,
                field_type: definition.field_type.to_string(),
                enum_options,
                default_value: association.default_value,
                required: association.required,
            })
        })
        .collect()
}

/// The detail payload (template + hydrated metadata fields).
pub(crate) fn detail(
    conn: &mut PgConnection,
    template: Template,
) -> Result<dto::TemplateDetail, ApiError> {
    let metadata = metadata_fields(conn, template.id)?;
    let sections = stored_sections(conn, template.id)?;
    Ok(template_detail_dto(template, metadata, sections))
}

/// The typed sections of a template, in the order that the admin sent
/// (KAIROS-T-0729).
pub(crate) fn stored_sections(
    conn: &mut PgConnection,
    template_id: Uuid,
) -> Result<Vec<dto::TemplateSection>, ApiError> {
    use kairos_db::schema::template_sections;
    let rows: Vec<TemplateSection> = template_sections::table
        .filter(template_sections::template_id.eq(template_id))
        .order(template_sections::position.asc())
        .select(TemplateSection::as_select())
        .load(conn)
        .map_err(ApiError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| dto::TemplateSection {
            heading: row.heading,
            section_type: row.section_type,
        })
        .collect())
}

/// Check the typed sections of a template write (KAIROS-T-0729): each type
/// is known (an unknown type is refused and named), each heading is one
/// line of text with no `#`, and no heading is repeated. Gives the
/// sections with the trimmed heading. Pure.
fn resolve_sections(
    sections: &[dto::TemplateSection],
) -> Result<Vec<dto::TemplateSection>, ApiError> {
    let mut resolved: Vec<dto::TemplateSection> = Vec::with_capacity(sections.len());
    for (index, section) in sections.iter().enumerate() {
        let section_type: SectionType = section.section_type.parse().map_err(
            |e: kairos_core::sections::UnknownSectionType| {
                ApiError::validation(e.to_string()).with_details(serde_json::json!({
                    "field": format!("sections[{index}].type"),
                    "value": section.section_type,
                    "allowed": SectionType::names(),
                }))
            },
        )?;
        let heading = normalize_heading(&section.heading).map_err(|e| {
            ApiError::validation(e.to_string()).with_details(serde_json::json!({
                "field": format!("sections[{index}].heading"),
            }))
        })?;
        if resolved.iter().any(|seen| seen.heading == heading) {
            return Err(ApiError::validation(format!(
                "The request has the heading {heading:?} two times. Send each heading one time."
            ))
            .with_details(serde_json::json!({
                "field": format!("sections[{index}].heading"),
            })));
        }
        resolved.push(dto::TemplateSection {
            heading,
            section_type: section_type.as_str().to_string(),
        });
    }
    Ok(resolved)
}

/// Replace the typed sections of a template (caller's transaction).
fn replace_sections(
    conn: &mut PgConnection,
    template_id: Uuid,
    sections: &[dto::TemplateSection],
) -> Result<(), DieselError> {
    use kairos_db::schema::template_sections;
    diesel::delete(template_sections::table.filter(template_sections::template_id.eq(template_id)))
        .execute(conn)?;
    let rows: Vec<NewTemplateSection> = sections
        .iter()
        .enumerate()
        .map(|(position, section)| NewTemplateSection {
            template_id,
            heading: section.heading.clone(),
            section_type: section.section_type.clone(),
            position: i32::try_from(position).unwrap_or(i32::MAX),
        })
        .collect();
    if !rows.is_empty() {
        diesel::insert_into(template_sections::table)
            .values(&rows)
            .execute(conn)?;
    }
    // KAIROS-T-0731: the stored checks of the documents of the template are
    // stale. The periodic pass `section-checks` checks them again.
    kairos_db::section_checks::mark_template_stale(conn, template_id)?;
    Ok(())
}

/// Resolve + validate a template write's metadata entries (KAIROS-A-0003:
/// slugs must name existing definitions, defaults must satisfy the
/// definition's type, no duplicate slugs). Returns `(definition_id,
/// default_value, required)` triples ready to insert.
fn resolve_entries(
    conn: &mut PgConnection,
    entries: &[dto::TemplateMetadataEntry],
) -> Result<Vec<(Uuid, Option<String>, bool)>, ApiError> {
    use kairos_db::schema::metadata_definitions as definitions;
    let mut resolved: Vec<(Uuid, Option<String>, bool)> = Vec::with_capacity(entries.len());
    let mut seen: Vec<&str> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        if seen.contains(&entry.definition_slug.as_str()) {
            return Err(ApiError::validation(format!(
                "The request has the definition slug {:?} two times. Send each definition \
                 one time.",
                entry.definition_slug
            ))
            .with_details(serde_json::json!({
                "field": format!("metadata[{index}].definition_slug"),
            })));
        }
        seen.push(&entry.definition_slug);
        let definition: MetadataDefinition = definitions::table
            .filter(definitions::slug.eq(&entry.definition_slug))
            .select(MetadataDefinition::as_select())
            .first(conn)
            .optional()
            .map_err(ApiError::internal)?
            .ok_or_else(|| {
                ApiError::validation(format!(
                    "No metadata definition has the slug {:?}.",
                    entry.definition_slug
                ))
                .with_details(serde_json::json!({
                    "field": format!("metadata[{index}].definition_slug"),
                }))
            })?;
        if let Some(default_value) = &entry.default_value {
            validate_metadata_value(
                conn,
                &definition,
                default_value,
                &format!("metadata[{index}].default_value"),
            )?;
        }
        resolved.push((definition.id, entry.default_value.clone(), entry.required));
    }
    Ok(resolved)
}

/// The stored metadata associations of a template, as
/// `(definition_id, default_value, required)` triples.
fn stored_entries(
    conn: &mut PgConnection,
    template_id: Uuid,
) -> Result<Vec<(Uuid, Option<String>, bool)>, ApiError> {
    use kairos_db::schema::template_metadata;
    let rows: Vec<TemplateMetadata> = template_metadata::table
        .filter(template_metadata::template_id.eq(template_id))
        .select(TemplateMetadata::as_select())
        .load(conn)
        .map_err(ApiError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.metadata_definition_id, row.default_value, row.required))
        .collect())
}

/// Two lists of entries are the same set: the sequence is not a value
/// (the detail sorts the fields by slug). Pure.
fn same_entries(
    sent: &[(Uuid, Option<String>, bool)],
    stored: &[(Uuid, Option<String>, bool)],
) -> bool {
    let mut sent = sent.to_vec();
    let mut stored = stored.to_vec();
    sent.sort();
    stored.sort();
    sent == stored
}

/// Replace a template's metadata associations (caller's transaction).
fn replace_associations(
    conn: &mut PgConnection,
    template_id: Uuid,
    entries: &[(Uuid, Option<String>, bool)],
) -> Result<(), DieselError> {
    use kairos_db::schema::template_metadata;
    diesel::delete(template_metadata::table.filter(template_metadata::template_id.eq(template_id)))
        .execute(conn)?;
    let rows: Vec<NewTemplateMetadata> = entries
        .iter()
        .map(
            |(metadata_definition_id, default_value, required)| NewTemplateMetadata {
                template_id,
                metadata_definition_id: *metadata_definition_id,
                default_value: default_value.clone(),
                required: *required,
            },
        )
        .collect();
    if !rows.is_empty() {
        diesel::insert_into(template_metadata::table)
            .values(&rows)
            .execute(conn)?;
    }
    Ok(())
}

/// The item types of a template (KAIROS-T-0787).
pub(crate) const ITEM_TYPES: [&str; 5] = ["strategy", "initiative", "task", "document", "adr"];
/// The task types of a task template (KAIROS-T-0787).
pub(crate) const TASK_TYPES: [&str; 5] = ["task", "bug", "tech_debt", "support", "spike"];

/// Check the item type and the task type of a new template
/// (KAIROS-T-0787, KAIROS-A-0087): a known item type; a task type for a
/// task template and for no other; one template for each fixed type (each
/// type but `document`). A second template of a fixed type is refused, and
/// the refusal names the template that has the type.
fn check_type(
    conn: &mut PgConnection,
    item_type: &str,
    task_type: Option<&str>,
) -> Result<(), ApiError> {
    if !ITEM_TYPES.contains(&item_type) {
        return Err(ApiError::validation(format!(
            "The item type {item_type:?} is not known. Send one of: {}.",
            ITEM_TYPES.join(", ")
        ))
        .with_details(serde_json::json!({
            "field": "item_type",
            "value": item_type,
            "allowed": ITEM_TYPES,
        })));
    }
    match (item_type, task_type) {
        ("task", None) => {
            return Err(ApiError::validation(format!(
                "A task template needs a task type. Send task_type: one of {}.",
                TASK_TYPES.join(", ")
            ))
            .with_details(serde_json::json!({ "field": "task_type", "allowed": TASK_TYPES })));
        }
        ("task", Some(task_type)) if !TASK_TYPES.contains(&task_type) => {
            return Err(ApiError::validation(format!(
                "The task type {task_type:?} is not known. Send one of: {}.",
                TASK_TYPES.join(", ")
            ))
            .with_details(serde_json::json!({
                "field": "task_type",
                "value": task_type,
                "allowed": TASK_TYPES,
            })));
        }
        (other, Some(_)) if other != "task" => {
            return Err(ApiError::validation(format!(
                "Only a task template has a task type. This template has the item type \
                 {other:?}: send no task_type."
            ))
            .with_details(serde_json::json!({ "field": "task_type" })));
        }
        _ => {}
    }
    if item_type == "document" {
        return Ok(());
    }
    use kairos_db::schema::templates;
    let mut query = templates::table
        .filter(templates::item_type.eq(item_type))
        .into_boxed();
    query = match task_type {
        Some(task_type) => query.filter(templates::task_type.eq(task_type)),
        None => query.filter(templates::task_type.is_null()),
    };
    let existing: Option<String> = query
        .select(templates::slug)
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?;
    if let Some(slug) = existing {
        let kind = task_type.map_or_else(|| item_type.to_string(), |t| format!("task type {t}"));
        return Err(ApiError::validation(format!(
            "The organization has a template for the {kind}: {slug:?}. Each type has one \
             template. Change that template, or delete it first."
        ))
        .with_details(serde_json::json!({
            "field": "item_type",
            "existing": slug,
        })));
    }
    Ok(())
}

/// Map the unique violation a template write can hit (`slug` UNIQUE, and
/// one template for each fixed type) to 422; everything else is internal.
fn map_write_error(e: DieselError) -> ApiError {
    match e {
        DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, info) => {
            ApiError::validation(format!(
                "The template is in conflict with a template that exists: {}.",
                info.message()
            ))
            .with_details(serde_json::json!({ "field": "slug" }))
        }
        e => ApiError::internal(e),
    }
}

/// List templates (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/templates",
    tag = "templates",
    params(dto_base::Pagination),
    responses(
        (status = 200, description = "Page of templates", body = dto_base::ListEnvelope<dto::Template>),
    ),
)]
pub(crate) async fn list_templates(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(pagination): ApiQuery<dto_base::Pagination>,
) -> Result<Json<dto_base::ListEnvelope<dto::Template>>, ApiError> {
    let (limit, offset) = clamp_pagination(&pagination);
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::templates;
            let total: i64 = templates::table
                .count()
                .get_result(conn)
                .map_err(ApiError::internal)?;
            let rows: Vec<Template> = templates::table
                .order(templates::slug.asc())
                .limit(limit)
                .offset(offset)
                .select(Template::as_select())
                .load(conn)
                .map_err(ApiError::internal)?;
            Ok(dto_base::ListEnvelope {
                items: rows.into_iter().map(IntoDto::into_dto).collect(),
                total,
                limit,
                offset,
            })
        })
        .await?;
    Ok(Json(envelope))
}

/// Get one template: content plus its associated metadata definitions
/// with defaults/required flags (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/templates/{id}",
    tag = "templates",
    params(("id" = String, Path, description = "The slug or the id (UUID) of the template")),
    responses(
        (status = 200, description = "The template with its metadata fields", body = dto::TemplateDetail),
        (status = 404, description = "Unknown slug or id", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn get_template(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
) -> Result<Json<dto::TemplateDetail>, ApiError> {
    let template = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let id = template_by_ref(conn, &id)?;
            let template = load(conn, id)?;
            detail(conn, template)
        })
        .await?;
    Ok(Json(template))
}

/// Create a template (org admin only, A-0006). Metadata entries reference
/// existing definitions by slug; defaults are validated against the
/// definition's type (A-0003).
#[utoipa::path(
    post,
    path = "/api/templates",
    tag = "templates",
    request_body = dto::CreateTemplateRequest,
    responses(
        (status = 201, description = "Created", body = dto::TemplateDetail),
        (status = 403, description = "Caller is not an org admin", body = dto_base::ErrorEnvelope),
        (status = 422, description = "Unknown definition slug, invalid default, duplicate slug, or an unknown section type or bad heading", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn create_template(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiJson(body): ApiJson<dto::CreateTemplateRequest>,
) -> Result<(StatusCode, Json<dto::TemplateDetail>), ApiError> {
    require_org_admin(&tenant)?;
    let created = state
        .blocking
        .run(&tenant.slug, move |conn| create_template_in(conn, &body))
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// The ONE implementation of `POST /api/templates`
/// and of the MCP tool `save_template` (KAIROS-T-0443).
/// The caller checks that the person is an organization admin.
pub(crate) fn create_template_in(
    conn: &mut PgConnection,
    body: &dto::CreateTemplateRequest,
) -> Result<dto::TemplateDetail, ApiError> {
    use kairos_db::schema::templates;
    check_type(conn, &body.item_type, body.task_type.as_deref())?;
    let entries = resolve_entries(conn, &body.metadata)?;
    let sections = resolve_sections(&body.sections)?;
    crate::api::org::note_loose_slug("template", &body.slug);
    let created = conn
        .transaction::<Template, DieselError, _>(|conn| {
            let created: Template = diesel::insert_into(templates::table)
                .values(NewTemplate {
                    name: body.name.clone(),
                    slug: body.slug.clone(),
                    content: body.content.clone(),
                    is_system_default: false,
                    item_type: body.item_type.clone(),
                    task_type: body.task_type.clone(),
                    use_when: body.use_when.clone(),
                })
                .returning(Template::as_returning())
                .get_result(conn)?;
            replace_associations(conn, created.id, &entries)?;
            replace_sections(conn, created.id, &sections)?;
            Ok(created)
        })
        .map_err(map_write_error)?;
    detail(conn, created)
}

/// Update a template (org admin only): omitted fields are unchanged;
/// `metadata` replaces the full association list. Existing documents are
/// unaffected (A-0003: no ongoing relationship after stamping).
///
/// A body with no field is a 422 `VALIDATION`. A body whose values are
/// equal to the stored values writes nothing and makes no activity entry.
/// A real change makes an activity entry (KAIROS-T-0268).
#[utoipa::path(
    patch,
    path = "/api/templates/{id}",
    tag = "templates",
    params(("id" = String, Path, description = "The slug or the id (UUID) of the template")),
    request_body = dto::UpdateTemplateRequest,
    responses(
        (status = 200, description = "Updated", body = dto::TemplateDetail),
        (status = 403, description = "Caller is not an org admin", body = dto_base::ErrorEnvelope),
        (status = 404, description = "Unknown slug or id", body = dto_base::ErrorEnvelope),
        (status = 422, description = "No field to change, unknown definition slug, invalid default, duplicate slug, or an unknown section type or bad heading", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_template(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateTemplateRequest>,
) -> Result<Json<dto::TemplateDetail>, ApiError> {
    require_org_admin(&tenant)?;
    let user = auth.user_id;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let id = template_by_ref(conn, &id)?;
            update_template_in(conn, user, id, &body)
        })
        .await?;
    Ok(Json(updated))
}

/// The ONE implementation of `PATCH /api/templates/{id}`
/// and of the MCP tool `save_template` (KAIROS-T-0443).
/// The caller checks that the person is an organization admin.
pub(crate) fn update_template_in(
    conn: &mut PgConnection,
    user: Uuid,
    id: Uuid,
    body: &dto::UpdateTemplateRequest,
) -> Result<dto::TemplateDetail, ApiError> {
    if body.name.is_none()
        && body.slug.is_none()
        && body.content.is_none()
        && body.use_when.is_none()
        && body.metadata.is_none()
        && body.sections.is_none()
    {
        return Err(ApiError::validation(
            "The request has no field to change. Send one or more of name, slug, content, \
             use_when, metadata and sections.",
        )
        .with_details(serde_json::json!({
            "field": "name",
            "fields": ["name", "slug", "content", "use_when", "metadata", "sections"],
        })));
    }
    use kairos_db::schema::templates;
    let current = load(conn, id)?;
    let entries = body
        .metadata
        .as_deref()
        .map(|metadata| resolve_entries(conn, metadata))
        .transpose()?;
    // KAIROS-T-0268: only a value that is different from the stored
    // value goes to the write. The list of the metadata is a change
    // only when the set of the entries is different.
    let entries = match entries {
        Some(entries) if same_entries(&entries, &stored_entries(conn, id)?) => None,
        entries => entries,
    };
    // KAIROS-T-0729: the order of the sections is a value, so the list is
    // a change when it is different in any way.
    let sections = body.sections.as_deref().map(resolve_sections).transpose()?;
    let sections = match sections {
        Some(sections) if sections == stored_sections(conn, id)? => None,
        sections => sections,
    };
    let changes = TemplateChangeset {
        name: body.name.clone().filter(|name| *name != current.name),
        slug: body.slug.clone().filter(|slug| *slug != current.slug),
        content: body.content.clone().filter(|text| *text != current.content),
        is_system_default: None,
        updated_at: Some(chrono::Utc::now()),
        use_when: body
            .use_when
            .clone()
            .filter(|text| *text != current.use_when),
    };
    if changes.name.is_none()
        && changes.slug.is_none()
        && changes.content.is_none()
        && changes.use_when.is_none()
        && entries.is_none()
        && sections.is_none()
    {
        return detail(conn, current);
    }
    // Only a new slug: a template with an old one that breaks the rule can
    // change its other fields with no warning.
    if let Some(slug) = &changes.slug {
        crate::api::org::note_loose_slug("template", slug);
    }
    let updated = conn
        .transaction::<Template, DieselError, _>(|conn| {
            let updated: Template = diesel::update(templates::table.filter(templates::id.eq(id)))
                .set(changes)
                .returning(Template::as_returning())
                .get_result(conn)?;
            if let Some(entries) = &entries {
                replace_associations(conn, id, entries)?;
            }
            if let Some(sections) = &sections {
                replace_sections(conn, id, sections)?;
            }
            super::log_meta_activity(
                conn,
                user,
                "template",
                id,
                format!("template_settings:{}", updated.slug),
            )?;
            Ok(updated)
        })
        .map_err(map_write_error)?;
    detail(conn, updated)
}

/// Delete a template (org admin only). Hard delete: associations cascade
/// and existing documents keep their content (`documents.template_id` is
/// set NULL by the DDL).
#[utoipa::path(
    delete,
    path = "/api/templates/{id}",
    tag = "templates",
    params(("id" = String, Path, description = "The slug or the id (UUID) of the template")),
    responses(
        (status = 200, description = "Deleted", body = dto::DeletedResponse),
        (status = 403, description = "Caller is not an org admin", body = dto_base::ErrorEnvelope),
        (status = 404, description = "Unknown slug or id", body = dto_base::ErrorEnvelope),
    ),
)]
pub(crate) async fn delete_template(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
) -> Result<Json<dto::DeletedResponse>, ApiError> {
    require_org_admin(&tenant)?;
    let deleted = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let id = template_by_ref(conn, &id)?;
            delete_template_in(conn, id)
        })
        .await?;
    Ok(Json(deleted))
}

/// The ONE implementation of `DELETE /api/templates/{id}`
/// and of the MCP tool `delete_template` (KAIROS-T-0443).
/// The caller checks that the person is an organization admin.
pub(crate) fn delete_template_in(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<dto::DeletedResponse, ApiError> {
    use kairos_db::schema::templates;
    load(conn, id)?;
    diesel::delete(templates::table.filter(templates::id.eq(id)))
        .execute(conn)
        .map_err(ApiError::internal)?;
    Ok(dto::DeletedResponse { id: id.to_string() })
}
