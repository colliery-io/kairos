//! The access token of an MCP client on `/mcp` (#459).
//!
//! [`require_mcp_auth`] is the auth layer of `/mcp`. It takes a token with the
//! prefix of an access token, and gives each other bearer to
//! [`crate::middleware::auth::require_auth`], as before. The tenant layer runs
//! next and checks the membership of each request.

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use chrono::Utc;

use super::secret;
use super::site::Site;
use crate::app::AppState;
use crate::auth_cache::CachedMcpToken;
use crate::error::ApiError;
use crate::middleware::auth::{AuthContext, bearer_token, require_auth};

pub(crate) async fn require_mcp_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = bearer_token(&req)
        .ok()
        .filter(|token| state.config.mcp_oauth && secret::is_access_token(token))
        .map(str::to_string);
    let Some(token) = token else {
        return require_auth(State(state), req, next).await;
    };
    let site = Site::of(&state.config, req.headers()).ok_or_else(refused)?;
    let found = find(&state, &token).await?;
    // A token is for one organization and one resource (RFC 8707). The tenant
    // of the request comes from the same host.
    if found.slug != site.slug || found.resource != site.resource() {
        return Err(refused());
    }
    req.extensions_mut().insert(found.auth);
    Ok(next.run(req).await)
}

/// One text for each cause, so the answer says nothing about a token.
fn refused() -> ApiError {
    ApiError::unauthorized(
        "The token of the MCP client is not correct here, or it expired, or its login ended. \
         Log in again.",
    )
}

async fn find(state: &AppState, token: &str) -> Result<CachedMcpToken, ApiError> {
    let hash = secret::hash(token);
    if let Some(cached) = state.auth_cache.mcp_token(&hash) {
        return Ok(cached);
    }
    let key = hash.clone();
    let found = state
        .blocking
        .run_public(move |conn| {
            let now = Utc::now();
            let Some(found) = kairos_db::oauth::find_access_token(conn, &hash, now)
                .map_err(ApiError::internal)?
            else {
                return Err(refused());
            };
            // Best effort, as for a session.
            let _ = kairos_db::oauth::touch_grant(
                conn,
                found.grant.id,
                now - crate::service_accounts::auth::LAST_USED_WINDOW,
                now,
            );
            Ok(CachedMcpToken {
                auth: AuthContext {
                    user_id: found.user.id,
                    external_id: found.user.external_id,
                    email: found.user.email,
                    display_name: found.user.display_name,
                    // The issuer verified nothing on this request.
                    email_verified: false,
                    agent_key: None,
                    key_scope: None,
                },
                grant_id: found.grant.id,
                slug: found.slug,
                resource: found.grant.resource,
                expires_at: found.expires_at,
            })
        })
        .await?;
    state.auth_cache.put_mcp_token(key, found.clone());
    Ok(found)
}
