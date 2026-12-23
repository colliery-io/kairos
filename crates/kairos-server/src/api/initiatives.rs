//! `/api/initiatives` (KAIROS-S-0005) — see [`super`] for the shared
//! T-0018 handler pattern.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_client::types as dto;
use kairos_core::short_code::ItemType;
use kairos_db::models::enums::{BucketType, Complexity};
use kairos_db::models::items::Initiative;
use kairos_db::{boards, items};
use serde_json::json;

use super::convert::IntoDto;
use super::{
    Liveness, board_id_by_ref, clamp_list, map_board_error, map_item_error, parse_enum,
    parse_opt_uuid, parse_uuid, require_capability, require_item_edit,
};
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

/// The A-0006 manage capability for this family.
const MANAGE: &str = "manage_initiatives";

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/initiatives",
            get(list_initiatives).post(create_initiative),
        )
        .route(
            "/api/initiatives/{short_code}",
            get(get_initiative)
                .patch(update_initiative)
                .delete(delete_initiative),
        )
        .route(
            "/api/initiatives/{short_code}/transition",
            post(transition_initiative),
        )
        .route(
            "/api/initiatives/{short_code}/complexity",
            put(set_complexity),
        )
        .route(
            "/api/initiatives/{short_code}/back",
            get(plan_move_back).post(move_back),
        )
}

/// The plan of a move back as the wire shape, with display names.
fn plan_dto(
    conn: &mut PgConnection,
    plan: &boards::InitiativeBackPlan,
) -> Result<dto::InitiativeMoveBack, ApiError> {
    let ids: Vec<uuid::Uuid> = plan.tasks.iter().filter_map(|t| t.claimant).collect();
    let names = kairos_db::task_claims::display_names(conn, &ids).map_err(ApiError::internal)?;
    Ok(dto::InitiativeMoveBack {
        short_code: plan.short_code.clone(),
        from_column: plan.from_column.clone(),
        to_column: plan.to_column.clone(),
        tasks: plan
            .tasks
            .iter()
            .map(|t| dto::MoveBackTask {
                short_code: t.short_code.clone(),
                title: t.title.clone(),
                from_column: t.from_column.clone(),
                to_column: t.to_column.clone(),
                claimant: t
                    .claimant
                    .map(|id| names.get(&id).cloned().unwrap_or_else(|| id.to_string())),
            })
            .collect(),
    })
}

/// The plan of a move back of the initiative (KAIROS-T-0775). It writes
/// nothing. It gives the column before, and the Todo and Active tasks that
/// go to Backlog, each with its claimant. The web shows it before the move.
///
/// The rule of the move applies. It needs `transition_items` on the board.
/// Only the owner or a board manager (`configure_boards`) reads it.
#[utoipa::path(
    get,
    path = "/api/initiatives/{short_code}/back",
    tag = "initiatives",
    params(("short_code" = String, Path, description = "Initiative short code")),
    responses(
        (status = 200, description = "The plan of the move back", body = dto::InitiativeMoveBack),
        (status = 403, description = "Missing capability, or OWNED (a different person owns it, and the caller is not a board manager)", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "DONE_ITEM_BACK or NO_COLUMN_BACK", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn plan_move_back(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::InitiativeMoveBack>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let plan = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let initiative = load(conn, &short_code, Liveness::LiveOnly)?;
            let plan = crate::move_back::initiative_plan(
                conn,
                &slug,
                initiative.id,
                initiative.board_id,
                user,
            )?;
            plan_dto(conn, &plan)
        })
        .await?;
    Ok(Json(plan))
}

/// Move an initiative back one column (KAIROS-T-0775). Its Todo and Active
/// tasks go to Backlog, and their claims end. Blocked, completed and
/// cancelled tasks stay. The move happens at once, in one transaction. The
/// claimants, the owner and the watchers get a `moved_back` notification.
/// No body.
///
/// Requires `transition_items` on the board. Only the owner moves an owned
/// initiative back. A board manager (`configure_boards`) can move back the
/// initiative of a different person.
#[utoipa::path(
    post,
    path = "/api/initiatives/{short_code}/back",
    tag = "initiatives",
    params(("short_code" = String, Path, description = "Initiative short code")),
    responses(
        (status = 200, description = "Moved back: what moved", body = dto::InitiativeMoveBack),
        (status = 403, description = "Missing capability, or OWNED (a different person owns it, and the caller is not a board manager)", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "DONE_ITEM_BACK, NO_COLUMN_BACK, or OWNER_REQUIRED (back into Active with no owner)", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn move_back(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::InitiativeMoveBack>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let plan = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let initiative = load(conn, &short_code, Liveness::LiveOnly)?;
            let plan = crate::move_back::move_initiative_back(
                conn,
                &slug,
                initiative.id,
                initiative.board_id,
                user,
            )?;
            plan_dto(conn, &plan)
        })
        .await?;
    Ok(Json(plan))
}

/// Load the live initiative with this short code, or 404.
fn load(
    conn: &mut PgConnection,
    short_code: &str,
    liveness: Liveness,
) -> Result<Initiative, ApiError> {
    use kairos_db::schema::initiatives::dsl;
    let mut query = dsl::initiatives
        .filter(dsl::short_code.eq(short_code))
        .into_boxed();
    if liveness == Liveness::LiveOnly {
        query = query.filter(dsl::deleted_at.is_null());
    }
    let found = query
        .select(Initiative::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?;
    // COLLIERY-T-3100: a read follows a retired code; a write is refused.
    super::found_or_follow_retired(conn, found, "initiative", short_code, liveness, load)
}

/// List initiatives (open tenant-wide, S-0005 list envelope).
///
/// `?include_deleted=true` widens the listing to archived work, each row
/// marked with `archived_at` (KAIROS-A-0020 rule 2). Default false: rule 3
/// is that a listing nobody asked hides put-away work.
#[utoipa::path(
    get,
    path = "/api/initiatives",
    tag = "initiatives",
    params(dto::ListQuery),
    responses(
        (status = 200, description = "Page of initiatives", body = dto::ListEnvelope<dto::Initiative>),
        (status = 401, description = "Missing/invalid token", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_initiatives(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<dto::ListQuery>,
) -> Result<Json<dto::ListEnvelope<dto::Initiative>>, ApiError> {
    let (limit, offset, liveness) = clamp_list(&query);
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::initiatives::dsl;
            // ONE predicate, applied to both the count and the page
            // (KAIROS-T-0159): the two can never disagree.
            let visible = || {
                let mut query = dsl::initiatives.into_boxed();
                if liveness == Liveness::LiveOnly {
                    query = query.filter(dsl::deleted_at.is_null());
                }
                query
            };
            let total: i64 = visible()
                .count()
                .get_result(conn)
                .map_err(ApiError::internal)?;
            let rows: Vec<Initiative> = visible()
                .order(dsl::short_code.asc())
                .limit(limit)
                .offset(offset)
                .select(Initiative::as_select())
                .load(conn)
                .map_err(ApiError::internal)?;
            Ok(dto::ListEnvelope {
                items: {
                    // KAIROS-T-0411: the owner of each item, two queries.
                    let mut items: Vec<_> = rows.into_iter().map(IntoDto::into_dto).collect();
                    crate::owners::attach_owners(conn, &mut items)?;
                    items
                },
                total,
                limit,
                offset,
            })
        })
        .await?;
    Ok(Json(envelope))
}

/// Get one initiative by short code (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/initiatives/{short_code}",
    tag = "initiatives",
    params(("short_code" = String, Path, description = "Initiative short code")),
    responses(
        (status = 200, description = "The initiative", body = dto::Initiative),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn get_initiative(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Initiative>, ApiError> {
    let initiative = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let item = load(conn, &short_code, Liveness::IncludeArchived)?.into_dto();
            let mut item = crate::owners::attach_owner(conn, item)?;
            item.notes = crate::api::item_notes(conn, &item.id)?;
            Ok(item)
        })
        .await?;
    Ok(Json(initiative))
}

/// Create an initiative (requires `manage_initiatives` on the target
/// board). `bucket_type` set marks it as a bucket (`is_bucket` derived).
///
/// `parent` (KAIROS-T-0572) is the short code of the parent strategy.
/// Kairos writes the initiative and the edge in one transaction: a refused
/// parent leaves no initiative.
#[utoipa::path(
    post,
    path = "/api/initiatives",
    tag = "initiatives",
    params(("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::CreateInitiativeRequest,
    responses(
        (status = 201, description = "Created", body = dto::Initiative),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 422, description = "Unknown board/column/parent, a column that is not the entry column of the board, a parent that is not a strategy, or bad enum value", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn create_initiative(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::CreateInitiativeRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Initiative>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    // KAIROS-T-0150: slug or UUID; resolved in the closure below.
    let column_id = parse_opt_uuid(body.column_id.as_deref(), "column_id")?;
    let complexity = body
        .complexity
        .as_deref()
        .map(|v| parse_enum(v, "complexity", Complexity::ALL))
        .transpose()?;
    let bucket_type = body
        .bucket_type
        .as_deref()
        .map(|v| parse_enum(v, "bucket_type", BucketType::ALL))
        .transpose()?;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let role = tenant.role;
    let created = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::CREATED, |conn| {
                let board_id = board_id_by_ref(conn, &body.board_id)?;
                require_capability(conn, &slug, Some(board_id), user, MANAGE)?;
                // KAIROS-T-0643 (Dylan, 2026-10-17): an initiative starts in the
                // entry column of its board (Discovery). It reaches each other
                // column by a move, so the board rules apply.
                if let Some(column_id) = column_id {
                    let entry = kairos_db::boards::entry_column(conn, board_id)
                        .map_err(ApiError::internal)?;
                    if entry != Some(column_id) {
                        return Err(ApiError::validation(
                            "An initiative starts in the entry column of its board (Discovery). \
                         Leave out column_id, or send the entry column. Then move the \
                         initiative with a transition.",
                        )
                        .with_details(json!({ "field": "column_id" })));
                    }
                }
                // KAIROS-T-0572: the parent is checked before the first write.
                let parent = body
                    .parent
                    .as_deref()
                    .map(|code| {
                        super::meta::relationships::parent_for_create(
                            conn,
                            code,
                            ItemType::Initiative,
                        )
                    })
                    .transpose()?;
                // The initiative and its parent edge are one transaction: a
                // refused edge leaves no initiative (COLLIERY-T-0227).
                super::atomically(conn, |conn| {
                    // KAIROS-T-0794 (KAIROS-A-0088): content on a create is refused.
                    if !body.content.trim().is_empty() {
                        return Err(crate::claims::content_on_create_refused(false));
                    }
                    let created = items::create_initiative(
                        conn,
                        items::CreateInitiative {
                            board_id,
                            column_id,
                            title: &body.title,
                            content: &body.content,
                            complexity,
                            bucket_type,
                        },
                        user,
                    )
                    .map_err(map_item_error)?;
                    if let Some(parent) = &parent {
                        super::meta::relationships::link_created_parent(
                            conn,
                            role,
                            user,
                            parent,
                            (created.id, ItemType::Initiative),
                        )?;
                    }
                    Ok(created.into_dto())
                })
            })
        })
        .await?;
    Ok(created)
}

/// Update initiative content (KAIROS-A-0004 optimistic concurrency).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// initiative, holds `manage_initiatives` on its board, or is an organization admin.
#[utoipa::path(
    patch,
    path = "/api/initiatives/{short_code}",
    tag = "initiatives",
    params(("short_code" = String, Path, description = "Initiative short code")),
    request_body = dto::UpdateContentRequest,
    responses(
        (status = 200, description = "Updated (new version)", body = dto::Initiative),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "Stale version; details.current carries the current entity", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_initiative(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateContentRequest>,
) -> Result<Json<dto::Initiative>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            // KAIROS-T-0635: the rights need no content.
            let (initiative_id, _) = crate::api::meta::resolve_family_item(
                conn,
                "initiatives",
                &short_code,
                Liveness::LiveOnly,
            )?;
            require_item_edit(conn, role, user, initiative_id, ItemType::Initiative)?;
            let update = items::ContentUpdate {
                new_title: body.title.as_deref(),
                new_content: &body.content,
                expected_version: body.version,
            };
            match items::update_item_content(
                conn,
                ItemType::Initiative,
                initiative_id,
                update,
                user,
            ) {
                Ok(_) => {
                    let item = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
                    crate::owners::attach_owner(conn, item)
                }
                Err(items::ItemError::VersionConflict {
                    expected_version,
                    current_version,
                    ..
                }) => {
                    let current = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
                    Err(ApiError::conflict(format!(
                        "The request has the version {expected_version}, and the current \
                         version is {current_version}. Get the item again, and make the \
                         edit on the current version."
                    ))
                    .with_details(json!({ "current": current })))
                }
                Err(e) => Err(map_item_error(e)),
            }
        })
        .await?;
    Ok(Json(updated))
}

/// Soft-delete an initiative, cascading to its `parent` descendants
/// (KAIROS-A-0001).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// initiative, holds `manage_initiatives` on its board, or is an organization admin.
///
/// The cascade applies the same rule to each descendant
/// (COLLIERY-T-0234). It archives a descendant that the caller can edit.
/// It stops at a descendant that the caller cannot edit, and archives
/// nothing below it. `not_reached` names each descendant that stays.
#[utoipa::path(
    delete,
    path = "/api/initiatives/{short_code}",
    tag = "initiatives",
    params(("short_code" = String, Path, description = "Initiative short code")),
    responses(
        (status = 200, description = "Soft-deleted; notes the cascade", body = dto::DeleteResponse),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn delete_initiative(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::DeleteResponse>, ApiError> {
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let role = tenant.role;
    let outcome = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let initiative = load(conn, &short_code, Liveness::LiveOnly)?;
            // The edit rule for the initiative, and then for each descendant
            // (COLLIERY-T-0234): `archive_item` does the two.
            let outcome = super::cascade::archive_item(
                conn,
                &slug,
                role,
                user,
                initiative.id,
                ItemType::Initiative,
            )?;
            Ok(super::cascade::delete_response(outcome))
        })
        .await?;
    Ok(Json(outcome))
}

/// Move an initiative to another column (requires `transition_items` on
/// the initiative's board). The creator of the initiative gets no right
/// here (COLLIERY-T-0228).
#[utoipa::path(
    post,
    path = "/api/initiatives/{short_code}/transition",
    tag = "initiatives",
    params(("short_code" = String, Path, description = "Initiative short code"), ("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::TransitionRequest,
    responses(
        (status = 200, description = "Transitioned (new column)", body = dto::Initiative),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 422, description = "Invalid transition; details.allowed_targets lists valid moves", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn transition_initiative(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::TransitionRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Initiative>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    let to_column_id = parse_uuid(&body.to_column_id, "to_column_id")?;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let transitioned = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::OK, |conn| {
                let initiative = load(conn, &short_code, Liveness::LiveOnly)?;
                // NOT an edit (COLLIERY-T-0228): creation grants no right here.
                // The creator of an item needs this capability as all others do,
                // because a team controls its own plan (COLLIERY-T-0218).
                require_capability(
                    conn,
                    &slug,
                    Some(initiative.board_id),
                    user,
                    "transition_items",
                )?;
                boards::transition_initiative(conn, initiative.id, to_column_id, user)
                    .map_err(map_board_error)?;
                crate::claims::note_wip(conn, to_column_id, &short_code)?;
                let item = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
                crate::owners::attach_owner(conn, item)
            })
        })
        .await?;
    Ok(transitioned)
}

/// Set the complexity of an initiative, or clear it with `none`.
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// initiative, or is a member of its board. Or the caller holds
/// `manage_initiatives` on its board, or is an organization admin. The
/// complexity is not content: the change makes no new version and no
/// history row. It writes one activity row and sends `item_updated`.
#[utoipa::path(
    put,
    path = "/api/initiatives/{short_code}/complexity",
    tag = "initiatives",
    params(("short_code" = String, Path, description = "Initiative short code")),
    request_body = dto::SetComplexityRequest,
    responses(
        (status = 200, description = "Complexity set or cleared", body = dto::Initiative),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 422, description = "No complexity sent, or a bad value", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_complexity(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::SetComplexityRequest>,
) -> Result<Json<dto::Initiative>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let (_, updated) = change_complexity(conn, role, user, &short_code, &body.complexity)?;
            crate::owners::attach_owner(conn, updated.into_dto())
        })
        .await?;
    Ok(Json(updated))
}

/// The value of `complexity` that clears it, the same on every surface:
/// REST, MCP, the CLI and the web.
pub(crate) const NO_COMPLEXITY: &str = "none";

/// Set or clear the complexity of the live initiative `short_code`: the
/// ONE write path of `PUT .../complexity` and of MCP `set_complexity`, so
/// the two cannot give different results (the COLLIERY-T-0231 lesson).
/// `none` clears. An empty value is refused: a clear is always asked for by
/// name, never by a value that is missing. The answer is the complexity
/// before the call, and the initiative after it. The same value changes
/// nothing.
pub(crate) fn change_complexity(
    conn: &mut PgConnection,
    role: kairos_db::models::OrgRole,
    user: uuid::Uuid,
    short_code: &str,
    complexity: &str,
) -> Result<(Option<Complexity>, Initiative), ApiError> {
    let complexity = parse_complexity(complexity)?;
    let initiative = load(conn, short_code, Liveness::LiveOnly)?;
    require_item_edit(conn, role, user, initiative.id, ItemType::Initiative)?;
    let before = initiative.complexity;
    let updated = items::set_initiative_complexity(conn, initiative.id, complexity, user)
        .map_err(map_item_error)?;
    Ok((before, updated))
}

/// A size, or `None` for [`NO_COMPLEXITY`]. Anything else is a 422 that
/// names the values.
fn parse_complexity(value: &str) -> Result<Option<Complexity>, ApiError> {
    let value = value.trim();
    if value == NO_COMPLEXITY {
        return Ok(None);
    }
    value.parse::<Complexity>().map(Some).map_err(|_| {
        let sizes: Vec<&str> = Complexity::ALL.iter().map(|c| c.as_str()).collect();
        ApiError::validation(format!(
            "The value {value:?} is not a value of complexity. The values are: {}, \
             or {NO_COMPLEXITY} to clear it.",
            sizes.join(", ")
        ))
        .with_details(json!({ "field": "complexity" }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_complexity_is_a_size_or_none() {
        assert_eq!(parse_complexity("l").unwrap(), Some(Complexity::L));
        assert_eq!(parse_complexity(" xs ").unwrap(), Some(Complexity::Xs));
        assert_eq!(parse_complexity("none").unwrap(), None);
        for refused in ["", "  ", "xxl", "null"] {
            let err = parse_complexity(refused).expect_err(refused);
            assert_eq!(err.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
            assert!(
                err.message.contains("xl") && err.message.contains("none"),
                "{}",
                err.message
            );
        }
    }
}
