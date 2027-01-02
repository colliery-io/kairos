//! The OAuth/OIDC plumbing for `kairos login` (KAIROS-A-0010):
//!
//! 1. **Issuer discovery** — the deployment's RFC 9728 protected-resource
//!    metadata (`/.well-known/oauth-protected-resource/mcp`, the same
//!    document MCP clients use) names the `authorization_servers`.
//! 2. **OIDC discovery** — `{issuer}/.well-known/openid-configuration`
//!    yields the `device_authorization_endpoint` and `token_endpoint`.
//! 3. **Device Authorization Grant** (RFC 8628) — start the grant, print
//!    the verification URI + user code, poll the token endpoint honoring
//!    `interval`/`slow_down`.
//! 4. **Refresh grant** — trade a refresh token for a new access token.

use serde::{Deserialize, Serialize};

use crate::error::CliError;

/// The scopes requested at login: identity claims + `offline_access` for
/// a refresh token.
pub const SCOPES: &str = "openid profile email offline_access";

/// Which OIDC token the CLI caches and sends as the `/api` bearer
/// (KAIROS-T-0054). `access_token` (default) suits Dex/Keycloak and any
/// issuer that mints JWT access tokens; `id_token` suits issuers whose
/// access token is opaque and unvalidatable by local JWKS — notably Google /
/// Google Workspace, whose `id_token` is a validatable RS256 JWT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiBearer {
    /// Send the OAuth `access_token`.
    #[default]
    #[value(name = "access_token")]
    AccessToken,
    /// Send the OIDC `id_token`.
    #[value(name = "id_token")]
    IdToken,
}

/// The path-suffixed RFC 9728 well-known document for the `/mcp` resource
/// (served unauthenticated by every Kairos deployment).
const PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource/mcp";

/// The endpoints the device flow needs, from OIDC discovery.
#[derive(Debug, Clone)]
pub struct IssuerEndpoints {
    pub token_endpoint: String,
    pub device_authorization_endpoint: String,
}

/// Why a call to the issuer gave nothing (KAIROS-T-0588). The refresh path
/// of [`crate::provider`] needs the difference: an issuer that the CLI
/// cannot reach is not a reason to log in again.
#[derive(Debug)]
pub enum IssuerError {
    /// The issuer gave no usable answer: a transport failure, or a 5xx.
    /// The text names the URL.
    Unreachable(String),
    /// The issuer answered and refused the call, or its answer was not
    /// readable. The text says what it answered.
    Refused(String),
}

impl From<IssuerError> for CliError {
    /// At login, both are a failure of the command (exit 1).
    fn from(err: IssuerError) -> Self {
        match err {
            IssuerError::Unreachable(text) | IssuerError::Refused(text) => CliError::Failure(text),
        }
    }
}

/// RFC 8628 device authorization response.
#[derive(Debug, Clone, Deserialize)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    /// Present when the issuer embeds the code in the URI (Dex does).
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    /// Seconds until the device code expires.
    pub expires_in: u64,
    /// Polling interval in seconds (RFC 8628 default: 5).
    #[serde(default)]
    pub interval: Option<u64>,
}

/// A successful token response (device grant or refresh grant).
#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    /// Present when the issuer granted the `openid` scope; the bearer when
    /// the deployment selects `id_token` (T-0054).
    #[serde(default)]
    pub id_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Access-token lifetime in seconds.
    pub expires_in: u64,
}

impl TokenResponse {
    /// The token to cache/send as the `/api` bearer for the given selection.
    /// `None` when `id_token` was selected but the issuer returned none — the
    /// caller turns that into a re-login instruction.
    pub fn bearer_for(&self, kind: ApiBearer) -> Option<&str> {
        match kind {
            ApiBearer::AccessToken => Some(&self.access_token),
            ApiBearer::IdToken => self.id_token.as_deref(),
        }
    }
}

/// One poll of the token endpoint, classified per RFC 8628 §3.5.
#[derive(Debug)]
pub enum PollOutcome {
    /// Tokens issued — the grant is complete.
    Token(TokenResponse),
    /// `authorization_pending` — keep polling at the current interval.
    Pending,
    /// `slow_down` — keep polling, adding 5 seconds to the interval.
    SlowDown,
    /// `access_denied` — the user declined the grant.
    Denied,
    /// `expired_token` — the device code expired before approval.
    Expired,
    /// Anything else — a fatal protocol error.
    Fatal(String),
}

/// Classify a token-endpoint poll response (pure; unit-tested).
pub fn classify_poll_response(status: u16, body: &str) -> PollOutcome {
    if (200..300).contains(&status) {
        return match serde_json::from_str::<TokenResponse>(body) {
            Ok(token) => PollOutcome::Token(token),
            Err(err) => PollOutcome::Fatal(format!(
                "The CLI cannot read the token response of the issuer: {err}."
            )),
        };
    }
    #[derive(Deserialize)]
    struct OAuthError {
        error: String,
        #[serde(default)]
        error_description: Option<String>,
    }
    match serde_json::from_str::<OAuthError>(body) {
        Ok(err) => match err.error.as_str() {
            "authorization_pending" => PollOutcome::Pending,
            "slow_down" => PollOutcome::SlowDown,
            "access_denied" => PollOutcome::Denied,
            "expired_token" => PollOutcome::Expired,
            other => PollOutcome::Fatal(format!(
                "The issuer did not accept the device grant: {other}{}",
                err.error_description
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default()
            )),
        },
        Err(_) => PollOutcome::Fatal(format!(
            "The token endpoint gave the status {status}: {body}"
        )),
    }
}

/// Discover the deployment's OIDC issuer from its RFC 9728
/// protected-resource metadata.
pub async fn discover_issuer(
    http: &reqwest::Client,
    deployment_url: &str,
) -> Result<String, CliError> {
    let metadata_url = format!("{deployment_url}{PROTECTED_RESOURCE_PATH}");
    let response = http.get(&metadata_url).send().await.map_err(|err| {
        CliError::Failure(format!(
            "The CLI cannot reach the deployment at {deployment_url}: {err}\n\
             Make sure that the URL is correct and that the network connection works."
        ))
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(CliError::Failure(format!(
            "The deployment did not give the OAuth protected-resource metadata \
             ({metadata_url} gave {status}).\n\
             Make sure that the URL is a Kairos deployment. To give the issuer directly, use \
             `--issuer <oidc-issuer-url>`."
        )));
    }
    let metadata: ProtectedResource = response.json().await.map_err(|err| {
        CliError::Failure(format!(
            "The CLI cannot read the protected-resource metadata from {metadata_url}: {err}."
        ))
    })?;
    // No issuer is a meaningful answer and not a broken deployment
    // (KAIROS-T-0208): the server says that it has no identity provider. Such a
    // deployment lets people in with local accounts, and cannot start without
    // them, so the message names the login that works (COLLIERY-T-0213).
    metadata.issuer().ok_or_else(|| {
        CliError::Failure(format!(
            "This deployment has no OIDC issuer. It uses local accounts.\n\
             Run `kairos login --url {deployment_url} --email <EMAIL>` to log in with a \
             password.\n\
             If the deployment has an issuer, give it with `--issuer <URL>`."
        ))
    })
}

/// The protected-resource metadata, as far as a login needs it.
#[derive(Deserialize)]
struct ProtectedResource {
    #[serde(default)]
    authorization_servers: Vec<String>,
    /// #459: where Kairos is itself the authorization server of `/mcp`
    /// (`KAIROS_MCP_OAUTH`), the OIDC issuer is here. The outer `None`: the
    /// field is absent. The inner: it is `null`, and there is no issuer.
    #[serde(default, deserialize_with = "present")]
    kairos_oidc_issuer: Option<Option<String>>,
}

/// A field that is there, also when it is `null`.
fn present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

impl ProtectedResource {
    /// The OIDC issuer for `kairos login`.
    fn issuer(self) -> Option<String> {
        match self.kairos_oidc_issuer {
            Some(issuer) => issuer,
            None => self.authorization_servers.into_iter().next(),
        }
    }
}

/// OIDC discovery: the issuer's token + device-authorization endpoints.
pub async fn discover_endpoints(
    http: &reqwest::Client,
    issuer: &str,
) -> Result<IssuerEndpoints, IssuerError> {
    let discovery_url = format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    );
    let response = http.get(&discovery_url).send().await.map_err(|err| {
        IssuerError::Unreachable(format!(
            "The CLI cannot reach the OIDC issuer at {issuer}: {err}."
        ))
    })?;
    let status = response.status();
    if status.is_server_error() {
        return Err(IssuerError::Unreachable(format!(
            "The OIDC discovery at {discovery_url} answered {status}."
        )));
    }
    if !status.is_success() {
        return Err(IssuerError::Refused(format!(
            "The OIDC discovery at {discovery_url} answered {status}."
        )));
    }
    #[derive(Deserialize)]
    struct Discovery {
        token_endpoint: String,
        #[serde(default)]
        device_authorization_endpoint: Option<String>,
    }
    let discovery: Discovery = response.json().await.map_err(|err| {
        IssuerError::Refused(format!(
            "The CLI cannot read the OIDC discovery document from {discovery_url}: {err}."
        ))
    })?;
    let device_authorization_endpoint =
        discovery.device_authorization_endpoint.ok_or_else(|| {
            IssuerError::Refused(format!(
                "The issuer {issuer} gives no device_authorization_endpoint. `kairos login` \
                 needs the Device Authorization Grant (KAIROS-A-0010). Enable that grant on \
                 the issuer."
            ))
        })?;
    Ok(IssuerEndpoints {
        token_endpoint: discovery.token_endpoint,
        device_authorization_endpoint,
    })
}

/// Start the Device Authorization Grant (RFC 8628 §3.1).
pub async fn start_device_grant(
    http: &reqwest::Client,
    endpoints: &IssuerEndpoints,
    client_id: &str,
) -> Result<DeviceAuthorization, CliError> {
    let response = http
        .post(&endpoints.device_authorization_endpoint)
        .form(&[("client_id", client_id), ("scope", SCOPES)])
        .send()
        .await
        .map_err(|err| {
            CliError::Failure(format!(
                "The CLI cannot reach the device authorization endpoint: {err}."
            ))
        })?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(CliError::Failure(format!(
            "The issuer did not start the device grant ({status}): {body}"
        )));
    }
    serde_json::from_str(&body).map_err(|err| {
        CliError::Failure(format!(
            "The CLI cannot read the device authorization response: {err} (body: {body})."
        ))
    })
}

/// Poll the token endpoint until the user approves, declines, or the code
/// expires (RFC 8628 §3.4–3.5, honoring `interval` and `slow_down`).
pub async fn poll_device_grant(
    http: &reqwest::Client,
    endpoints: &IssuerEndpoints,
    client_id: &str,
    grant: &DeviceAuthorization,
) -> Result<TokenResponse, CliError> {
    let mut interval = grant.interval.unwrap_or(5).max(1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(grant.expires_in);
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
        if std::time::Instant::now() >= deadline {
            return Err(CliError::Auth(
                "The device code expired before you approved the login.\n\
                 Run `kairos login` again, and approve the login immediately."
                    .to_string(),
            ));
        }
        let response = http
            .post(&endpoints.token_endpoint)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", &grant.device_code),
                ("client_id", client_id),
            ])
            .send()
            .await
            .map_err(|err| {
                CliError::Failure(format!("The CLI cannot reach the token endpoint: {err}."))
            })?;
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        match classify_poll_response(status, &body) {
            PollOutcome::Token(token) => return Ok(token),
            PollOutcome::Pending => {}
            PollOutcome::SlowDown => interval += 5,
            PollOutcome::Denied => {
                return Err(CliError::Auth(
                    "The verification page refused the login.\n\
                     If that was an error, run `kairos login` again."
                        .to_string(),
                ));
            }
            PollOutcome::Expired => {
                return Err(CliError::Auth(
                    "The device code expired before you approved the login.\n\
                     Run `kairos login` again, and approve the login immediately."
                        .to_string(),
                ));
            }
            PollOutcome::Fatal(message) => return Err(CliError::Failure(message)),
        }
    }
}

/// The refresh grant (RFC 6749 §6). Returns the new tokens; the caller
/// persists them (issuers like Dex rotate the refresh token). A transport
/// failure or a 5xx is [`IssuerError::Unreachable`]: the refresh token may
/// still be good (KAIROS-T-0588).
pub async fn refresh_grant(
    http: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    refresh_token: &str,
) -> Result<TokenResponse, IssuerError> {
    let response = http
        .post(token_endpoint)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
            ("scope", SCOPES),
        ])
        .send()
        .await
        .map_err(|err| {
            IssuerError::Unreachable(format!(
                "The CLI cannot reach the token endpoint {token_endpoint}: {err}."
            ))
        })?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if status.is_server_error() {
        return Err(IssuerError::Unreachable(format!(
            "The token endpoint {token_endpoint} answered {status}."
        )));
    }
    if !status.is_success() {
        return Err(IssuerError::Refused(format!(
            "The issuer did not accept the refresh ({status}): {body}"
        )));
    }
    serde_json::from_str(&body).map_err(|err| {
        IssuerError::Refused(format!("The CLI cannot read the token response: {err}."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #459: with `KAIROS_MCP_OAUTH` the first authorization server is Kairos,
    /// which cannot log the CLI in.
    #[test]
    fn the_issuer_field_of_kairos_wins_over_the_authorization_servers() {
        let issuer = |json: &str| {
            serde_json::from_str::<ProtectedResource>(json)
                .expect("metadata")
                .issuer()
        };
        let idp = Some("https://idp.test".to_string());
        assert_eq!(
            issuer(
                r#"{"authorization_servers": ["https://kairos.test"],
                    "kairos_oidc_issuer": "https://idp.test"}"#
            ),
            idp
        );
        assert_eq!(
            issuer(
                r#"{"authorization_servers": ["https://kairos.test"],
                    "kairos_oidc_issuer": null}"#
            ),
            None
        );
        // A server with the setting off, and each older server.
        assert_eq!(
            issuer(r#"{"authorization_servers": ["https://idp.test"]}"#),
            idp
        );
        assert_eq!(issuer(r#"{"authorization_servers": []}"#), None);
    }

    /// Every RFC 8628 poll outcome classifies correctly.
    #[test]
    fn poll_classification() {
        let token = classify_poll_response(
            200,
            r#"{"access_token":"a","refresh_token":"r","expires_in":86400}"#,
        );
        match token {
            PollOutcome::Token(t) => {
                assert_eq!(t.access_token, "a");
                assert_eq!(t.refresh_token.as_deref(), Some("r"));
                assert_eq!(t.expires_in, 86400);
            }
            other => panic!("expected Token, got {other:?}"),
        }

        assert!(matches!(
            classify_poll_response(400, r#"{"error":"authorization_pending"}"#),
            PollOutcome::Pending
        ));
        assert!(matches!(
            classify_poll_response(400, r#"{"error":"slow_down"}"#),
            PollOutcome::SlowDown
        ));
        assert!(matches!(
            classify_poll_response(400, r#"{"error":"access_denied"}"#),
            PollOutcome::Denied
        ));
        assert!(matches!(
            classify_poll_response(400, r#"{"error":"expired_token"}"#),
            PollOutcome::Expired
        ));
        // Unknown OAuth error → fatal, keeping the description.
        match classify_poll_response(
            400,
            r#"{"error":"invalid_grant","error_description":"nope"}"#,
        ) {
            PollOutcome::Fatal(message) => {
                assert!(message.contains("invalid_grant"), "{message}");
                assert!(message.contains("nope"), "{message}");
            }
            other => panic!("expected Fatal, got {other:?}"),
        }
        // Non-JSON garbage → fatal with the status.
        assert!(matches!(
            classify_poll_response(502, "<html>bad gateway</html>"),
            PollOutcome::Fatal(_)
        ));
        // 2xx with an unreadable body → fatal, not a panic.
        assert!(matches!(
            classify_poll_response(200, "not json"),
            PollOutcome::Fatal(_)
        ));
    }

    /// A missing refresh_token in a token response stays None (some IdPs
    /// omit it unless offline_access is granted).
    #[test]
    fn token_response_without_refresh() {
        let token: TokenResponse =
            serde_json::from_str(r#"{"access_token":"a","expires_in":300}"#).expect("parses");
        assert_eq!(token.refresh_token, None);
    }

    /// `bearer_for` picks the right token; `id_token` mode fails cleanly when
    /// the issuer returned none (T-0054).
    #[test]
    fn bearer_selection() {
        let with_id: TokenResponse = serde_json::from_str(
            r#"{"access_token":"ya29.opaque","id_token":"eyJ.id","expires_in":3600}"#,
        )
        .expect("parses");
        assert_eq!(
            with_id.bearer_for(ApiBearer::AccessToken),
            Some("ya29.opaque")
        );
        assert_eq!(with_id.bearer_for(ApiBearer::IdToken), Some("eyJ.id"));

        let no_id: TokenResponse =
            serde_json::from_str(r#"{"access_token":"a","expires_in":300}"#).expect("parses");
        assert_eq!(no_id.bearer_for(ApiBearer::IdToken), None);
        assert_eq!(no_id.bearer_for(ApiBearer::AccessToken), Some("a"));
    }
}
