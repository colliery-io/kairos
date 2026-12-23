//! `/api/strategies` (KAIROS-S-0005) — the reference implementation of the
//! T-0018 handler pattern; see [`super`] for the shared conventions.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use kairos_client::types as dto;
use kairos_core::short_code::ItemType;
use kairos_db::models::items::Strategy;
use kairos_db::{boards, items};
use serde_json::json;

use super::convert::IntoDto;
use super::{
    Liveness, board_id_by_ref, clamp_list, map_board_error, map_item_error, parse_opt_uuid,
    parse_uuid, require_capability, require_item_edit,
};
use crate::app::AppState;
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

/// The A-0006 manage capability for this family.
const MANAGE: &str = "manage_strategies";

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/strategies",
            get(list_strategies).post(create_strategy),
        )
        .route(
            "/api/strategies/{short_code}",
            get(get_strategy)
                .patch(update_strategy)
                .delete(delete_strategy),
        )
        .route(
            "/api/strategies/{short_code}/transition",
            post(transition_strategy),
        )
}

/// Load the live strategy with this short code, or 404.
fn load(
    conn: &mut PgConnection,
    short_code: &str,
    liveness: Liveness,
) -> Result<Strategy, ApiError> {
    use kairos_db::schema::strategies::dsl;
    let mut query = dsl::strategies
        .filter(dsl::short_code.eq(short_code))
        .into_boxed();
    if liveness == Liveness::LiveOnly {
        query = query.filter(dsl::deleted_at.is_null());
    }
    let found = query
        .select(Strategy::as_select())
        .first(conn)
        .optional()
        .map_err(ApiError::internal)?;
    // COLLIERY-T-3100: a read follows a retired code; a write is refused.
    super::found_or_follow_retired(conn, found, "strategy", short_code, liveness, load)
}

/// List strategies (open tenant-wide, S-0005 list envelope).
///
/// `?include_deleted=true` widens the listing to archived work, each row
/// marked with `archived_at` (KAIROS-A-0020 rule 2). Default false: rule 3
/// is that a listing nobody asked hides put-away work.
#[utoipa::path(
    get,
    path = "/api/strategies",
    tag = "strategies",
    params(dto::ListQuery),
    responses(
        (status = 200, description = "Page of strategies", body = dto::ListEnvelope<dto::Strategy>),
        (status = 401, description = "Missing/invalid token", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn list_strategies(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<dto::ListQuery>,
) -> Result<Json<dto::ListEnvelope<dto::Strategy>>, ApiError> {
    let (limit, offset, liveness) = clamp_list(&query);
    let envelope = state
        .blocking
        .run(&tenant.slug, move |conn| {
            use kairos_db::schema::strategies::dsl;
            // ONE predicate, applied to both the count and the page
            // (KAIROS-T-0159): the two can never disagree.
            let visible = || {
                let mut query = dsl::strategies.into_boxed();
                if liveness == Liveness::LiveOnly {
                    query = query.filter(dsl::deleted_at.is_null());
                }
                query
            };
            let total: i64 = visible()
                .count()
                .get_result(conn)
                .map_err(ApiError::internal)?;
            let rows: Vec<Strategy> = visible()
                .order(dsl::short_code.asc())
                .limit(limit)
                .offset(offset)
                .select(Strategy::as_select())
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

/// Get one strategy by short code (open tenant-wide).
#[utoipa::path(
    get,
    path = "/api/strategies/{short_code}",
    tag = "strategies",
    params(("short_code" = String, Path, description = "Strategy short code")),
    responses(
        (status = 200, description = "The strategy", body = dto::Strategy),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn get_strategy(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
) -> Result<Json<dto::Strategy>, ApiError> {
    let strategy = state
        .blocking
        .run(&tenant.slug, move |conn| {
            let item = load(conn, &short_code, Liveness::IncludeArchived)?.into_dto();
            let mut item = crate::owners::attach_owner(conn, item)?;
            item.notes = crate::api::item_notes(conn, &item.id)?;
            Ok(item)
        })
        .await?;
    Ok(Json(strategy))
}

/// Create a strategy (requires `manage_strategies` on the target board).
#[utoipa::path(
    post,
    path = "/api/strategies",
    tag = "strategies",
    params(("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::CreateStrategyRequest,
    responses(
        (status = 201, description = "Created", body = dto::Strategy),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 422, description = "Unknown board/column", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn create_strategy(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::CreateStrategyRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Strategy>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    // KAIROS-T-0150: `board_id` takes a slug or a UUID, so resolution needs a
    // connection and moves inside the closure.
    let column_id = parse_opt_uuid(body.column_id.as_deref(), "column_id")?;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let created = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::CREATED, |conn| {
                let board_id = board_id_by_ref(conn, &body.board_id)?;
                require_capability(conn, &slug, Some(board_id), user, MANAGE)?;
                // KAIROS-T-0793 (KAIROS-A-0088): content on a create is deprecated.
                if !body.content.trim().is_empty() {
                    crate::claims::note_content_on_create();
                }
                // KAIROS-A-0090: a strategy has no hypothesis. The argument
                // works until 0.29.0, with a warning.
                if body
                    .hypothesis
                    .as_deref()
                    .is_some_and(|h| !h.trim().is_empty())
                {
                    crate::claims::note_hypothesis_on_create();
                }
                let created = items::create_strategy(
                    conn,
                    items::CreateStrategy {
                        board_id,
                        column_id,
                        title: &body.title,
                        content: &body.content,
                        hypothesis: body.hypothesis.as_deref(),
                    },
                    user,
                )
                .map_err(map_item_error)?;
                Ok(created.into_dto())
            })
        })
        .await?;
    Ok(created)
}

/// Update strategy content (KAIROS-A-0004 optimistic concurrency).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// strategy, holds `manage_strategies` on its board, or is an organization admin.
#[utoipa::path(
    patch,
    path = "/api/strategies/{short_code}",
    tag = "strategies",
    params(("short_code" = String, Path, description = "Strategy short code")),
    request_body = dto::UpdateContentRequest,
    responses(
        (status = 200, description = "Updated (new version)", body = dto::Strategy),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "Stale version; details.current carries the current entity", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn update_strategy(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    ApiJson(body): ApiJson<dto::UpdateContentRequest>,
) -> Result<Json<dto::Strategy>, ApiError> {
    let user = auth.user_id;
    let role = tenant.role;
    let updated = state
        .blocking
        .run(&tenant.slug, move |conn| {
            // KAIROS-T-0635: the rights need no content.
            let (strategy_id, _) = crate::api::meta::resolve_family_item(
                conn,
                "strategies",
                &short_code,
                Liveness::LiveOnly,
            )?;
            require_item_edit(conn, role, user, strategy_id, ItemType::Strategy)?;
            let update = items::ContentUpdate {
                new_title: body.title.as_deref(),
                new_content: &body.content,
                expected_version: body.version,
            };
            match items::update_item_content(conn, ItemType::Strategy, strategy_id, update, user) {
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

/// Soft-delete a strategy, cascading to its `parent` descendants
/// (KAIROS-A-0001).
///
/// The edit rule applies (COLLIERY-T-0228). The caller created the
/// strategy, holds `manage_strategies` on its board, or is an organization admin.
///
/// The cascade applies the same rule to each descendant
/// (COLLIERY-T-0234). It archives a descendant that the caller can edit.
/// It stops at a descendant that the caller cannot edit, and archives
/// nothing below it. `not_reached` names each descendant that stays.
#[utoipa::path(
    delete,
    path = "/api/strategies/{short_code}",
    tag = "strategies",
    params(("short_code" = String, Path, description = "Strategy short code")),
    responses(
        (status = 200, description = "Soft-deleted; notes the cascade", body = dto::DeleteResponse),
        (status = 403, description = "Refused by the edit rule: the caller did not create the item and lacks the capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn delete_strategy(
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
            let strategy = load(conn, &short_code, Liveness::LiveOnly)?;
            // The edit rule for the strategy, and then for each descendant
            // (COLLIERY-T-0234): `archive_item` does the two.
            let outcome = super::cascade::archive_item(
                conn,
                &slug,
                role,
                user,
                strategy.id,
                ItemType::Strategy,
            )?;
            Ok(super::cascade::delete_response(outcome))
        })
        .await?;
    Ok(Json(outcome))
}

/// Move a strategy to another column (requires `transition_items` on the
/// strategy's board; the move must exist in the board's transition graph).
/// The creator of the strategy gets no right here (COLLIERY-T-0228).
#[utoipa::path(
    post,
    path = "/api/strategies/{short_code}/transition",
    tag = "strategies",
    params(("short_code" = String, Path, description = "Strategy short code"), ("Idempotency-Key" = Option<String>, Header, description = crate::api::idempotency::HEADER_DOC)),
    request_body = dto::TransitionRequest,
    responses(
        (status = 200, description = "Transitioned (new column)", body = dto::Strategy),
        (status = 403, description = "Missing capability", body = dto::ErrorEnvelope),
        (status = 404, description = "Unknown short code", body = dto::ErrorEnvelope),
        (status = 409, description = "REQUEST_KEY_REUSED: the Idempotency-Key was used for a different request", body = dto::ErrorEnvelope),
        (status = 422, description = "Invalid transition; details.allowed_targets lists valid moves", body = dto::ErrorEnvelope),
    ),
)]
pub(crate) async fn transition_strategy(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(short_code): Path<String>,
    idempotency: crate::api::idempotency::IdempotencyKey,
    ApiJson(body): ApiJson<dto::TransitionRequest>,
) -> Result<crate::api::idempotency::Answer<dto::Strategy>, ApiError> {
    let keyed = idempotency.bind(&body)?;
    let to_column_id = parse_uuid(&body.to_column_id, "to_column_id")?;
    let user = auth.user_id;
    let slug = tenant.slug.clone();
    let transitioned = state
        .blocking
        .run(&tenant.slug, move |conn| {
            crate::api::idempotency::run(conn, keyed, StatusCode::OK, |conn| {
                let strategy = load(conn, &short_code, Liveness::LiveOnly)?;
                // NOT an edit (COLLIERY-T-0228): creation grants no right here.
                // The creator of an item needs this capability as all others do,
                // because a team controls its own plan (COLLIERY-T-0218).
                require_capability(
                    conn,
                    &slug,
                    Some(strategy.board_id),
                    user,
                    "transition_items",
                )?;
                boards::transition_strategy(conn, strategy.id, to_column_id, user)
                    .map_err(map_board_error)?;
                crate::claims::note_wip(conn, to_column_id, &short_code)?;
                let item = load(conn, &short_code, Liveness::LiveOnly)?.into_dto();
                crate::owners::attach_owner(conn, item)
            })
        })
        .await?;
    Ok(transitioned)
}
