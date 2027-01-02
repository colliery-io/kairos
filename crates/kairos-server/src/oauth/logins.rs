//! `/api/me/mcp-logins` (#459): the MCP clients that a person is logged in
//! with, in this organization. Each person sees and ends only their own.

use axum::extract::{Extension, Path, State};
use axum::routing::{delete, get};
use axum::{Json, Router, middleware};
use chrono::Utc;
use serde::Serialize;

use crate::api::parse_uuid;
use crate::app::AppState;
use crate::error::ApiError;
use crate::middleware::auth::{AuthContext, require_auth};
use crate::middleware::tenant::{TenantContext, require_tenant};
use crate::service_accounts::routes::DeletedResponse;

pub(super) fn router(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/api/me/mcp-logins", get(list_mcp_logins))
        .route("/api/me/mcp-logins/{login_id}", delete(end_mcp_login))
        .route_layer(middleware::from_fn(crate::input::refuse_unknown_input))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_tenant,
        ))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth))
}

/// One login of an MCP client.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct McpLogin {
    pub id: String,
    /// The name that the client gave. Kairos does not verify it.
    pub client_name: String,
    pub created_at: String,
    /// The login ends then, and the person logs in again.
    pub expires_at: String,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct McpLoginListResponse {
    pub logins: Vec<McpLogin>,
}

/// List the live logins of the caller's MCP clients, newest first. The route
/// exists only with `KAIROS_MCP_OAUTH`.
#[utoipa::path(
    get,
    path = "/api/me/mcp-logins",
    tag = "me",
    responses((status = 200, description = "The live logins", body = McpLoginListResponse)),
)]
pub(crate) async fn list_mcp_logins(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
) -> Result<Json<McpLoginListResponse>, ApiError> {
    let rows = state
        .blocking
        .run_public(move |conn| {
            kairos_db::oauth::live_grants(conn, tenant.org_id, auth.user_id, Utc::now())
                .map_err(ApiError::internal)
        })
        .await?;
    Ok(Json(McpLoginListResponse {
        logins: rows
            .into_iter()
            .map(|(grant, client_name)| McpLogin {
                id: grant.id.to_string(),
                client_name,
                created_at: grant.created_at.to_rfc3339(),
                expires_at: grant.expires_at.to_rfc3339(),
                last_used_at: grant.last_used_at.map(|at| at.to_rfc3339()),
            })
            .collect(),
    }))
}

/// End one login of the caller. The access token and the refresh token of the
/// client stop.
#[utoipa::path(
    delete,
    path = "/api/me/mcp-logins/{login_id}",
    tag = "me",
    params(("login_id" = String, Path, description = "Login id (UUID)")),
    responses(
        (status = 200, description = "The login ended", body = DeletedResponse),
        (status = 404, description = "The caller has no live login with this id", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn end_mcp_login(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    Path(login_id): Path<String>,
) -> Result<Json<DeletedResponse>, ApiError> {
    let id = parse_uuid(&login_id, "login_id")?;
    state
        .blocking
        .run_public(move |conn| {
            let now = Utc::now();
            let own = kairos_db::oauth::live_grants(conn, tenant.org_id, auth.user_id, now)
                .map_err(ApiError::internal)?
                .iter()
                .any(|(grant, _)| grant.id == id);
            if !own {
                return Err(ApiError::not_found(format!("You have no MCP login {id}."))
                    .with_details(serde_json::json!({ "field": "login_id" })));
            }
            kairos_db::oauth::revoke_grant(conn, id, now).map_err(ApiError::internal)
        })
        .await?;
    state.auth_cache.drop_mcp_login(id);
    Ok(Json(DeletedResponse {
        id: id.to_string(),
        deleted: true,
    }))
}
