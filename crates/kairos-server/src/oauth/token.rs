//! `POST /oauth/token` and `POST /oauth/revoke` (#459).
//!
//! The clients are public: each request names its client with `client_id`, and
//! PKCE or the refresh token is the proof.

use axum::Json;
use axum::extract::{Form, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use kairos_db::oauth::{ACCESS_SECS, CodeUse, Exchange, NewPair, RefreshUse, Refusal};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::{SCOPE, oauth_error, secret, site_of};
use crate::app::AppState;
use crate::error::ApiError;

#[derive(Debug, Deserialize)]
pub(super) struct TokenForm {
    grant_type: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

fn invalid_request(description: &str) -> Response {
    oauth_error(StatusCode::BAD_REQUEST, "invalid_request", description)
}

fn invalid_client() -> Response {
    oauth_error(
        StatusCode::UNAUTHORIZED,
        "invalid_client",
        "Kairos does not know the client, or it expired. Register again.",
    )
}

/// The proof of a token request.
enum Proof {
    Code {
        hash: String,
        redirect_uri: String,
        challenge: String,
    },
    Refresh {
        hash: String,
    },
}

/// Read the proof. The error is the answer.
fn proof_of(form: TokenForm) -> Result<Proof, Box<Response>> {
    match form.grant_type.as_deref() {
        Some("authorization_code") => {
            let (Some(code), Some(redirect_uri), Some(verifier)) =
                (form.code, form.redirect_uri, form.code_verifier)
            else {
                return Err(Box::new(invalid_request(
                    "Send code, redirect_uri and code_verifier. Kairos requires PKCE.",
                )));
            };
            if !secret::is_verifier(&verifier) {
                return Err(Box::new(invalid_request(
                    "The code_verifier must have 43 to 128 characters: letters, digits, \
                     and the characters - . _ ~",
                )));
            }
            Ok(Proof::Code {
                hash: secret::hash(&code),
                redirect_uri,
                challenge: secret::challenge(&verifier),
            })
        }
        Some("refresh_token") => match form.refresh_token {
            Some(token) => Ok(Proof::Refresh {
                hash: secret::hash(&token),
            }),
            None => Err(Box::new(invalid_request("Send refresh_token."))),
        },
        Some(_) => Err(Box::new(oauth_error(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            "Send the grant_type authorization_code or refresh_token.",
        ))),
        None => Err(Box::new(invalid_request("Send grant_type."))),
    }
}

pub(super) async fn token(
    State(state): State<AppState>,
    headers: HeaderMap,
    form: Result<Form<TokenForm>, axum::extract::rejection::FormRejection>,
) -> Response {
    let site = match site_of(&state, &headers) {
        Ok(site) => site,
        Err(refused) => return *refused,
    };
    let Ok(Form(form)) = form else {
        return invalid_request("Send a form with each parameter once.");
    };
    if headers.contains_key(AUTHORIZATION)
        || form.client_secret.as_deref().is_some_and(|s| !s.is_empty())
    {
        return oauth_error(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "A client of Kairos has no secret. Send only client_id.",
        );
    }
    let Some(client_id) = form.client_id.as_deref() else {
        return invalid_request("Send client_id.");
    };
    let Ok(client_id) = Uuid::parse_str(client_id) else {
        return invalid_client();
    };
    let wrong_target = || {
        oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_target",
            "The resource is not the /mcp URL of this organization.",
        )
    };
    if form
        .resource
        .as_deref()
        .is_some_and(|resource| !site.is_resource(resource))
    {
        return wrong_target();
    }
    let proof = match proof_of(form) {
        Ok(proof) => proof,
        Err(refused) => return *refused,
    };

    let access = secret::generate(secret::ACCESS_PREFIX);
    let refresh = secret::generate(secret::REFRESH_PREFIX);
    let (access_hash, refresh_hash) = (secret::hash(&access), secret::hash(&refresh));
    let outcome = state
        .blocking
        .run_public(move |conn| {
            let now = Utc::now();
            if kairos_db::oauth::find_client(conn, client_id, now)
                .map_err(ApiError::internal)?
                .is_none()
            {
                return Ok(None);
            }
            let pair = NewPair {
                access_hash: &access_hash,
                refresh_hash: &refresh_hash,
            };
            let (slug, resource) = (site.slug.as_str(), site.resource());
            match &proof {
                Proof::Code {
                    hash,
                    redirect_uri,
                    challenge,
                } => kairos_db::oauth::exchange_code(
                    conn,
                    CodeUse {
                        code_hash: hash,
                        client_id,
                        redirect_uri,
                        code_challenge: challenge,
                        slug,
                        resource: &resource,
                    },
                    pair,
                    now,
                ),
                Proof::Refresh { hash } => kairos_db::oauth::refresh(
                    conn,
                    RefreshUse {
                        token_hash: hash,
                        client_id,
                        slug,
                        resource: &resource,
                    },
                    pair,
                    now,
                ),
            }
            .map(Some)
            .map_err(ApiError::internal)
        })
        .await;
    match outcome {
        Ok(Some(Exchange::Issued { .. })) => Json(json!({
            "access_token": access,
            "token_type": "Bearer",
            "expires_in": ACCESS_SECS,
            "refresh_token": refresh,
            "scope": SCOPE,
        }))
        .into_response(),
        Ok(Some(Exchange::Refused { refusal, ended })) => {
            if let Some(grant_id) = ended {
                tracing::warn!(
                    login = %grant_id,
                    client = %client_id,
                    "oauth: a code or a refresh token was used again, and its login ended"
                );
                state.auth_cache.drop_mcp_login(grant_id);
            }
            match refusal {
                Refusal::Target => wrong_target(),
                Refusal::Grant => oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    "The code or the refresh token is not correct, or it expired, or it was \
                     used before, or the login ended. Log in again.",
                ),
            }
        }
        Ok(None) => invalid_client(),
        Err(e) => e.into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct RevokeForm {
    token: Option<String>,
    client_id: Option<String>,
}

/// End the whole login of a token. An unknown token is 200 too (RFC 7009
/// 2.2): there is nothing to end.
pub(super) async fn revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    form: Result<Form<RevokeForm>, axum::extract::rejection::FormRejection>,
) -> Response {
    if let Err(refused) = site_of(&state, &headers) {
        return *refused;
    }
    let Ok(Form(RevokeForm {
        token: Some(token),
        client_id: Some(client_id),
    })) = form
    else {
        return invalid_request("Send a form with token and client_id.");
    };
    let Ok(client_id) = Uuid::parse_str(&client_id) else {
        return invalid_client();
    };
    let hash = secret::hash(&token);
    let ended = state
        .blocking
        .run_public(move |conn| {
            kairos_db::oauth::revoke_by_token(conn, &hash, client_id, Utc::now())
                .map_err(ApiError::internal)
        })
        .await;
    match ended {
        Ok(ended) => {
            if let Some(grant_id) = ended {
                state.auth_cache.drop_mcp_login(grant_id);
            }
            StatusCode::OK.into_response()
        }
        Err(e) => e.into_response(),
    }
}
