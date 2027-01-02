//! `POST /oauth/register`: an MCP client registers itself (RFC 7591, #459).
//!
//! Open to each caller, as the RFC has it for such clients. So a client can do
//! nothing but ask a person for a login, its name is shown as not verified,
//! and the registrations have a limit. Kairos ignores the logo and each other
//! URL of a client, and never fetches one.

use std::net::IpAddr;

use axum::Json;
use axum::extract::{FromRequest as _, Request, State};
use axum::http::StatusCode;
use axum::http::header::RETRY_AFTER;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use super::{SCOPE, oauth_error, redirect, secret, site_of};
use crate::app::AppState;
use crate::error::ApiError;

/// The most redirect URIs of a client.
const MAX_REDIRECT_URIS: usize = 10;
/// The longest name that Kairos keeps, in characters.
const MAX_NAME: usize = 80;
/// The name of a client that gives none.
const NO_NAME: &str = "An app with no name";

/// The metadata that Kairos reads. It ignores each other field, as the RFC
/// says.
#[derive(Debug, Deserialize)]
struct ClientMetadata {
    #[serde(default)]
    redirect_uris: Vec<String>,
    client_name: Option<String>,
    token_endpoint_auth_method: Option<String>,
    grant_types: Option<Vec<String>>,
    response_types: Option<Vec<String>>,
}

/// The name to show: one line, with no control character and no character
/// that changes the direction of the text.
fn clean_name(name: Option<&str>) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{061c}')
    };
    let text: String = name
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !hidden(*c))
        .collect();
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().take(MAX_NAME).collect();
    if text.is_empty() {
        NO_NAME.to_string()
    } else {
        text
    }
}

/// What the limit counts as one address. An IPv6 customer has a /64 and can
/// take a new address for each request, so the /64 counts as one.
fn source_of(addr: IpAddr) -> String {
    match addr.to_canonical() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => {
            let s = ip.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

/// Check the metadata. The error is the `error` and its description.
fn check(metadata: &ClientMetadata) -> Result<(), (&'static str, &'static str)> {
    const METADATA: &str = "invalid_client_metadata";
    let public = metadata
        .token_endpoint_auth_method
        .as_deref()
        .is_none_or(|method| method == "none");
    if !public {
        return Err((
            METADATA,
            "Kairos gives no client secret. Register with the token_endpoint_auth_method none.",
        ));
    }
    let has = |list: &Option<Vec<String>>, value: &str| {
        list.as_ref()
            .is_none_or(|list| list.iter().any(|v| v == value))
    };
    if !has(&metadata.grant_types, "authorization_code") || !has(&metadata.response_types, "code") {
        return Err((
            METADATA,
            "Kairos supports only the grant type authorization_code, with refresh_token, and \
             the response type code.",
        ));
    }
    if metadata.redirect_uris.is_empty() || metadata.redirect_uris.len() > MAX_REDIRECT_URIS {
        return Err(("invalid_redirect_uri", "Send from 1 to 10 redirect_uris."));
    }
    if !metadata
        .redirect_uris
        .iter()
        .all(|uri| redirect::may_register(uri))
    {
        return Err((
            "invalid_redirect_uri",
            "A redirect URI must be https, or http on 127.0.0.1, [::1] or localhost, with no \
             fragment and no user name.",
        ));
    }
    Ok(())
}

pub(super) async fn register(State(state): State<AppState>, req: Request) -> Response {
    if let Err(refused) = site_of(&state, req.headers()) {
        return *refused;
    }
    let source = crate::rate_limit::client_addr(&req, state.config.trusted_proxy)
        .map(|addr| secret::hash(&source_of(addr)));
    let Ok(Json(metadata)) = Json::<ClientMetadata>::from_request(req, &()).await else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "The body must be the JSON metadata of a client.",
        );
    };
    if let Err((error, description)) = check(&metadata) {
        return oauth_error(StatusCode::BAD_REQUEST, error, description);
    }
    let name = clean_name(metadata.client_name.as_deref());
    let uris = metadata.redirect_uris;
    let registered = state
        .blocking
        .run_public(move |conn| {
            kairos_db::oauth::register_client(conn, &name, &uris, source.as_deref(), Utc::now())
                .map_err(ApiError::internal)
        })
        .await;
    match registered {
        Ok(Some(client)) => (
            StatusCode::CREATED,
            Json(json!({
                "client_id": client.id,
                "client_id_issued_at": client.created_at.timestamp(),
                "client_name": client.name,
                "redirect_uris": client.redirect_uris,
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
                "scope": SCOPE,
            })),
        )
            .into_response(),
        Ok(None) => {
            tracing::warn!("oauth: a client registration is over the limit of an hour");
            let mut refused = oauth_error(
                StatusCode::TOO_MANY_REQUESTS,
                "temporarily_unavailable",
                "Too many clients registered in the last hour. Wait, and then try again.",
            );
            refused
                .headers_mut()
                .insert(RETRY_AFTER, axum::http::HeaderValue::from_static("3600"));
            refused
        }
        Err(e) => e.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_line_with_no_tricks() {
        assert_eq!(clean_name(Some("Codex")), "Codex");
        assert_eq!(clean_name(Some("  Co\n\tdex\u{0} ")), "Co dex");
        assert_eq!(clean_name(Some("a\u{202e}b\u{200b}c")), "abc");
        assert_eq!(clean_name(Some(&"x".repeat(500))).len(), MAX_NAME);
        assert_eq!(clean_name(None), NO_NAME);
        assert_eq!(clean_name(Some(" \u{200b} ")), NO_NAME);
    }

    #[test]
    fn a_network_of_ipv6_is_one_source() {
        let source = |addr: &str| source_of(addr.parse().expect("address"));
        assert_eq!(source("192.0.2.1"), "192.0.2.1");
        assert_eq!(source("::ffff:192.0.2.1"), "192.0.2.1");
        assert_eq!(source("2001:db8:1:2::1"), source("2001:db8:1:2:ffff::9"));
        assert_ne!(source("2001:db8:1:2::1"), source("2001:db8:1:3::1"));
    }
}
