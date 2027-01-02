//! OIDC bearer-token authentication (KAIROS-A-0010, KAIROS-T-0017).
//!
//! Local JWT validation only — no per-request round-trips to the IdP: at
//! startup the issuer's discovery document is fetched once to find the JWKS
//! URI, keys are cached by `kid`, and the cache is refreshed when a token
//! arrives with an unknown `kid` (key rotation) behind a stampede guard so
//! concurrent unknown-kid requests trigger a single fetch.
//!
//! KAIROS-T-0613: the JWKS is fetched at most once per
//! [`JWKS_REFETCH_INTERVAL`] (the fetch at startup counts). While the last
//! fetch is younger than that, a `kid` that is not in the key set is unknown:
//! the answer is a 401 with no fetch and no wait on the guard. A flood of
//! random kids so makes one fetch per minute, and a key that the issuer
//! rotates in is found at most a minute after the last fetch. Each request to
//! the issuer has a timeout of [`IDP_TIMEOUT`]. The discovery document of the
//! startup is kept ([`Authenticator::discovery_document`]) for `/api/config`.
//!
//! The [`require_auth`] middleware validates RS256 signature, `iss`, `exp`,
//! and `aud` (against `OIDC_AUDIENCE`), JIT-upserts `public.users` from the
//! claims (`sub` → `external_id`, `email`, `name` → `display_name`; org
//! membership is NEVER granted here), and inserts an [`AuthContext`]
//! request extension. Every failure is a 401 with the S-0005 envelope.
//!
//! # Audience note (A-0010, list form per KAIROS-T-0055)
//!
//! Dex (the dev/test issuer) sets `aud` to the requesting OAuth client's
//! id, so a dev deployment configures `OIDC_AUDIENCE` to the client id
//! whose tokens the API accepts (`kairos-cli` for the compose stack).
//! Production Keycloak adds a deployment-wide audience via a client-scope
//! mapper, so all first-party clients share one configured audience there.
//!
//! For IdPs that mint a DISTINCT `aud` per OAuth client and offer no
//! shared-audience mechanism (Google / Google Workspace: GUI, CLI, and
//! service-account clients each have their own `client_id` = `aud`),
//! `OIDC_AUDIENCE` accepts a **comma-separated allow-list** — a token
//! matching ANY listed audience validates. A single value keeps working
//! unchanged. This is a strict allow-list: there is no "any audience"
//! mode, and an effectively-empty value is a startup error.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::middleware::Next;
use axum::response::Response;
use diesel::prelude::*;
use diesel::upsert::excluded;
use diesel_async::RunQueryDsl;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use kairos_db::TenantPool;
use kairos_db::models::{NewUser, User};
use kairos_db::schema::users;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::app::AppState;
use crate::error::ApiError;

/// The timeout of each request to the issuer: the discovery document and the
/// JWKS (KAIROS-T-0613). The connect is in it.
pub const IDP_TIMEOUT: Duration = Duration::from_secs(5);

/// The shortest time between two fetches of the JWKS (KAIROS-T-0613). A
/// `kid` that is not in the key set is unknown until the last fetch is this
/// old.
pub const JWKS_REFETCH_INTERVAL: Duration = Duration::from_secs(60);

/// An HTTP client for the issuer, with [`IDP_TIMEOUT`].
///
/// A failed build means that the TLS backend did not start. `Client::new()`
/// panics in that case too, so the panic here is not new.
pub fn idp_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(IDP_TIMEOUT)
        .connect_timeout(IDP_TIMEOUT)
        .user_agent(concat!("Kairos/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("the HTTP client of the issuer starts")
}

/// The authenticated caller, inserted as a request extension for every
/// request that passes [`require_auth`] (KAIROS-A-0010).
#[derive(Debug, Clone)]
pub struct AuthContext {
    /// `public.users.id` (JIT-provisioned on first sight of the subject).
    pub user_id: Uuid,
    /// The OIDC `sub` claim (`public.users.external_id`).
    pub external_id: String,
    /// The `email` claim.
    pub email: String,
    /// The `name` claim (falls back to email when absent).
    pub display_name: String,
    /// Whether the issuer asserted `email_verified: true` for `email` on this
    /// request. Only an OIDC token can; a password session and an API key are
    /// `false`. Auto-join (`KAIROS_AUTO_JOIN_DOMAINS`) trusts nothing else.
    pub email_verified: bool,
    /// `api_keys.id` when the request authenticated with the agent key of a
    /// person (KAIROS-T-0359); `None` for OIDC, a password session, or the key
    /// of a service account. An agent key cannot make more agent keys.
    pub agent_key: Option<Uuid>,
    /// The scope of that agent key (KAIROS-T-0536). `None`: no limit (no
    /// agent key, or a key made before KAIROS-T-0536).
    pub key_scope: Option<std::sync::Arc<kairos_core::key_scope::KeyScope>>,
}

/// The token claims this crate consumes. `iss`/`aud`/`exp` are enforced by
/// [`jsonwebtoken`]'s validation, not read from here.
#[derive(Debug, serde::Deserialize)]
pub struct TokenClaims {
    /// OIDC subject — the stable external identity.
    pub sub: String,
    /// Email (requires the `email` scope; required for JIT provisioning).
    pub email: Option<String>,
    /// Display name (`profile` scope).
    pub name: Option<String>,
    /// `email_verified` (KAIROS-T-0197). The ONLY claim besides `sub` that
    /// Kairos will bind an identity on, and only when it is literally true.
    ///
    /// Deserialized leniently on purpose. Strict OIDC says this is a boolean,
    /// but IdPs exist that send the string `"true"`, and a plain
    /// `Option<bool>` would fail to deserialize the whole token rather than
    /// just this field — turning an interop quirk into "nobody at this company
    /// can log in". Anything unrecognised becomes `None`, which means *not
    /// verified*, which means the fallback does not fire. Failing closed is the
    /// safe direction here: the cost is a duplicate user row, and the cost of
    /// failing open is one person binding to another person's identity.
    #[serde(default, deserialize_with = "lenient_bool")]
    pub email_verified: Option<bool>,
    /// The issuer (`iss`). The token check holds it to the issuer of the
    /// deployment, so it can be read as true here.
    #[serde(default)]
    pub iss: Option<String>,
    /// Google's hosted domain (`hd`, KAIROS-T-0784): the Google Workspace
    /// domain of the account. Google sets it only for a Workspace account,
    /// and does not always send `email_verified`.
    #[serde(default)]
    pub hd: Option<String>,
}

/// The issuer of Google accounts.
pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";

impl TokenClaims {
    /// Is the email of the token verified (KAIROS-T-0784)? The issuer says
    /// `email_verified: true`, or the issuer is Google and its `hd` claim is
    /// the domain of the email: Google gives `hd` only to an account of a
    /// Workspace domain that it verified. An `hd` from a different issuer
    /// verifies nothing: another issuer can put any value in a claim of
    /// that name.
    pub fn email_is_verified(&self) -> bool {
        if self.email_verified == Some(true) {
            return true;
        }
        let google = self
            .iss
            .as_deref()
            .is_some_and(|iss| iss.trim_end_matches('/') == GOOGLE_ISSUER);
        let domain = self
            .email
            .as_deref()
            .and_then(|email| email.rsplit_once('@'))
            .map(|(_, domain)| domain);
        google
            && matches!((self.hd.as_deref(), domain), (Some(hd), Some(domain)) if hd.eq_ignore_ascii_case(domain))
    }
}

/// `true`/`false`, or the strings `"true"`/`"false"` (case-insensitively).
/// Anything else — a number, a null, an object, a typo — is `None`.
fn lenient_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Bool(value) => Some(value),
        serde_json::Value::String(value) => match value.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

/// Why building an [`Authenticator`] failed (startup-time, fail-fast).
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    /// The discovery document or JWKS could not be fetched/parsed.
    #[error("The OIDC discovery at the issuer {issuer} did not complete: {message}.")]
    Discovery {
        /// The configured issuer URL.
        issuer: String,
        /// What went wrong.
        message: String,
    },
}

/// Why a token was rejected (or could not be checked).
#[derive(Debug, thiserror::Error)]
pub enum VerifyError {
    /// No `Authorization: Bearer <token>` header.
    #[error("The request has no bearer token. Send the header `Authorization: Bearer <token>`.")]
    MissingToken,
    /// The token header has no `kid` or names a key the issuer does not
    /// publish (even after a JWKS refresh).
    #[error(
        "The issuer does not have the key {kid:?} of the signature of the token. Log in again."
    )]
    UnknownKey {
        /// The offending key id (empty when the header had none).
        kid: String,
    },
    /// Signature/`iss`/`aud`/`exp` validation failed.
    /// KAIROS-T-0697: the reason in Kairos words, not the text of
    /// jsonwebtoken.
    #[error("The token is not correct: {}. Log in again.", jwt_reason(.0))]
    Invalid(#[from] jsonwebtoken::errors::Error),
    /// The token is valid but has no usable `email` claim.
    #[error("The token has no email claim. Ask for the scopes openid and email at the login.")]
    MissingEmail,
    /// The ID token is not for the sign-in that Kairos started (#459).
    #[error("The token is not for this sign-in. Start the sign-in again.")]
    OtherSignIn,
    /// Refreshing the JWKS failed — a server-side problem, mapped to 500
    /// rather than 401.
    #[error("The server cannot get the keys of the issuer: {0}.")]
    KeyFetch(String),
    /// This deployment has no OIDC issuer (KAIROS-T-0208), so a JWT cannot be
    /// validated by anything.
    ///
    /// The ONE failure on this path that deliberately says what went wrong.
    /// Everywhere else a uniform message protects a secret; here there is no
    /// secret — "this server was not configured with an issuer" is a fact about
    /// the deployment that no amount of guessing turns into access, and a caller
    /// who gets a bare "invalid token" would go looking for the fault in their own
    /// token for a long time.
    #[error(
        "This deployment has no OIDC issuer, so the server cannot accept a JWT. Log in \
         with a password (POST /api/login), or set OIDC_ISSUER_URL."
    )]
    NoIssuer,
}

/// Why a token is not correct, in Kairos words (KAIROS-T-0697).
fn jwt_reason(error: &jsonwebtoken::errors::Error) -> String {
    use jsonwebtoken::errors::ErrorKind;
    match error.kind() {
        ErrorKind::ExpiredSignature => "it has expired".into(),
        ErrorKind::ImmatureSignature => "it is not valid yet (nbf)".into(),
        ErrorKind::InvalidSignature => "its signature is not correct".into(),
        ErrorKind::InvalidIssuer => "its issuer (iss) is not the issuer of this deployment".into(),
        ErrorKind::InvalidAudience => "its audience (aud) is not this deployment".into(),
        ErrorKind::InvalidSubject => "its subject (sub) is not correct".into(),
        ErrorKind::InvalidAlgorithm | ErrorKind::InvalidAlgorithmName => {
            "its algorithm is not the algorithm of the key of the issuer".into()
        }
        ErrorKind::MissingRequiredClaim(claim) => format!("it has no {claim} claim"),
        ErrorKind::InvalidToken
        | ErrorKind::Base64(_)
        | ErrorKind::Json(_)
        | ErrorKind::Utf8(_) => "it is not a JWT".into(),
        _ => "the server cannot check it".into(),
    }
}

impl From<VerifyError> for ApiError {
    fn from(err: VerifyError) -> Self {
        match err {
            VerifyError::KeyFetch(_) => ApiError::internal(err),
            other => ApiError::unauthorized(other.to_string()),
        }
    }
}

#[derive(Debug, serde::Deserialize)]
struct DiscoveryDoc {
    jwks_uri: String,
}

/// What the key cache knows of one `kid` (KAIROS-T-0613).
enum Cached {
    /// The key is in the set.
    Key(DecodingKey),
    /// The key is not in the set, and the last fetch is younger than the
    /// refetch interval: the kid is unknown, with no fetch.
    Unknown,
    /// The key is not in the set, and a fetch is allowed.
    Miss,
}

/// The keys of the JWKS by `kid`, and when the last fetch was.
struct KeySet {
    keys: HashMap<String, DecodingKey>,
    /// `None` until the first fetch, and for a static-key instance.
    fetched_at: Option<Instant>,
}

#[derive(Debug, serde::Deserialize)]
struct JwksDoc {
    keys: Vec<Jwk>,
}

#[derive(Debug, serde::Deserialize)]
struct Jwk {
    kty: String,
    kid: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

/// Validates bearer tokens against one OIDC issuer: JWKS cache keyed by
/// `kid`, refreshed on unknown `kid` behind a stampede guard.
pub struct Authenticator {
    issuer: String,
    /// The `aud` allow-list (KAIROS-T-0055): a token matching ANY entry
    /// validates. Parsed from the comma-separated `OIDC_AUDIENCE`.
    audiences: Vec<String>,
    /// `None` for test instances built with [`Self::with_static_keys`]
    /// (no refresh possible).
    jwks_uri: Option<String>,
    /// The discovery document of the startup, as the issuer sent it. `None`
    /// for an instance with no discovery.
    discovery: Option<serde_json::Value>,
    http: reqwest::Client,
    keys: RwLock<KeySet>,
    /// Stampede guard: concurrent unknown-kid requests serialize here and
    /// re-check the cache before fetching.
    refresh: Mutex<()>,
    /// [`JWKS_REFETCH_INTERVAL`].
    refetch_interval: Duration,
    /// The JWKS fetches of this instance, for the tests (KAIROS-T-0613).
    fetches: std::sync::atomic::AtomicU64,
    /// False for [`Self::disabled`] — a deployment with no issuer
    /// (KAIROS-T-0208). Kept as a flag rather than inferred from an empty
    /// `issuer`, because "the issuer happens to be an empty string" and "there is
    /// no issuer" must not be the same condition.
    enabled: bool,
}

impl std::fmt::Debug for Authenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authenticator")
            .field("issuer", &self.issuer)
            .field("audiences", &self.audiences)
            .field("jwks_uri", &self.jwks_uri)
            .finish_non_exhaustive()
    }
}

/// Parse `OIDC_AUDIENCE`: a comma-separated allow-list (KAIROS-T-0055).
/// A single value parses to a one-element list — fully backward
/// compatible. Blank entries (`"a,,b"`, stray whitespace) are dropped.
fn parse_audiences(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|audience| !audience.is_empty())
        .map(str::to_string)
        .collect()
}

impl Authenticator {
    /// Resolve the issuer's discovery document, prime the JWKS cache, and
    /// return a ready validator. Fails fast (startup) if the issuer is
    /// unreachable or publishes no usable RSA keys.
    pub async fn discover(issuer: &str, audience: &str) -> Result<Self, DiscoveryError> {
        let issuer = issuer.trim_end_matches('/').to_string();
        let http = idp_client();
        let discovery_url = format!("{issuer}/.well-known/openid-configuration");
        let err = |message: String| DiscoveryError::Discovery {
            issuer: issuer.clone(),
            message,
        };

        // Strict allow-list (KAIROS-T-0055): an effectively-empty audience
        // value must fail at startup, never validate as "any audience".
        let audiences = parse_audiences(audience);
        if audiences.is_empty() {
            return Err(err(format!(
                "OIDC_AUDIENCE {audience:?} contains no audiences after parsing \
                 (expected one client id, or a comma-separated list)"
            )));
        }

        let raw: serde_json::Value = http
            .get(&discovery_url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| err(format!("fetching {discovery_url}: {e}")))?
            .json()
            .await
            .map_err(|e| err(format!("parsing discovery document: {e}")))?;
        let doc: DiscoveryDoc = serde_json::from_value(raw.clone())
            .map_err(|e| err(format!("parsing discovery document: {e}")))?;

        let auth = Self {
            issuer,
            audiences,
            jwks_uri: Some(doc.jwks_uri.clone()),
            discovery: Some(raw),
            http,
            keys: RwLock::new(KeySet {
                keys: HashMap::new(),
                fetched_at: None,
            }),
            refresh: Mutex::new(()),
            refetch_interval: JWKS_REFETCH_INTERVAL,
            fetches: std::sync::atomic::AtomicU64::new(0),
            enabled: true,
        };
        auth.refresh_keys()
            .await
            .map_err(|e| DiscoveryError::Discovery {
                issuer: auth.issuer.clone(),
                message: e.to_string(),
            })?;
        Ok(auth)
    }

    /// Test constructor: fixed keys, no JWKS endpoint (refresh-on-unknown-
    /// kid becomes a cache miss). Lets unit tests mint tokens with a local
    /// RSA key and exercise every validation branch offline.
    /// An authenticator for a deployment with **no OIDC issuer**
    /// (KAIROS-T-0208): every token is refused with [`VerifyError::NoIssuer`].
    ///
    /// A constructor rather than `Option<Arc<Authenticator>>` in
    /// [`crate::app::AppState`]. That field is threaded through
    /// `app::state_with`, which around thirty integration tests call, and the
    /// refusal belongs where the OIDC branch already looks for it — not spread
    /// across every call site as an `if let Some`.
    pub fn disabled() -> Self {
        Self {
            issuer: String::new(),
            audiences: Vec::new(),
            jwks_uri: None,
            discovery: None,
            http: idp_client(),
            keys: RwLock::new(KeySet {
                keys: HashMap::new(),
                fetched_at: None,
            }),
            refresh: Mutex::new(()),
            refetch_interval: JWKS_REFETCH_INTERVAL,
            fetches: std::sync::atomic::AtomicU64::new(0),
            enabled: false,
        }
    }

    /// Whether this deployment has an issuer at all.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn with_static_keys(
        issuer: &str,
        audience: &str,
        keys: impl IntoIterator<Item = (String, DecodingKey)>,
    ) -> Self {
        Self {
            issuer: issuer.trim_end_matches('/').to_string(),
            audiences: parse_audiences(audience),
            jwks_uri: None,
            discovery: None,
            http: idp_client(),
            keys: RwLock::new(KeySet {
                keys: keys.into_iter().collect(),
                fetched_at: None,
            }),
            refresh: Mutex::new(()),
            refetch_interval: JWKS_REFETCH_INTERVAL,
            fetches: std::sync::atomic::AtomicU64::new(0),
            enabled: true,
        }
    }

    /// The issuer, with no `/` at the end. Empty with no issuer.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// The discovery document that [`Self::discover`] fetched at startup
    /// (KAIROS-T-0613). `/api/config` and the token relay use it, so they do
    /// not fetch it again. `None` with no discovery.
    pub fn discovery_document(&self) -> Option<&serde_json::Value> {
        self.discovery.as_ref()
    }

    /// The JWKS fetches of this instance, the fetch at startup included.
    pub fn jwks_fetches(&self) -> u64 {
        std::sync::atomic::AtomicU64::load(&self.fetches, std::sync::atomic::Ordering::Relaxed)
    }

    /// Fetch the JWKS and replace the cache with its RSA keys.
    ///
    /// KAIROS-T-0613: the time of the fetch is kept when the fetch fails
    /// too, so an issuer that is down is asked once per interval, not once
    /// per request.
    async fn refresh_keys(&self) -> Result<(), VerifyError> {
        let Some(jwks_uri) = &self.jwks_uri else {
            return Ok(()); // static-key instance: nothing to refresh
        };
        self.fetches
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let fetched = self.fetch_keys(jwks_uri).await;
        let mut set = self.keys.write().await;
        set.fetched_at = Some(Instant::now());
        set.keys = fetched?;
        Ok(())
    }

    /// The RSA keys of the JWKS at `jwks_uri`.
    async fn fetch_keys(
        &self,
        jwks_uri: &str,
    ) -> Result<HashMap<String, DecodingKey>, VerifyError> {
        let doc: JwksDoc = self
            .http
            .get(jwks_uri)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| VerifyError::KeyFetch(format!("fetching {jwks_uri}: {e}")))?
            .json()
            .await
            .map_err(|e| VerifyError::KeyFetch(format!("parsing JWKS: {e}")))?;

        let mut fresh = HashMap::new();
        for key in doc.keys {
            let (Some(kid), Some(n), Some(e)) = (key.kid, key.n, key.e) else {
                continue;
            };
            if key.kty != "RSA" {
                continue;
            }
            match DecodingKey::from_rsa_components(&n, &e) {
                Ok(decoding_key) => {
                    fresh.insert(kid, decoding_key);
                }
                Err(e) => {
                    tracing::warn!(kid, error = %e, "skipping unparseable JWKS key");
                }
            }
        }
        if fresh.is_empty() {
            return Err(VerifyError::KeyFetch(format!(
                "JWKS at {jwks_uri} contains no usable RSA keys"
            )));
        }
        Ok(fresh)
    }

    /// What the cache knows of `kid`.
    async fn cached_key(&self, kid: &str) -> Cached {
        let set = self.keys.read().await;
        if let Some(key) = set.keys.get(kid) {
            return Cached::Key(key.clone());
        }
        match set.fetched_at {
            Some(at) if at.elapsed() < self.refetch_interval => Cached::Unknown,
            _ => Cached::Miss,
        }
    }

    /// Move the last fetch one refetch interval back, as if the interval
    /// had passed. The tests set the time of the last fetch and do not wait
    /// on the clock (KAIROS-T-0653).
    #[cfg(test)]
    async fn end_refetch_interval(&self) {
        let mut set = self.keys.write().await;
        let at = set.fetched_at.expect("a fetch to move back");
        set.fetched_at = Some(
            at.checked_sub(self.refetch_interval)
                .expect("an instant one interval back"),
        );
    }

    /// The decoding key for `kid`, refreshing the JWKS once (behind the
    /// stampede guard) if it is not cached and the last fetch is older than
    /// the refetch interval (KAIROS-T-0613).
    async fn key_for(&self, kid: &str) -> Result<Option<DecodingKey>, VerifyError> {
        match self.cached_key(kid).await {
            Cached::Key(key) => return Ok(Some(key)),
            Cached::Unknown => return Ok(None),
            Cached::Miss => {}
        }
        if self.jwks_uri.is_none() {
            return Ok(None);
        }
        let _guard = self.refresh.lock().await;
        // Re-check under the guard: a concurrent request may have already
        // refreshed while we waited.
        match self.cached_key(kid).await {
            Cached::Key(key) => return Ok(Some(key)),
            Cached::Unknown => return Ok(None),
            Cached::Miss => {}
        }
        self.refresh_keys().await?;
        Ok(self.keys.read().await.keys.get(kid).cloned())
    }

    /// Validate `token` (RS256 signature, `iss`, `aud`, `exp`) and return
    /// its claims.
    pub async fn verify(&self, token: &str) -> Result<TokenClaims, VerifyError> {
        if !self.enabled {
            return Err(VerifyError::NoIssuer);
        }
        let header = decode_header(token)?;
        let kid = header.kid.unwrap_or_default();
        let key = self
            .key_for(&kid)
            .await?
            .ok_or(VerifyError::UnknownKey { kid })?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[&self.issuer]);
        // Any listed audience validates (KAIROS-T-0055 allow-list).
        validation.set_audience(&self.audiences);
        // `exp` is validated by default (with the default leeway).

        Ok(decode::<TokenClaims>(token, &key, &validation)?.claims)
    }

    /// Check the ID token of a sign-in that Kairos itself started (#459), for
    /// the web client `client_id` and the `nonce` of that sign-in. Stricter
    /// than [`Self::verify`]: the audience must be the web client, not one of
    /// the accepted audiences, so the token of another app is refused.
    pub(crate) async fn verify_id_token(
        &self,
        token: &str,
        client_id: &str,
        nonce: &str,
    ) -> Result<TokenClaims, VerifyError> {
        #[derive(serde::Deserialize)]
        struct IdClaims {
            nonce: Option<String>,
            azp: Option<String>,
            #[serde(flatten)]
            person: TokenClaims,
        }
        if !self.enabled {
            return Err(VerifyError::NoIssuer);
        }
        let kid = decode_header(token)?.kid.unwrap_or_default();
        let key = self
            .key_for(&kid)
            .await?
            .ok_or(VerifyError::UnknownKey { kid })?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[&self.issuer]);
        validation.set_audience(&[client_id]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        let claims = decode::<IdClaims>(token, &key, &validation)?.claims;
        if claims.nonce.as_deref() != Some(nonce) || claims.azp.is_some_and(|azp| azp != client_id)
        {
            return Err(VerifyError::OtherSignIn);
        }
        Ok(claims.person)
    }
}

/// `Authorization: Bearer <token>` or [`VerifyError::MissingToken`].
pub(crate) fn bearer_token(req: &Request) -> Result<&str, VerifyError> {
    req.headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or(VerifyError::MissingToken)
}

/// JIT user provisioning (A-0010): upsert `public.users` keyed on
/// `external_id` = `sub`. No org membership is granted here, ever — that
/// is an explicit admin action on `organization_members`.
///
/// Fast path: when the row already matches the claims, this is one SELECT
/// and no write.
// KAIROS-T-0199: on every authenticated request, so it is worth a span of its own.
// `skip_all` because the claims carry an email and a subject and a span is
// telemetry that leaves the process — nothing here should ship a user's identity
// to a collector by accident.
#[tracing::instrument(
    name = "auth.jit_upsert",
    skip_all,
    fields(otel.kind = "client", db.system = "postgresql")
)]
pub(crate) async fn jit_upsert_user(
    state: &AppState,
    claims: &TokenClaims,
) -> Result<User, ApiError> {
    // KAIROS-T-0609: the row of this subject, read in the last minute. Used
    // only when it matches the claims; the upsert below would write the same
    // row. A changed claim takes the database path, which updates the row.
    if let Some(user) = state.auth_cache.subject(&claims.sub)
        && claims.email.as_deref() == Some(user.email.as_str())
        && claims.name.as_deref().unwrap_or(user.email.as_str()) == user.display_name
    {
        return Ok(user);
    }
    let user = jit_upsert_user_in_db(&state.pool, claims).await?;
    state
        .auth_cache
        .put_subject(claims.sub.clone(), user.clone());
    Ok(user)
}

/// The database part of [`jit_upsert_user`].
async fn jit_upsert_user_in_db(pool: &TenantPool, claims: &TokenClaims) -> Result<User, ApiError> {
    let email = claims
        .email
        .clone()
        .ok_or_else(|| ApiError::from(VerifyError::MissingEmail))?;
    let display_name = claims.name.clone().unwrap_or_else(|| email.clone());

    let mut conn = pool.public_conn().await.map_err(ApiError::internal)?;

    let existing: Option<User> = users::table
        .filter(users::external_id.eq(&claims.sub))
        .select(User::as_select())
        .first(&mut conn)
        .await
        .optional()
        .map_err(ApiError::internal)?;
    // KAIROS-T-0481: a system actor (the forge actor) is not a login. A token
    // whose subject names one is refused, and the row is not changed.
    if existing.as_ref().is_some_and(User::is_system) {
        return Err(ApiError::unauthorized(
            "The subject of the token is a system actor. A system actor cannot log in.",
        ));
    }
    // Whether a row for this subject exists, captured before the move below —
    // the adoption fallback must only run when there is none.
    let subject_is_known = existing.is_some();
    if let Some(user) = existing
        && user.email == email
        && user.display_name == display_name
    {
        return Ok(user);
    }

    // KAIROS-T-0197: adopt an existing row for this person rather than creating a
    // second one.
    //
    // The inbound SCIM join already has an email fallback, precisely so it links
    // to a JIT-created row instead of duplicating it. This direction had none, so
    // a user SCIM created with an `external_id` that is not the `sub` they later
    // present — which is every IdP that does not send `externalId` — logged in as
    // a DIFFERENT user, with none of the access provisioned for them. The admin
    // saw a provisioned member; the person was nobody.
    //
    // The trust boundary, decided deliberately and narrow: Kairos believes the
    // IdP when it asserts `email_verified`, and believes nothing otherwise. The
    // failure mode of a looser rule is not a duplicate row, it is one user
    // binding to another user's identity — an IdP that lets someone set an
    // unverified address would otherwise let them claim a provisioned account at
    // that address. An IdP that omits the claim falls through to creating a row,
    // which is exactly today's behaviour, so no deployment gets worse.
    //
    // Adopting UPDATES external_id to the presented sub, which is the point: the
    // next login takes the fast path above and this fallback never runs again for
    // them. Without that write it would run for ever.
    // Why a verified email is safe to bind on HERE, specifically: a deployment
    // has exactly ONE issuer (`OIDC_ISSUER_URL` is a single value, KAIROS-A-0016),
    // and an issuer will not verify the same address for two different accounts.
    // So within one Kairos, a verified email identifies one person. That argument
    // does not survive multiple issuers, and this code would have to change with
    // it — which is why it is written down rather than left implicit.
    //
    // The residual case this does NOT distinguish: a row carrying this email and
    // some other real `sub`. Under one issuer that should not arise, since a
    // subject is stable per person, and there is no field that would let us tell a
    // SCIM-created placeholder subject from a genuine one. Selected
    // earliest-created-first to match the inbound SCIM join's own tie-break, so at
    // least both directions agree about which row wins.
    // KAIROS-T-0784: Google's `hd` counts too (`TokenClaims::email_is_verified`).
    if !subject_is_known && claims.email_is_verified() {
        let adoptable: Option<Uuid> = users::table
            .filter(users::email.eq(&email))
            // KAIROS-T-0481: never adopt a system actor.
            .filter(users::kind.ne(kairos_db::models::public::USER_KIND_SYSTEM))
            .order(users::created_at.asc())
            .select(users::id)
            .first(&mut conn)
            .await
            .optional()
            .map_err(ApiError::internal)?;
        if let Some(id) = adoptable {
            // Re-key to the presented subject, so the next login takes the fast
            // path above and this never runs again for them. Without this write
            // the fallback would run for ever.
            let adopted: User = diesel::update(users::table.filter(users::id.eq(id)))
                .set((
                    users::external_id.eq(&claims.sub),
                    users::display_name.eq(&display_name),
                    users::updated_at.eq(diesel::dsl::now),
                ))
                .returning(User::as_returning())
                .get_result(&mut conn)
                .await
                .map_err(ApiError::internal)?;
            tracing::info!(
                user_id = %adopted.id,
                "KAIROS-T-0197: adopted an existing row on a verified email rather \
                 than creating a second identity"
            );
            return Ok(adopted);
        }
    }

    // Concurrent upserts of one subject can also deadlock: each one waits on
    // the other's entry in one of the two unique indexes (`external_id`,
    // `user_name`), and Postgres aborts one with "deadlock detected"
    // (SQLSTATE 40P01). The other one commits, so the same statement run
    // again meets that row, as a conflict to update or as the unique
    // violation below. A few tries are enough: one round of first logins has
    // one winner.
    const TRIES: usize = 3;
    let mut tries = 0;
    let inserted = loop {
        tries += 1;
        let result = diesel::insert_into(users::table)
            .values(NewUser {
                external_id: claims.sub.clone(),
                // JIT has no SCIM payload to take a `userName` from, so it takes
                // the subject — which is exactly what SCIM served as `userName`
                // before KAIROS-T-0184 split the two, so a JIT user looks
                // unchanged. It is also unique for free, since `external_id` is.
                user_name: claims.sub.clone(),
                email: email.clone(),
                display_name: display_name.clone(),
            })
            .on_conflict(users::external_id)
            .do_update()
            .set((
                users::email.eq(excluded(users::email)),
                users::display_name.eq(excluded(users::display_name)),
                users::updated_at.eq(diesel::dsl::now),
            ))
            .returning(User::as_returning())
            .get_result(&mut conn)
            .await;
        match result {
            Err(ref e) if tries < TRIES && is_deadlock(e) => continue,
            other => break other,
        }
    };

    // A first login sends several requests at once, and each misses the SELECT
    // above and inserts. `ON CONFLICT (external_id)` arbitrates on external_id
    // only: a concurrent insert of the same subject can trip the `user_name`
    // unique index first, which Postgres raises as an error rather than a
    // conflict to update. The row the other request wrote is the one this one
    // wanted, so read it.
    match inserted {
        Err(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            _,
        )) => users::table
            .filter(users::external_id.eq(&claims.sub))
            .select(User::as_select())
            .first(&mut conn)
            .await
            .map_err(ApiError::internal),
        other => other.map_err(ApiError::internal),
    }
}

/// Whether Postgres aborted the statement to break a deadlock (SQLSTATE
/// 40P01). Diesel has no kind for it, so the text decides.
fn is_deadlock(e: &diesel::result::Error) -> bool {
    matches!(e, diesel::result::Error::DatabaseError(_, info)
        if info.message().contains("deadlock detected"))
}

/// The auth layer: validate the bearer token, JIT-upsert the user, insert
/// [`AuthContext`]. Runs BEFORE tenant resolution (A-0010).
///
/// Two credential kinds are accepted (KAIROS-A-0017): an OIDC JWT (human,
/// validated via JWKS + JIT-provisioned) or a `kairos_sk_…` service-account
/// **API key**. A `kairos_sk_` bearer always takes the key path — an invalid
/// one is a uniform 401, it never falls through to OIDC — and pins its own
/// tenant for [`super::tenant::require_tenant`] via [`ApiKeyTenant`]. Both
/// kinds produce the same [`AuthContext`], so everything downstream (tenant,
/// ABAC, MCP) is identical.
pub async fn require_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = match bearer_token(&req) {
        Ok(token) => token.to_string(),
        Err(missing) => {
            // KAIROS-T-0327: no `Authorization` header — the GUI after a
            // reload sends the HttpOnly session cookie of a password login.
            // A bearer always wins, so this branch never meets the CLI, an
            // agent or an API key.
            let Some(cookie) = crate::session_cookie::token(req.headers())
                .filter(|t| crate::local_auth::is_session_token(t))
            else {
                return Err(missing.into());
            };
            if crate::session_cookie::needs_origin_check(req.method(), req.headers())
                && !crate::session_cookie::from_kairos_origin(
                    req.headers(),
                    state.config.public_url.as_deref(),
                    state.config.trusted_proxy,
                )
            {
                return Err(ApiError::forbidden(
                    "The request has the session cookie, but it does not come from the \
                     Kairos page. Send the request from Kairos, or send the session as a \
                     bearer.",
                ));
            }
            let auth = crate::login::authenticate_session(&state, &cookie).await?;
            req.extensions_mut().insert(auth);
            return Ok(next.run(req).await);
        }
    };

    // Service-account API key (KAIROS-T-0058): resolves to a user principal +
    // its tenant, with the same AuthContext shape as the OIDC path.
    if crate::service_accounts::auth::is_api_key(&token) {
        // KAIROS-T-0609: a key accepted in the last minute is in the cache.
        // A hit skips the throttle read too: the throttle stops guessing,
        // and a cached key was not guessed (`crate::auth_cache`).
        let hash = crate::service_accounts::auth::hash_key(&token);
        if let Some(cached) = state.auth_cache.key(&hash) {
            req.extensions_mut().insert(cached.auth);
            req.extensions_mut()
                .insert(crate::service_accounts::auth::ApiKeyTenant {
                    slug: cached.slug,
                    org_id: cached.org_id,
                });
            return Ok(next.run(req).await);
        }
        // KAIROS-T-0539. Counted by the KEY, and by the source at a second,
        // higher limit. Never by the key's tenant slug: the slug is not a secret
        // and every client of an org shares it. A stale key in a loop locks
        // itself out, not the other keys behind the same address; a flood of
        // different keys still locks the address. The check stays before the
        // key lookup, so a locked-out caller costs one read.
        let source = crate::rate_limit::client_addr(&req, state.config.trusted_proxy);
        let mut attempt = crate::rate_limit::Attempt::api_key(&state, source, &token);
        if let Some(refused) = attempt.refuse_if_locked_out().await {
            return Ok(refused);
        }
        let (auth, tenant) =
            match crate::service_accounts::auth::authenticate_api_key(&state, &token).await {
                Ok(resolved) => {
                    attempt.succeeded().await;
                    resolved
                }
                Err(e) => {
                    attempt.failed().await;
                    return Err(e);
                }
            };
        req.extensions_mut().insert(auth);
        req.extensions_mut().insert(tenant);
        return Ok(next.run(req).await);
    }

    // Local session bearer (KAIROS-T-0203): the THIRD branch, and its position is
    // deliberate. Both local branches are cheap local checks — a prefix, then one
    // indexed lookup — and the OIDC path may touch the network for JWKS, so the
    // cheap ones go first. Equally deliberate: an unrecognised token shape falls
    // through to OIDC, so nothing that authenticates today stops working when local
    // auth is switched on.
    if crate::local_auth::is_session_token(&token) {
        let auth = crate::login::authenticate_session(&state, &token).await?;
        req.extensions_mut().insert(auth);
        return Ok(next.run(req).await);
    }

    // #459: the token of an MCP client works on `/mcp` only, and
    // `crate::oauth::bearer` takes it there before this layer.
    if state.config.mcp_oauth && crate::oauth::secret::is_access_token(&token) {
        return Err(ApiError::unauthorized(
            "The token of an MCP client works on /mcp only. Log in, or use an API key.",
        ));
    }

    let claims = state.auth.verify(&token).await?;
    let user = jit_upsert_user(&state, &claims).await?;

    req.extensions_mut().insert(AuthContext {
        user_id: user.id,
        external_id: user.external_id,
        email: user.email,
        display_name: user.display_name,
        email_verified: claims.email_is_verified(),
        agent_key: None,
        key_scope: None,
    });
    Ok(next.run(req).await)
}

#[cfg(test)]
mod tests {
    //! Offline validation-branch tests: mint RS256 tokens with a throwaway
    //! test-only RSA key (generated for this test file, never used
    //! anywhere else) and check each rejection path. The live-Dex
    //! integration test (`tests/middleware.rs`) covers the JWKS/discovery
    //! path with real issuer keys.

    use jsonwebtoken::{EncodingKey, Header, encode};

    use super::*;

    /// Throwaway RSA keypair for minting test tokens. NOT a secret — it
    /// exists only so unit tests can exercise expiry/audience/issuer
    /// rejection without an IdP.
    const TEST_RSA_PRIVATE_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIIEvAIBADANBgkqhkiG9w0BAQEFAASCBKYwggSiAgEAAoIBAQDaApB1M6cw9PzP
IrNuPJ2XeX2G0Ue+jT1qRlNhEI0ZX/HQes4fbs6JVty8v/Vk4oi/rdt+CcZjEqan
vgw282qDor4etOXmdxxOCwJo39MvohJ/fFqwgIHPjnVfCMzyp7NJ6TXPAbNbQ7ML
uXvFxDO6ke4X1WGrOlj0uCpXz7YpDL/yvAfn6vefiV7SDO4NmBu8Ef8YWNYXnksm
uYwm+3rWJJ0ufuYSrhjAXVSRFqOn+xHWJpoOdMm5HdHZLjqIPcMUxutk+DK76wLi
pxa6sRAFYqJPOS33WB7YdLyONhnI9HG6iNKqVAxuGVwlZhcRaN8RweCjVnwjD/hP
FTugPOPpAgMBAAECggEAC8afrvT/TvGsxjOFpaq4iHoTgbjEO1K9woPR9ShDtt8r
3KsFf0Uo+toqSjfENZLW+COX+5LjmG5leiIV3tH/KuUbh+UVlgFREhYeJzQP4D7M
6P36mBYY7PEw/dUn3OOaF5/1PB1HZuKdRUDboq8abDV9uuPXxrv8GhvojZ22pTjl
e5KPEI5O8p93PfsJMr9UXS49kWjtyfRCR+9lvEBUp8BD3bWJJmesKh92nG10Xydg
kvxWlMYfxCquhjqbP4aJThzH9rp8ZdrfTQFxFab8tEiUzflyGxi6a7pbZF0Jfq7M
r1ZqXiY1Oz7Bru/Z2q1ovEhEM459G+Gt52uHZzkgAQKBgQD/lEqSguoFgdzS7mhc
31nVmXXts1nLtsmv2jrxON0uRy+22ItVv3G8yEZdWFBz/SFDe0gfY7kwazDHF4il
cF9oqlKVFKJALJYcos6NOGrHmOTsQh/brq3HGpvHu3rAw5ElRxYTZFY4urRz9Uuf
hHehDwaeJyGrTCQlMFgDWKoq6QKBgQDaXnCwd/708PPcM1C9Ty5tukkjpL5NkZF6
4xSc+vxjsZoZGoz0/mvm+doquAvXZbwICYT7mVNsl4L56cXfkc9AVcQGOQRwE5Qq
PFIqsf+IHW25DFuOs30bipdbUNIQuZQ68MPoTurHvFy9ixxvRK3ixQuj+v/VAdHz
cDVZoqdRAQKBgEfId7V0zZPkaIhZ67gCB3JF2uh7UkI0QauBiMKNrRm9ZrpdUa0w
yxoxygmXr2kUdI5GhvhCAxaFVLrmcju9Nx7nj7BNjlCl9TdvxsHFUcBjwhBVdis2
gZqFb7GGh7CyfQbSU3H44Xqnfd1/zNCt3QfAd6Rd60f4Z8KGNIIkGg9ZAoGAbPno
fwjDYfXFnUS2rGMRpozq5zDWD9vvoEYnCVhwEEiXwKNxaOp3auORrvP+ZNZOiixG
A1G3QmAyawnxR+t6ZH7ovrpBrrT2okVMNCZ0gbc+BLVYE9UbQF1fv6CL1PDoOqng
+tQ3cspb9fOwkw7RQHRZpNIkTmcEIdsDpOH5YgECgYAZbx25qX7MvEwssMmTg67y
0METTxWaHyZRLrg8X4odU9MJjG37IORflfIl3JS4iYUFxC8D8+rd4oemf46DCBW5
646V0NUC3fgJXsnmEmvxnHhtFvaPpjeJs3iQD0ClrsvXdhxMmR93/DmMPj4hKvHR
vJCSNfFyiVNn48WmuL9w2w==
-----END PRIVATE KEY-----";

    const TEST_RSA_PUBLIC_PEM: &str = "-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA2gKQdTOnMPT8zyKzbjyd
l3l9htFHvo09akZTYRCNGV/x0HrOH27OiVbcvL/1ZOKIv63bfgnGYxKmp74MNvNq
g6K+HrTl5nccTgsCaN/TL6ISf3xasICBz451XwjM8qezSek1zwGzW0OzC7l7xcQz
upHuF9VhqzpY9LgqV8+2KQy/8rwH5+r3n4le0gzuDZgbvBH/GFjWF55LJrmMJvt6
1iSdLn7mEq4YwF1UkRajp/sR1iaaDnTJuR3R2S46iD3DFMbrZPgyu+sC4qcWurEQ
BWKiTzkt91ge2HS8jjYZyPRxuojSqlQMbhlcJWYXEWjfEcHgo1Z8Iw/4TxU7oDzj
6QIDAQAB
-----END PUBLIC KEY-----";

    const ISSUER: &str = "http://issuer.test";
    const AUDIENCE: &str = "kairos-test";
    const KID: &str = "test-key";

    fn authenticator() -> Authenticator {
        let key = DecodingKey::from_rsa_pem(TEST_RSA_PUBLIC_PEM.as_bytes()).expect("public pem");
        Authenticator::with_static_keys(ISSUER, AUDIENCE, [(KID.to_string(), key)])
    }

    #[derive(serde::Serialize)]
    struct MintClaims<'a> {
        iss: &'a str,
        aud: &'a str,
        sub: &'a str,
        exp: i64,
        email: &'a str,
        name: &'a str,
    }

    fn mint(iss: &str, aud: &str, exp: i64, kid: Option<&str>) -> String {
        let claims = MintClaims {
            iss,
            aud,
            sub: "test-subject",
            exp,
            email: "test@kairos.test",
            name: "Test User",
        };
        let mut header = Header::new(Algorithm::RS256);
        header.kid = kid.map(str::to_string);
        let key = EncodingKey::from_rsa_pem(TEST_RSA_PRIVATE_PEM.as_bytes()).expect("private pem");
        encode(&header, &claims, &key).expect("minting token")
    }

    fn future_exp() -> i64 {
        (chrono_now() + 3600) as i64
    }

    fn chrono_now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs()
    }

    /// #459: the ID token of a sign-in is for the web client and its nonce.
    #[tokio::test]
    async fn an_id_token_is_for_one_client_and_one_sign_in() {
        let key = EncodingKey::from_rsa_pem(TEST_RSA_PRIVATE_PEM.as_bytes()).expect("private pem");
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(KID.to_string());
        let mint = |change: fn(&mut serde_json::Value)| {
            let mut claims = serde_json::json!({
                "iss": ISSUER, "aud": "kairos-web", "sub": "robin", "exp": future_exp(),
                "email": "robin@kairos.test", "email_verified": "true", "nonce": "n1",
            });
            change(&mut claims);
            encode(&header, &claims, &key).expect("minting token")
        };
        let auth = authenticator();
        let good = mint(|_| {});
        let claims = auth
            .verify_id_token(&good, "kairos-web", "n1")
            .await
            .expect("accepted");
        assert_eq!(claims.sub, "robin");
        assert!(claims.email_is_verified());
        auth.verify_id_token(
            &mint(|c| c["aud"] = serde_json::json!(["other", "kairos-web"])),
            "kairos-web",
            "n1",
        )
        .await
        .expect("one of its audiences is the client");

        type Change = fn(&mut serde_json::Value);
        let bad: [(&str, Change); 7] = [
            ("nonce", |c| c["nonce"] = "n2".into()),
            ("no nonce", |c| {
                c.as_object_mut().expect("claims").remove("nonce");
            }),
            // An audience that `verify` accepts for a bearer.
            ("aud", |c| c["aud"] = AUDIENCE.into()),
            ("no aud", |c| {
                c.as_object_mut().expect("claims").remove("aud");
            }),
            ("azp", |c| c["azp"] = "other".into()),
            ("iss", |c| c["iss"] = "http://evil.test".into()),
            ("exp", |c| c["exp"] = 1.into()),
        ];
        for (name, change) in bad {
            let refused = auth
                .verify_id_token(&mint(change), "kairos-web", "n1")
                .await;
            assert!(refused.is_err(), "{name}");
        }
    }

    #[tokio::test]
    async fn valid_token_yields_claims() {
        let claims = authenticator()
            .verify(&mint(ISSUER, AUDIENCE, future_exp(), Some(KID)))
            .await
            .expect("valid token accepted");
        assert_eq!(claims.sub, "test-subject");
        assert_eq!(claims.email.as_deref(), Some("test@kairos.test"));
        assert_eq!(claims.name.as_deref(), Some("Test User"));
    }

    #[tokio::test]
    async fn expired_token_is_rejected() {
        let expired = (chrono_now() as i64) - 3600; // beyond default leeway
        let err = authenticator()
            .verify(&mint(ISSUER, AUDIENCE, expired, Some(KID)))
            .await
            .expect_err("expired token rejected");
        assert!(matches!(
            err,
            VerifyError::Invalid(ref e)
                if *e.kind() == jsonwebtoken::errors::ErrorKind::ExpiredSignature
        ));
        // KAIROS-T-0697: the reason in Kairos words.
        assert_eq!(
            err.to_string(),
            "The token is not correct: it has expired. Log in again."
        );
    }

    #[tokio::test]
    async fn wrong_audience_is_rejected() {
        let err = authenticator()
            .verify(&mint(ISSUER, "some-other-client", future_exp(), Some(KID)))
            .await
            .expect_err("wrong-aud token rejected");
        assert!(matches!(
            err,
            VerifyError::Invalid(ref e)
                if *e.kind() == jsonwebtoken::errors::ErrorKind::InvalidAudience
        ));
        assert_eq!(
            err.to_string(),
            "The token is not correct: its audience (aud) is not this deployment. Log in again."
        );
    }

    /// KAIROS-T-0055: `OIDC_AUDIENCE` as a comma-separated list — a token
    /// carrying ANY listed audience validates; an unlisted one is rejected
    /// with the same invalid-audience error as always. Google-style
    /// per-client audiences (GUI + CLI + service accounts) need this.
    #[tokio::test]
    async fn any_listed_audience_validates_and_unlisted_is_rejected() {
        let key = DecodingKey::from_rsa_pem(TEST_RSA_PUBLIC_PEM.as_bytes()).expect("public pem");
        let auth = Authenticator::with_static_keys(
            ISSUER,
            "kairos-web, kairos-cli,kairos-svc",
            [(KID.to_string(), key)],
        );

        for listed in ["kairos-web", "kairos-cli", "kairos-svc"] {
            auth.verify(&mint(ISSUER, listed, future_exp(), Some(KID)))
                .await
                .unwrap_or_else(|e| panic!("listed audience {listed:?} accepted: {e}"));
        }

        let err = auth
            .verify(&mint(ISSUER, "some-other-client", future_exp(), Some(KID)))
            .await
            .expect_err("unlisted audience rejected");
        assert!(matches!(
            err,
            VerifyError::Invalid(ref e)
                if *e.kind() == jsonwebtoken::errors::ErrorKind::InvalidAudience
        ));
    }

    /// KAIROS-T-0055: single-value backward compat is the default test
    /// fixture ([`authenticator`] passes one audience); this locks the
    /// parsing itself — trimming, blank-entry dropping, and the
    /// effectively-empty case the constructors must treat as fatal.
    #[test]
    fn audience_parsing_handles_lists_and_blanks() {
        assert_eq!(parse_audiences("kairos-cli"), vec!["kairos-cli"]);
        assert_eq!(
            parse_audiences(" a ,, b ,"),
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(parse_audiences(" , ,").is_empty());
        assert!(parse_audiences("").is_empty());
    }

    #[tokio::test]
    async fn wrong_issuer_is_rejected() {
        let err = authenticator()
            .verify(&mint("http://evil.test", AUDIENCE, future_exp(), Some(KID)))
            .await
            .expect_err("wrong-iss token rejected");
        assert!(matches!(
            err,
            VerifyError::Invalid(ref e)
                if *e.kind() == jsonwebtoken::errors::ErrorKind::InvalidIssuer
        ));
    }

    #[tokio::test]
    async fn unknown_kid_is_rejected() {
        let err = authenticator()
            .verify(&mint(ISSUER, AUDIENCE, future_exp(), Some("rotated-away")))
            .await
            .expect_err("unknown-kid token rejected");
        assert!(matches!(err, VerifyError::UnknownKey { ref kid } if kid == "rotated-away"));
    }

    #[tokio::test]
    async fn garbage_token_is_rejected() {
        let err = authenticator()
            .verify("not.a.jwt")
            .await
            .expect_err("garbage rejected");
        assert!(matches!(err, VerifyError::Invalid(_)));
    }

    /// KAIROS-T-0054: the middleware is issuer/token-kind agnostic — it
    /// validates ANY RS256 JWT carrying the configured `iss`/`aud`. A
    /// Google-shaped **ID token** (`iss = https://accounts.google.com`,
    /// `aud = <client id>`) therefore validates, while Google's **opaque
    /// access token** (`ya29.…`, not a JWT) is rejected. This is exactly why
    /// `KAIROS_API_BEARER=id_token` makes the GUI/CLI send the id_token: the
    /// server needs no Google-specific code, only a validatable JWT.
    #[tokio::test]
    async fn google_shaped_id_token_validates_and_opaque_access_token_is_rejected() {
        const GOOGLE_ISSUER: &str = "https://accounts.google.com";
        const GOOGLE_CLIENT_ID: &str = "123456789.apps.googleusercontent.com";
        let key = DecodingKey::from_rsa_pem(TEST_RSA_PUBLIC_PEM.as_bytes()).expect("public pem");
        let auth = Authenticator::with_static_keys(
            GOOGLE_ISSUER,
            GOOGLE_CLIENT_ID,
            [(KID.to_string(), key)],
        );

        // A Google ID token is a signed RS256 JWT — it validates.
        let id_token = mint(GOOGLE_ISSUER, GOOGLE_CLIENT_ID, future_exp(), Some(KID));
        let claims = auth.verify(&id_token).await.expect("id token accepted");
        assert_eq!(claims.email.as_deref(), Some("test@kairos.test"));

        // A Google access token is opaque (`ya29.…`), not a JWT — rejected.
        let opaque = "ya29.a0AfB_byC3xampleOpaqueAccessTokenNotAJwt";
        let err = auth
            .verify(opaque)
            .await
            .expect_err("opaque access token rejected");
        assert!(matches!(err, VerifyError::Invalid(_)));
    }

    #[test]
    fn verify_errors_map_to_401_envelope() {
        let api: ApiError = VerifyError::MissingToken.into();
        assert_eq!(api.status, axum::http::StatusCode::UNAUTHORIZED);
        assert_eq!(api.code, "UNAUTHORIZED");
    }

    // ---------------------------------------------------------------------
    // KAIROS-T-0197: the trust boundary of the login-side email fallback.
    //
    // Dex always sends `email_verified: true`, so the integration test can only
    // exercise the path where the fallback FIRES. These cover the half that
    // matters more: every input on which it must NOT fire.
    //
    // The fallback's condition is `claims.email_verified == Some(true)`, so what
    // is really being tested is that nothing other than a literal true
    // deserializes to `Some(true)` — because the cost of a false positive here is
    // one person binding to another person's identity.

    fn claims_from(json: serde_json::Value) -> Result<TokenClaims, serde_json::Error> {
        serde_json::from_value(json)
    }

    #[test]
    fn a_literal_true_is_the_only_thing_that_verifies_an_email() {
        let verified = |value: serde_json::Value| -> Option<bool> {
            claims_from(serde_json::json!({
                "sub": "s", "email": "a@b.test", "email_verified": value
            }))
            .expect("claims parse")
            .email_verified
        };

        // The two spellings a real IdP uses.
        assert_eq!(verified(serde_json::json!(true)), Some(true));
        assert_eq!(verified(serde_json::json!("true")), Some(true));
        assert_eq!(verified(serde_json::json!("TRUE")), Some(true));

        // Explicitly not verified.
        assert_eq!(verified(serde_json::json!(false)), Some(false));
        assert_eq!(verified(serde_json::json!("false")), Some(false));

        // Anything else is UNKNOWN, which the fallback treats as not verified.
        // Note `1` in particular: a truthy-looking value that must not verify.
        for junk in [
            serde_json::json!(1),
            serde_json::json!(0),
            serde_json::json!("yes"),
            serde_json::json!("1"),
            serde_json::json!(null),
            serde_json::json!({}),
            serde_json::json!([true]),
        ] {
            assert_eq!(
                verified(junk.clone()),
                None,
                "{junk} must not read as a verified email"
            );
        }
    }

    #[test]
    fn an_absent_email_verified_is_not_a_verified_email() {
        // The common case for an IdP that simply does not send the claim. It must
        // parse — refusing the token would lock out every such deployment — and
        // it must not verify.
        let claims = claims_from(serde_json::json!({ "sub": "s", "email": "a@b.test" }))
            .expect("a token without email_verified must still parse");
        assert_eq!(claims.email_verified, None);
    }

    /// KAIROS-T-0784: Google's `hd` of the domain of the email verifies it;
    /// a different domain, no `hd`, or an `hd` of another issuer does not.
    #[test]
    fn a_google_hd_of_the_email_domain_verifies_the_email() {
        let google = |hd: Option<&str>, email: &str| {
            claims_from(serde_json::json!({
                "sub": "s", "email": email, "iss": "https://accounts.google.com", "hd": hd
            }))
            .expect("claims")
        };
        assert!(google(Some("example.com"), "robin@example.com").email_is_verified());
        assert!(google(Some("Example.COM"), "robin@example.com").email_is_verified());
        assert!(!google(Some("other.com"), "robin@example.com").email_is_verified());
        assert!(!google(None, "robin@example.com").email_is_verified());
        let other = claims_from(serde_json::json!({
            "sub": "s", "email": "robin@example.com", "iss": "https://idp.example.test", "hd": "example.com"
        }))
        .expect("claims");
        assert!(!other.email_is_verified(), "hd of another issuer");
        let verified = claims_from(serde_json::json!({
            "sub": "s", "email": "robin@example.com", "email_verified": true
        }))
        .expect("claims");
        assert!(verified.email_is_verified());
    }

    #[test]
    fn an_unparseable_email_verified_does_not_reject_the_token() {
        // The reason lenient_bool exists. A strict Option<bool> would fail the
        // WHOLE token here, so one IdP's spelling of a claim Kairos barely uses
        // would mean nobody at that company can log in at all. Failing closed on
        // the claim beats failing closed on the login.
        let claims = claims_from(serde_json::json!({
            "sub": "s", "email": "a@b.test", "email_verified": { "nested": "nonsense" }
        }))
        .expect("an odd email_verified must not reject the token");
        assert_eq!(claims.email_verified, None);
        assert_eq!(claims.sub, "s");
    }

    // ---------------------------------------------------------------------
    // KAIROS-T-0613: one JWKS fetch per interval, and the unknown kid.
    // A stub issuer on a local port counts the fetches of its JWKS. The
    // interval is the 60 s of production, and a test ends it with
    // `end_refetch_interval`, not a sleep (KAIROS-T-0653).

    /// The modulus of [`TEST_RSA_PUBLIC_PEM`], base64url, for a JWKS.
    const TEST_RSA_N: &str = "2gKQdTOnMPT8zyKzbjydl3l9htFHvo09akZTYRCNGV_x0HrOH27OiVbcvL_1ZOKIv63bfgnGYxKmp74MNvNqg6K-HrTl5nccTgsCaN_TL6ISf3xasICBz451XwjM8qezSek1zwGzW0OzC7l7xcQzupHuF9VhqzpY9LgqV8-2KQy_8rwH5-r3n4le0gzuDZgbvBH_GFjWF55LJrmMJvt61iSdLn7mEq4YwF1UkRajp_sR1iaaDnTJuR3R2S46iD3DFMbrZPgyu-sC4qcWurEQBWKiTzkt91ge2HS8jjYZyPRxuojSqlQMbhlcJWYXEWjfEcHgo1Z8Iw_4TxU7oDzj6Q";

    /// A stub issuer: its URL, the kids of its JWKS (a test can change
    /// them), and the count of the JWKS requests it served.
    struct StubIssuer {
        url: String,
        kids: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        jwks_hits: std::sync::Arc<std::sync::atomic::AtomicU64>,
    }

    impl StubIssuer {
        fn hits(&self) -> u64 {
            std::sync::atomic::AtomicU64::load(&self.jwks_hits, std::sync::atomic::Ordering::SeqCst)
        }
    }

    async fn stub_issuer(kids: &[&str]) -> StubIssuer {
        use axum::routing::get;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let kids = std::sync::Arc::new(std::sync::Mutex::new(
            kids.iter().map(|k| k.to_string()).collect::<Vec<_>>(),
        ));
        let jwks_hits = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let discovery = serde_json::json!({
            "issuer": url,
            "jwks_uri": format!("{url}/jwks"),
            "authorization_endpoint": format!("{url}/auth"),
            "token_endpoint": format!("{url}/token"),
        });
        let (served_kids, hits) = (kids.clone(), jwks_hits.clone());
        let app = axum::Router::new()
            .route(
                "/.well-known/openid-configuration",
                get(move || async move { axum::Json(discovery) }),
            )
            .route(
                "/jwks",
                get(move || async move {
                    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let keys: Vec<_> = served_kids
                        .lock()
                        .expect("kids")
                        .iter()
                        .map(|kid| {
                            serde_json::json!({
                                "kty": "RSA", "kid": kid, "n": TEST_RSA_N, "e": "AQAB"
                            })
                        })
                        .collect();
                    axum::Json(serde_json::json!({ "keys": keys }))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        StubIssuer {
            url,
            kids,
            jwks_hits,
        }
    }

    /// A flood of unknown kids, as many requests at once.
    async fn flood(auth: &Authenticator, issuer: &str, count: usize) {
        let tokens: Vec<String> = (0..count)
            .map(|i| mint(issuer, AUDIENCE, future_exp(), Some(&format!("random-{i}"))))
            .collect();
        let results = futures_util::future::join_all(tokens.iter().map(|t| auth.verify(t))).await;
        for result in results {
            assert!(
                matches!(result, Err(VerifyError::UnknownKey { .. })),
                "an unknown kid is refused: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_flood_of_unknown_kids_makes_one_jwks_fetch() {
        let stub = stub_issuer(&[KID]).await;
        let auth = Authenticator::discover(&stub.url, AUDIENCE)
            .await
            .expect("discovery against the stub");
        assert_eq!(stub.hits(), 1, "the startup fetches the JWKS once");

        // In the interval after the startup fetch: no fetch at all.
        flood(&auth, &stub.url, 50).await;
        assert_eq!(stub.hits(), 1, "no fetch in the interval");

        // After the interval: the flood makes one fetch, not fifty.
        auth.end_refetch_interval().await;
        flood(&auth, &stub.url, 50).await;
        assert_eq!(stub.hits(), 2, "one fetch for the whole flood");
        assert_eq!(auth.jwks_fetches(), 2);

        // A known kid needs no fetch.
        auth.verify(&mint(&stub.url, AUDIENCE, future_exp(), Some(KID)))
            .await
            .expect("the known key validates");
        assert_eq!(stub.hits(), 2);
    }

    #[tokio::test]
    async fn an_unknown_kid_stays_unknown_until_the_interval_ends() {
        let stub = stub_issuer(&[KID]).await;
        let auth = Authenticator::discover(&stub.url, AUDIENCE)
            .await
            .expect("discovery against the stub");
        let rotated = mint(&stub.url, AUDIENCE, future_exp(), Some("rotated-in"));

        // The issuer rotates a key in after the startup fetch. In the
        // interval the kid is unknown, and the server does not ask.
        stub.kids
            .lock()
            .expect("kids")
            .push("rotated-in".to_string());
        for _ in 0..5 {
            let err = auth
                .verify(&rotated)
                .await
                .expect_err("unknown in the interval");
            assert!(matches!(err, VerifyError::UnknownKey { ref kid } if kid == "rotated-in"));
        }
        assert_eq!(
            stub.hits(),
            1,
            "an unknown kid makes no fetch in the interval"
        );

        // After the interval, one fetch finds the new key.
        auth.end_refetch_interval().await;
        auth.verify(&rotated)
            .await
            .expect("the rotated key is found after the interval");
        assert_eq!(stub.hits(), 2);
        auth.verify(&rotated).await.expect("cached now");
        assert_eq!(stub.hits(), 2);
    }

    #[tokio::test]
    async fn the_discovery_document_of_the_startup_is_kept() {
        let stub = stub_issuer(&[KID]).await;
        let auth = Authenticator::discover(&stub.url, AUDIENCE)
            .await
            .expect("discovery against the stub");
        let doc = auth.discovery_document().expect("a document");
        assert_eq!(doc["token_endpoint"], format!("{}/token", stub.url));
        assert_eq!(auth.issuer(), stub.url);
        assert!(authenticator().discovery_document().is_none());
    }
}
