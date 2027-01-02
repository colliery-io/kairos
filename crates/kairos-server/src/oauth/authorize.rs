//! The steps in the browser (#459): `/oauth/authorize`, the sign-in, the
//! consent page, and the code.
//!
//! # What ties the steps together
//!
//! Each request has a row (`oauth_authorizations`) and a cookie of its own
//! with a random value, whose hash is in the row. Each step needs both, so a
//! link from another person does nothing in this browser. The cookie is
//! `SameSite=Lax`: the browser sends it on the return from the issuer, where
//! the `Strict` session cookie of the GUI is not sent. Its `__Host-` name
//! stops a page of a sibling host from setting it.
//!
//! # Where the browser can go
//!
//! Until the client and its redirect URI are checked, each fault is a page of
//! Kairos, never a redirect. After that, an error goes to the app only on this
//! computer, until the person answered the consent page: each caller can
//! register a client, and Kairos must not be a way to send a browser to any
//! address (RFC 9700 4.11.2).

use std::sync::Arc;

use axum::extract::rejection::{FormRejection, QueryRejection};
use axum::extract::{Extension, Form, Query, Request, State};
use axum::http::header::{COOKIE, LOCATION, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{Duration, Utc};
use kairos_db::oauth::{self as store, AUTHORIZATION_MINUTES, Authorization, NewAuthorization};
use serde::Deserialize;
use url::Url;
use uuid::Uuid;

use super::site::{Site, is_loopback};
use super::{pages, redirect, secret};
use crate::app::AppState;
use crate::error::ApiError;
use crate::middleware::auth::AuthContext;
use crate::rate_limit::{Attempt, client_addr};
use crate::web::WebAuth;

/// The scopes that Kairos asks the issuer for. Not `offline_access`: Kairos
/// discards each token of the issuer.
const ISSUER_SCOPE: &str = "openid profile email";

/// The longest `state` of a client.
const MAX_STATE: usize = 4096;

// --- answers ---------------------------------------------------------------

fn stop(status: StatusCode, message: &str) -> Response {
    pages::error(status, message)
}

/// The page of an [`ApiError`]: its words, and nothing of an internal fault.
fn stop_with(error: &ApiError) -> Response {
    stop(error.status, &error.message)
}

/// The request is unknown, or expired, or has an answer, or belongs to another
/// browser. One text: the page does not say which.
fn no_request() -> Response {
    stop(
        StatusCode::BAD_REQUEST,
        "This sign-in expired, or it ended, or it started in a different browser.",
    )
}

fn no_site() -> Response {
    stop(
        StatusCode::NOT_FOUND,
        "This address names no organization. Use the address of your organization.",
    )
}

fn go(status: StatusCode, url: &str) -> Response {
    match HeaderValue::from_str(url) {
        Ok(location) => (status, [(LOCATION, location)]).into_response(),
        Err(_) => stop(
            StatusCode::BAD_REQUEST,
            "The address of the next step is not correct.",
        ),
    }
}

/// Back to the app, with `state` and the issuer (RFC 9207).
fn back_to_client(
    status: StatusCode,
    site: &Site,
    redirect_uri: &str,
    client_state: Option<&str>,
    params: &[(&str, &str)],
) -> Response {
    let Ok(mut url) = Url::parse(redirect_uri) else {
        return stop(
            StatusCode::BAD_REQUEST,
            "The redirect URI of the app is not correct.",
        );
    };
    {
        let mut query = url.query_pairs_mut();
        query.extend_pairs(params);
        if let Some(state) = client_state {
            query.append_pair("state", state);
        }
        query.append_pair("iss", &site.issuer);
    }
    go(status, url.as_str())
}

/// An error before the person answered: to an app on this computer, or else a
/// page.
fn refuse(
    site: &Site,
    redirect_uri: &str,
    client_state: Option<&str>,
    (error, description): (&str, &str),
    status: StatusCode,
) -> Response {
    let on_this_computer =
        Url::parse(redirect_uri).is_ok_and(|url| url.host().is_some_and(|host| is_loopback(&host)));
    if !on_this_computer {
        return stop(status, description);
    }
    back_to_client(
        StatusCode::FOUND,
        site,
        redirect_uri,
        client_state,
        &[("error", error), ("error_description", description)],
    )
}

// --- the cookie of a request -----------------------------------------------

fn cookie_name(id: Uuid) -> String {
    format!("__Host-kairos-oauth-{}", id.simple())
}

fn set_cookie(response: &mut Response, id: Uuid, value: &str, max_age: i64) {
    let cookie = format!(
        "{}={value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age}",
        cookie_name(id)
    );
    if let Ok(cookie) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
}

/// The hash of the cookie of the request `id`, if the browser sent it.
fn browser_hash(headers: &HeaderMap, id: Uuid) -> Option<String> {
    let name = cookie_name(id);
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(given, _)| *given == name)
        .map(|(_, value)| secret::hash(value))
}

/// Did a page of this site send the form? `Origin` is there in each browser of
/// today; `Sec-Fetch-Site` is the second sign.
fn same_origin(headers: &HeaderMap, site: &Site) -> bool {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    match text(ORIGIN.as_str()) {
        Some(origin) => origin.eq_ignore_ascii_case(&site.issuer),
        None => text("sec-fetch-site") == Some("same-origin"),
    }
}

fn other_origin() -> Response {
    stop(
        StatusCode::FORBIDDEN,
        "The form does not come from the Kairos page.",
    )
}

// --- /oauth/authorize --------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    resource: Option<String>,
}

/// The fault of a request whose client and redirect URI are correct: the
/// `error` and its description, for the app.
fn fault(query: &AuthorizeQuery, site: &Site) -> Option<(&'static str, &'static str)> {
    if query.response_type.as_deref() != Some("code") {
        return Some((
            "unsupported_response_type",
            "Kairos supports only the response_type code.",
        ));
    }
    if query.code_challenge_method.as_deref() != Some("S256")
        || !query
            .code_challenge
            .as_deref()
            .is_some_and(secret::is_challenge)
    {
        return Some((
            "invalid_request",
            "Kairos requires PKCE: send a code_challenge with the code_challenge_method S256.",
        ));
    }
    if query
        .resource
        .as_deref()
        .is_some_and(|resource| !site.is_resource(resource))
    {
        return Some((
            "invalid_target",
            "The resource is not the /mcp URL of this organization.",
        ));
    }
    None
}

/// The URL of the sign-in at the issuer, with what the row must keep.
struct Upstream {
    url: String,
    state_hash: String,
    nonce: String,
    verifier: String,
}

async fn upstream(web: &WebAuth, site: &Site) -> Result<Upstream, ApiError> {
    let endpoints = web.endpoints().await?;
    let (state, nonce, verifier) = (
        secret::generate(""),
        secret::generate(""),
        secret::generate(""),
    );
    let mut url = Url::parse(&endpoints.authorization_endpoint).map_err(ApiError::internal)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &web.client_id)
        .append_pair("redirect_uri", &site.url("/oauth/callback"))
        .append_pair("scope", ISSUER_SCOPE)
        .append_pair("state", &state)
        .append_pair("nonce", &nonce)
        .append_pair("code_challenge", &secret::challenge(&verifier))
        .append_pair("code_challenge_method", "S256");
    Ok(Upstream {
        url: url.into(),
        state_hash: secret::hash(&state),
        nonce,
        verifier,
    })
}

pub(super) async fn authorize(
    State(state): State<AppState>,
    Extension(web): Extension<Arc<WebAuth>>,
    headers: HeaderMap,
    query: Result<Query<AuthorizeQuery>, QueryRejection>,
) -> Response {
    let Some(site) = Site::of(&state.config, &headers) else {
        return no_site();
    };
    let Ok(Query(query)) = query else {
        return stop(
            StatusCode::BAD_REQUEST,
            "The app sent a request that is not correct.",
        );
    };

    // The client and its redirect URI first: until both are correct, no fault
    // goes to the redirect URI.
    let client_id = query
        .client_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok());
    let client = match client_id {
        Some(id) => {
            let found = state
                .blocking
                .run_public(move |conn| {
                    store::find_client(conn, id, Utc::now()).map_err(ApiError::internal)
                })
                .await;
            match found {
                Ok(client) => client,
                Err(e) => return stop_with(&e),
            }
        }
        None => None,
    };
    let Some(client) = client else {
        return stop(
            StatusCode::BAD_REQUEST,
            "Kairos does not know this app, or its registration expired. Remove the login in \
             the app, so that it registers again.",
        );
    };
    let Some(redirect_uri) = query
        .redirect_uri
        .clone()
        .filter(|uri| redirect::matches(&client.redirect_uris, uri))
    else {
        return stop(
            StatusCode::BAD_REQUEST,
            "The app did not register the address that it wants to return to.",
        );
    };
    let client_state = query.state.as_deref();
    if client_state.is_some_and(|s| s.len() > MAX_STATE) {
        return stop(StatusCode::BAD_REQUEST, "The state of the app is too long.");
    }
    if let Some(fault) = fault(&query, &site) {
        return refuse(
            &site,
            &redirect_uri,
            client_state,
            fault,
            StatusCode::BAD_REQUEST,
        );
    }

    let session = session_of(&state, &headers).await;
    let upstream = match (&session, &web.issuer) {
        (None, Some(_)) => match upstream(&web, &site).await {
            Ok(upstream) => Some(upstream),
            // The form of the local accounts still works.
            Err(e) if state.config.local_auth => {
                tracing::warn!(error = %e.message, "oauth: the issuer does not answer");
                None
            }
            Err(e) => return stop_with(&e),
        },
        _ => None,
    };

    let id = Uuid::new_v4();
    let browser = secret::generate("");
    let new = NewAuthorization {
        id,
        client_id: client.id,
        redirect_uri,
        client_state: query.state,
        code_challenge: query.code_challenge.unwrap_or_default(),
        resource: site.resource(),
        browser_hash: secret::hash(&browser),
        upstream_state_hash: upstream.as_ref().map(|u| u.state_hash.clone()),
        upstream_nonce: upstream.as_ref().map(|u| u.nonce.clone()),
        upstream_verifier: upstream.as_ref().map(|u| u.verifier.clone()),
        expires_at: Utc::now() + Duration::minutes(AUTHORIZATION_MINUTES),
    };
    let started = state
        .blocking
        .run_public(move |conn| store::start_authorization(conn, &new).map_err(ApiError::internal))
        .await;
    if let Err(e) = started {
        return stop_with(&e);
    }

    let issuer_url = upstream.as_ref().map(|u| u.url.as_str());
    let mut response = match (session, issuer_url) {
        (Some(auth), _) => signed_in(&state, &site, id, auth, StatusCode::FOUND).await,
        (None, _) if state.config.local_auth => {
            pages::sign_in(StatusCode::OK, id, issuer_url, None)
        }
        (None, Some(url)) => go(StatusCode::FOUND, url),
        (None, None) => stop(
            StatusCode::BAD_GATEWAY,
            "This deployment has no way to sign in.",
        ),
    };
    set_cookie(&mut response, id, &browser, AUTHORIZATION_MINUTES * 60);
    response
}

/// The person of the Kairos session of the browser, when it sent a live one.
async fn session_of(state: &AppState, headers: &HeaderMap) -> Option<AuthContext> {
    let token = crate::session_cookie::token(headers)
        .filter(|token| crate::local_auth::is_session_token(token))?;
    crate::login::authenticate_session(state, &token).await.ok()
}

/// The person signed in: apply the membership rules, and go to the consent
/// page. A person who is no member gets a page, and the app gets no code.
async fn signed_in(
    state: &AppState,
    site: &Site,
    id: Uuid,
    auth: AuthContext,
    status: StatusCode,
) -> Response {
    let org_id = match crate::middleware::tenant::enter(state, &auth, &site.slug, None).await {
        Ok((org_id, _)) => org_id,
        Err(e) => return stop_with(&e),
    };
    let user_id = auth.user_id;
    let done = state
        .blocking
        .run_public(move |conn| {
            store::sign_in(conn, id, org_id, user_id, Utc::now()).map_err(ApiError::internal)
        })
        .await;
    match done {
        Ok(true) => go(status, &site.url(&format!("/oauth/consent?request={id}"))),
        Ok(false) => no_request(),
        Err(e) => stop_with(&e),
    }
}

/// The open request `id` of this browser and this site.
async fn open_request(
    state: &AppState,
    site: &Site,
    headers: &HeaderMap,
    id: Uuid,
) -> Result<Authorization, Response> {
    let browser = browser_hash(headers, id).ok_or_else(no_request)?;
    let found = state
        .blocking
        .run_public(move |conn| {
            store::find_open_authorization(conn, id, &browser, Utc::now())
                .map_err(ApiError::internal)
        })
        .await
        .map_err(|e| stop_with(&e))?;
    found
        .filter(|request| request.resource == site.resource())
        .ok_or_else(no_request)
}

// --- /oauth/login --------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct LoginForm {
    request: Uuid,
    email: String,
    password: String,
}

/// The form of a local account. The same throttle and the same check as
/// `POST /api/login`; no session starts.
pub(super) async fn login(State(state): State<AppState>, req: Request) -> Response {
    use axum::extract::FromRequest as _;
    let source = client_addr(&req, state.config.trusted_proxy);
    let headers = req.headers().clone();
    let Some(site) = Site::of(&state.config, &headers) else {
        return no_site();
    };
    if !same_origin(&headers, &site) {
        return other_origin();
    }
    let form: Result<Form<LoginForm>, FormRejection> = Form::from_request(req, &()).await;
    let Ok(Form(form)) = form else {
        return stop(StatusCode::BAD_REQUEST, "The form is not correct.");
    };
    let request = match open_request(&state, &site, &headers, form.request).await {
        Ok(request) if request.user_id.is_none() => request,
        Ok(_) => return no_request(),
        Err(stopped) => return stopped,
    };

    let email = form.email.trim().to_lowercase();
    let mut attempt = Attempt::begin(&state, source, Some(email.clone()));
    if let Some(locked) = attempt.refuse_if_locked_out().await {
        let mut page = pages::sign_in(
            StatusCode::TOO_MANY_REQUESTS,
            request.id,
            None,
            Some("The number of incorrect logins is too large. Wait, and then try again."),
        );
        if let Some(retry) = locked.headers().get(axum::http::header::RETRY_AFTER) {
            page.headers_mut()
                .insert(axum::http::header::RETRY_AFTER, retry.clone());
        }
        return page;
    }
    let password = form.password;
    let checked = state
        .blocking
        .run_public(move |conn| crate::login::check_password(conn, &email, &password))
        .await;
    match checked {
        Ok(user) => {
            attempt.succeeded().await;
            let auth = AuthContext {
                user_id: user.id,
                external_id: user.external_id,
                email: user.email,
                display_name: user.display_name,
                email_verified: false,
                agent_key: None,
                key_scope: None,
            };
            signed_in(&state, &site, request.id, auth, StatusCode::SEE_OTHER).await
        }
        Err(e) if e.status == StatusCode::UNAUTHORIZED => {
            attempt.failed().await;
            pages::sign_in(StatusCode::UNAUTHORIZED, request.id, None, Some(&e.message))
        }
        Err(e) => stop_with(&e),
    }
}

// --- /oauth/callback -----------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct CallbackQuery {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

pub(super) async fn callback(
    State(state): State<AppState>,
    Extension(web): Extension<Arc<WebAuth>>,
    headers: HeaderMap,
    query: Result<Query<CallbackQuery>, QueryRejection>,
) -> Response {
    let Some(site) = Site::of(&state.config, &headers) else {
        return no_site();
    };
    let Ok(Query(CallbackQuery {
        state: Some(upstream_state),
        code,
        error,
        iss,
    })) = query
    else {
        return no_request();
    };
    let state_hash = secret::hash(&upstream_state);
    let request = match take_upstream(&state, &headers, state_hash).await {
        Ok(Some(request)) if request.resource == site.resource() => request,
        Ok(_) => return no_request(),
        Err(e) => return stop_with(&e),
    };

    // RFC 9207: an answer of a different issuer.
    let same_issuer =
        |iss: &str| iss.trim_end_matches('/') == state.auth.issuer().trim_end_matches('/');
    if iss.as_deref().is_some_and(|iss| !same_issuer(iss)) {
        return stop(
            StatusCode::BAD_REQUEST,
            "The answer does not come from the identity provider of this deployment.",
        );
    }
    let Some(code) = code.filter(|_| error.is_none()) else {
        tracing::info!(error, "oauth: the identity provider refused the sign-in");
        return refuse(
            &site,
            &request.redirect_uri,
            request.client_state.as_deref(),
            (
                "access_denied",
                "The identity provider did not sign you in.",
            ),
            StatusCode::FORBIDDEN,
        );
    };
    match person_of(&state, &web, &site, &request, &code).await {
        Ok(auth) => signed_in(&state, &site, request.id, auth, StatusCode::FOUND).await,
        Err(e) => stop_with(&e),
    }
}

async fn take_upstream(
    state: &AppState,
    headers: &HeaderMap,
    state_hash: String,
) -> Result<Option<Authorization>, ApiError> {
    let headers = headers.clone();
    state
        .blocking
        .run_public(move |conn| {
            let Some(id) = store::authorization_of_upstream_state(conn, &state_hash)
                .map_err(ApiError::internal)?
            else {
                return Ok(None);
            };
            let Some(browser) = browser_hash(&headers, id) else {
                return Ok(None);
            };
            store::take_upstream(conn, id, &state_hash, &browser, Utc::now())
                .map_err(ApiError::internal)
        })
        .await
}

/// Exchange the code of the issuer, check the ID token, and find or make the
/// person by the rules of each other login. Each token of the issuer is
/// dropped here.
async fn person_of(
    state: &AppState,
    web: &WebAuth,
    site: &Site,
    request: &Authorization,
    code: &str,
) -> Result<AuthContext, ApiError> {
    #[derive(Deserialize)]
    struct Tokens {
        id_token: Option<String>,
    }
    let bad_gateway =
        |message: &str| ApiError::new(StatusCode::BAD_GATEWAY, "IDP_UNREACHABLE", message);
    let (Some(nonce), Some(verifier)) = (&request.upstream_nonce, &request.upstream_verifier)
    else {
        return Err(ApiError::internal("the request has no nonce"));
    };
    let redirect_uri = site.url("/oauth/callback");
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("client_id", web.client_id.as_str()),
        ("code", code),
        ("redirect_uri", redirect_uri.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
    if let Some(secret) = &web.client_secret {
        form.push(("client_secret", secret));
    }
    let endpoints = web.endpoints().await?;
    let answer = web
        .http
        .post(&endpoints.token_endpoint)
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "oauth: the token endpoint of the issuer");
            bad_gateway("The server cannot connect to the identity provider.")
        })?;
    let status = answer.status();
    let tokens = answer
        .json::<Tokens>()
        .await
        .ok()
        .filter(|_| status.is_success());
    let Some(id_token) = tokens.and_then(|tokens| tokens.id_token) else {
        tracing::warn!(%status, "oauth: the issuer gave no ID token for the code");
        return Err(bad_gateway(
            "The identity provider did not complete the sign-in.",
        ));
    };
    let claims = state
        .auth
        .verify_id_token(&id_token, &web.client_id, nonce)
        .await?;
    let user = crate::middleware::auth::jit_upsert_user(state, &claims).await?;
    Ok(AuthContext {
        user_id: user.id,
        external_id: user.external_id,
        email: user.email,
        display_name: user.display_name,
        email_verified: claims.email_is_verified(),
        agent_key: None,
        key_scope: None,
    })
}

// --- /oauth/consent --------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct ConsentQuery {
    request: Uuid,
}

pub(super) async fn consent(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ConsentQuery>, QueryRejection>,
) -> Response {
    let Some(site) = Site::of(&state.config, &headers) else {
        return no_site();
    };
    let Ok(Query(ConsentQuery { request: id })) = query else {
        return no_request();
    };
    let request = match open_request(&state, &site, &headers, id).await {
        Ok(request) => request,
        Err(stopped) => return stopped,
    };
    let Ok(url) = Url::parse(&request.redirect_uri) else {
        return no_request();
    };
    let on_this_computer = url.host().is_some_and(|host| is_loopback(&host));
    let returns_to = url.host_str().unwrap_or_default().to_string();

    let form_token = secret::generate("");
    let form_hash = secret::hash(&form_token);
    let view = state
        .blocking
        .run_public(move |conn| {
            let view = store::consent_view(conn, &request).map_err(ApiError::internal)?;
            if view.is_some() {
                store::set_form(conn, id, &form_hash).map_err(ApiError::internal)?;
            }
            Ok(view)
        })
        .await;
    match view {
        Ok(Some(view)) => pages::consent(id, &form_token, &view, &returns_to, on_this_computer),
        Ok(None) => no_request(),
        Err(e) => stop_with(&e),
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct AnswerForm {
    request: Uuid,
    form_token: String,
    answer: String,
}

pub(super) async fn answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    form: Result<Form<AnswerForm>, FormRejection>,
) -> Response {
    let Some(site) = Site::of(&state.config, &headers) else {
        return no_site();
    };
    if !same_origin(&headers, &site) {
        return other_origin();
    }
    let Ok(Form(form)) = form else {
        return stop(StatusCode::BAD_REQUEST, "The form is not correct.");
    };
    let allow = match form.answer.as_str() {
        "allow" => true,
        "deny" => false,
        _ => return stop(StatusCode::BAD_REQUEST, "The form is not correct."),
    };
    let id = form.request;
    if let Err(stopped) = open_request(&state, &site, &headers, id).await {
        return stopped;
    }
    let Some(browser) = browser_hash(&headers, id) else {
        return no_request();
    };
    let form_hash = secret::hash(&form.form_token);
    let code = allow.then(|| secret::generate(secret::CODE_PREFIX));
    let code_hash = code.as_deref().map(secret::hash);
    let answered = state
        .blocking
        .run_public(move |conn| {
            store::answer(
                conn,
                id,
                &browser,
                &form_hash,
                code_hash.as_deref(),
                Utc::now(),
            )
            .map_err(ApiError::internal)
        })
        .await;
    let request = match answered {
        Ok(Some(request)) => request,
        Ok(None) => return no_request(),
        Err(e) => return stop_with(&e),
    };
    let params: Vec<(&str, &str)> = match &code {
        Some(code) => vec![("code", code)],
        None => vec![
            ("error", "access_denied"),
            ("error_description", "The person did not allow the access."),
        ],
    };
    let mut response = back_to_client(
        StatusCode::SEE_OTHER,
        &site,
        &request.redirect_uri,
        request.client_state.as_deref(),
        &params,
    );
    set_cookie(&mut response, id, "", 0);
    response
}
