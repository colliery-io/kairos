//! Kairos as the OAuth authorization server of `/mcp` (#459).
//!
//! Off by default (`KAIROS_MCP_OAUTH`). An MCP client registers itself at the
//! authorization server before the browser flow. Google and some other
//! issuers have no dynamic client registration, and their access tokens are
//! opaque, so an MCP client cannot log in there. With the setting on, the
//! client registers at Kairos and gets a token of Kairos. The sign-in of the
//! person stays with the issuer, or with a local account.
//!
//! - [`site`]: the issuer and the resource of one organization.
//! - [`redirect`]: the redirect URIs that a client can have.
//! - [`register`]: `POST /oauth/register` (RFC 7591).
//! - [`authorize`]: the steps in the browser, from `/oauth/authorize` to the
//!   code.
//! - [`token`]: `POST /oauth/token` and `POST /oauth/revoke` (RFC 7009).
//! - [`bearer`]: the access token on `/mcp`.
//! - [`logins`][]: `/api/me/mcp-logins`.
//!
//! The rows and the lifetimes are in [`kairos_db::oauth`].

pub mod authorize;
pub mod bearer;
pub mod logins;
mod pages;
pub mod redirect;
pub mod register;
pub mod secret;
pub mod site;
pub mod token;

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Extension, Request, State};
use axum::http::header::{CACHE_CONTROL, PRAGMA};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::app::AppState;
use crate::error::ApiError;
use site::Site;

/// The one scope: what the person can do over MCP.
pub const SCOPE: &str = "mcp";

/// The largest body of a request to `/oauth`.
const MAX_BODY: usize = 64 * 1024;

/// The routes of the authorization server. Empty when the setting is off.
pub fn router(state: &AppState) -> Router<AppState> {
    if !state.config.mcp_oauth {
        return Router::new();
    }
    let mut oauth = Router::new()
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/oauth/register", post(register::register))
        .route("/oauth/authorize", get(authorize::authorize))
        .route("/oauth/callback", get(authorize::callback))
        .route(
            "/oauth/consent",
            get(authorize::consent).post(authorize::answer),
        )
        .route("/oauth/token", post(token::token))
        .route("/oauth/revoke", post(token::revoke));
    if state.config.local_auth {
        oauth = oauth.route("/oauth/login", post(authorize::login));
    }
    oauth
        .layer(Extension(Arc::new(crate::web::WebAuth::of(state))))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn(no_store))
        .merge(logins::router(state))
}

/// No cache keeps an answer: it has a token, a code or a one-time form.
async fn no_store(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// An error of OAuth: `{"error", "error_description"}`.
fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    (
        status,
        Json(json!({ "error": error, "error_description": description })),
    )
        .into_response()
}

/// The site of a request to a JSON endpoint, or the 404 of a host with no
/// organization.
fn site_of(state: &AppState, headers: &HeaderMap) -> Result<Site, Box<Response>> {
    Site::of(&state.config, headers).ok_or_else(|| {
        ApiError::tenant_not_found(
            "The host of the request names no organization. Use the host of your organization.",
        )
        .into_response()
        .into()
    })
}

/// The metadata of the authorization server (RFC 8414).
async fn metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, Response> {
    let site = site_of(&state, &headers).map_err(|refused| *refused)?;
    Ok(Json(json!({
        "issuer": site.issuer,
        "authorization_endpoint": site.url("/oauth/authorize"),
        "token_endpoint": site.url("/oauth/token"),
        "registration_endpoint": site.url("/oauth/register"),
        "revocation_endpoint": site.url("/oauth/revoke"),
        "scopes_supported": [SCOPE],
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "authorization_response_iss_parameter_supported": true,
    })))
}
