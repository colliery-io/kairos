//! #459: Kairos as the OAuth authorization server of `/mcp`
//! (`KAIROS_MCP_OAUTH`), through the production router.
//!
//! - off: no route, and the metadata names the OIDC issuer;
//! - on: an MCP client finds the server, registers, sends a person through a
//!   real Dex sign-in and the consent page, and calls a tool;
//! - each refusal: a bad redirect URI, PKCE that is missing or wrong, a code
//!   or a refresh token that comes back, a wrong resource, an expired token,
//!   a person who is no member, and a member who was removed;
//! - the other credentials still work on `/mcp`, and the token of an MCP
//!   client works nowhere else.
//!
//! Runs against the LIVE compose stack (`angreal services up`): Postgres and
//! Dex. The browser is this test: it follows each redirect and keeps the
//! cookies. Each test has a scratch database of its own.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use base64::Engine as _;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tower::ServiceExt as _;
use url::Url;
use uuid::Uuid;

use common::{AUDIENCE, ISSUER, base_config, recreate_scratch_db, user_token, with_database};
use kairos_db::models::{NewOrganizationMember, NewUser, OrgRole, User};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::config::AppConfig;
use kairos_server::local_auth::{hash_password, hash_session_token};
use kairos_server::middleware::auth::Authenticator;

/// Dex has `/oauth/callback` of this origin (`.angreal/dex/config.yaml`).
/// Nothing listens there: the test reads the address and calls the router.
const ORIGIN: &str = "http://localhost:41095";
const RESOURCE: &str = "http://localhost:41095/mcp";
const REDIRECT: &str = "http://127.0.0.1:53682/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const PASSWORD: &str = "correct-horse-battery-staple";

struct Stack {
    router: Router,
    conn: PgConnection,
    org: Uuid,
    _url: common::ScratchUrl,
}

/// A scratch database with `acme`, and a server with the setting on.
async fn stack(db: &str, change: impl FnOnce(&mut AppConfig)) -> Stack {
    let admin = recreate_scratch_db(db);
    let url = with_database(&common::admin_database_url(), db);
    let mut conn = PgConnection::establish(&url).expect("connect scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provision acme");
    let org = organizations::table
        .filter(organizations::slug.eq("acme"))
        .select(organizations::id)
        .first(&mut conn)
        .expect("acme org id");
    let mut config = base_config(&url);
    config.mcp_oauth = true;
    config.single_tenant = Some("acme".into());
    config.public_url = Some(ORIGIN.into());
    change(&mut config);
    let auth = match &config.oidc_issuer_url {
        Some(issuer) => Authenticator::discover(issuer, AUDIENCE)
            .await
            .expect("OIDC discovery against live Dex"),
        None => Authenticator::disabled(),
    };
    let pool = TenantPool::new(&url, 4).await.expect("pool");
    Stack {
        router: app::router(app::state_with(config, pool, Arc::new(auth))),
        conn,
        org,
        _url: common::ScratchUrl::new(admin, url),
    }
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    fn location(&self) -> &str {
        self.headers
            .get("location")
            .unwrap_or_else(|| panic!("no redirect: {} {}", self.status, self.body))
            .to_str()
            .expect("ascii")
    }

    /// The query of the redirect back to the app.
    fn to_client(&self) -> BTreeMap<String, String> {
        let location = self.location();
        assert!(location.starts_with(REDIRECT), "{location}");
        let url = Url::parse(location).expect("a URL");
        let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query.get("iss").map(String::as_str), Some(ORIGIN));
        query
    }

    /// A page of Kairos with an error, which sends the browser nowhere.
    fn is_error_page(&self, status: StatusCode, words: &str) {
        assert_eq!(self.status, status, "{}", self.body);
        assert!(self.headers.get("location").is_none());
        assert!(self.body.contains("The sign-in stopped"), "{}", self.body);
        assert!(self.body.contains(words), "{words}: {}", self.body);
    }
}

/// A browser: it keeps the cookies of Kairos.
#[derive(Clone, Default)]
struct Browser {
    cookies: BTreeMap<String, String>,
}

impl Browser {
    async fn send(
        &mut self,
        router: &Router,
        method: Method,
        target: &str,
        form: Option<&[(&str, &str)]>,
        origin: Option<&str>,
    ) -> Answer {
        let uri = target.strip_prefix(ORIGIN).unwrap_or(target);
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "localhost:41095");
        if !self.cookies.is_empty() {
            let cookies: Vec<String> = self
                .cookies
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            builder = builder.header("cookie", cookies.join("; "));
        }
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        let body = match form {
            Some(form) => {
                builder = builder.header("content-type", "application/x-www-form-urlencoded");
                Body::from(encode(form))
            }
            None => Body::empty(),
        };
        let answer = call(router, builder.body(body).expect("request")).await;
        for cookie in answer.headers.get_all("set-cookie") {
            let cookie = cookie.to_str().expect("ascii");
            let (pair, attributes) = cookie.split_once(';').expect("attributes");
            let (name, value) = pair.split_once('=').expect("a pair");
            if attributes.contains("Max-Age=0") {
                self.cookies.remove(name);
            } else {
                assert!(
                    name.starts_with("__Host-kairos-oauth-")
                        && attributes.contains("HttpOnly")
                        && attributes.contains("Secure")
                        && attributes.contains("SameSite=Lax"),
                    "{cookie}"
                );
                self.cookies.insert(name.into(), value.into());
            }
        }
        answer
    }

    async fn get(&mut self, router: &Router, target: &str) -> Answer {
        self.send(router, Method::GET, target, None, None).await
    }

    async fn post(&mut self, router: &Router, target: &str, form: &[(&str, &str)]) -> Answer {
        self.send(router, Method::POST, target, Some(form), Some(ORIGIN))
            .await
    }
}

fn encode(form: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form)
        .finish()
}

async fn call(router: &Router, request: Request<Body>) -> Answer {
    let response = router.clone().oneshot(request).await.expect("response");
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("body").to_bytes();
    Answer {
        status: parts.status,
        headers: parts.headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn get(router: &Router, uri: &str, bearer: Option<&str>) -> Answer {
    let mut builder = Request::builder()
        .uri(uri)
        .header("host", "localhost:41095");
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    call(router, builder.body(Body::empty()).expect("request")).await
}

async fn register_with(router: &Router, metadata: Value) -> Answer {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/oauth/register")
        .header("host", "localhost:41095")
        .header("content-type", "application/json")
        .body(Body::from(metadata.to_string()))
        .expect("request");
    call(router, request).await
}

/// Register as Codex does. The client id.
async fn register(router: &Router) -> String {
    let answer = register_with(
        router,
        json!({
            "client_name": "Codex",
            "redirect_uris": ["http://127.0.0.1/callback"],
            "grant_types": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_method": "none",
            "response_types": ["code"],
        }),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    answer.json()["client_id"]
        .as_str()
        .expect("client_id")
        .to_string()
}

fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

/// The URL that the client opens, with changes: `None` removes a parameter.
fn authorize_url(client: &str, changes: &[(&str, Option<&str>)]) -> String {
    let challenge = challenge(VERIFIER);
    let mut query = BTreeMap::from([
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", REDIRECT),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", "client state&1"),
        ("scope", "mcp"),
        ("resource", RESOURCE),
    ]);
    for (name, value) in changes {
        match value {
            Some(value) => query.insert(name, value),
            None => query.remove(name),
        };
    }
    let query: Vec<_> = query.into_iter().collect();
    format!("/oauth/authorize?{}", encode(&query))
}

/// Sign in at Dex with its login page. The address that Dex returns to.
async fn dex_sign_in(start: &str, user: &str) -> String {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("client");
    let mut url = Url::parse(start).expect("the URL of Dex");
    let mut posted = false;
    for _ in 0..10 {
        let response = http.get(url.clone()).send().await.expect("Dex answers");
        let response = if response.status().is_redirection() || posted {
            response
        } else {
            posted = true;
            http.post(url.clone())
                .form(&[
                    ("login", format!("{user}@kairos.test")),
                    ("password", format!("{user}-password")),
                ])
                .send()
                .await
                .expect("the login form")
        };
        let location = response
            .headers()
            .get("location")
            .unwrap_or_else(|| panic!("Dex gives no redirect at {url}: {}", response.status()))
            .to_str()
            .expect("ascii");
        url = url.join(location).expect("a URL");
        if url.as_str().starts_with(ORIGIN) {
            return url.into();
        }
    }
    panic!("Dex does not return");
}

/// The value of a hidden field of a page.
fn hidden(page: &str, name: &str) -> String {
    let start = format!("name=\"{name}\" value=\"");
    let at = page
        .find(&start)
        .unwrap_or_else(|| panic!("no field {name}: {page}"))
        + start.len();
    page[at..].split('"').next().expect("a value").to_string()
}

/// The whole way in the browser: Dex, the consent page, Allow. The code.
async fn code_of(router: &Router, client: &str, user: &str) -> String {
    let mut browser = Browser::default();
    let page = to_consent(router, &mut browser, client, user).await;
    let answer = browser
        .post(
            router,
            "/oauth/consent",
            &[
                ("request", &hidden(&page.body, "request")),
                ("form_token", &hidden(&page.body, "form_token")),
                ("answer", "allow"),
            ],
        )
        .await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
    let query = answer.to_client();
    assert_eq!(query["state"], "client state&1");
    assert!(
        browser.cookies.is_empty(),
        "the cookie ends with the answer"
    );
    query["code"].clone()
}

async fn to_consent(router: &Router, browser: &mut Browser, client: &str, user: &str) -> Answer {
    let start = browser.get(router, &authorize_url(client, &[])).await;
    assert_eq!(start.status, StatusCode::FOUND, "{}", start.body);
    let back = dex_sign_in(start.location(), user).await;
    let signed_in = browser.get(router, &back).await;
    assert_eq!(signed_in.status, StatusCode::FOUND, "{}", signed_in.body);
    let page = browser.get(router, signed_in.location()).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    page
}

async fn token_with(router: &Router, form: &[(&str, &str)]) -> Answer {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/oauth/token")
        .header("host", "localhost:41095")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(encode(form)))
        .expect("request");
    call(router, request).await
}

fn code_form<'a>(client: &'a str, code: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("client_id", client),
        ("code", code),
        ("redirect_uri", REDIRECT),
        ("code_verifier", VERIFIER),
        ("resource", RESOURCE),
    ]
}

/// The same form with other values.
fn changed<'a>(
    form: &[(&'a str, &'a str)],
    changes: &[(&'a str, Option<&'a str>)],
) -> Vec<(&'a str, &'a str)> {
    form.iter()
        .filter_map(
            |(name, value)| match changes.iter().find(|(n, _)| n == name) {
                Some((_, change)) => change.map(|value| (*name, value)),
                None => Some((*name, *value)),
            },
        )
        .collect()
}

fn is_error(answer: &Answer, status: StatusCode, error: &str) {
    assert_eq!(answer.status, status, "{}", answer.body);
    assert_eq!(answer.json()["error"], error, "{}", answer.body);
    assert_eq!(answer.headers["cache-control"], "no-store");
}

struct Tokens {
    access: String,
    refresh: String,
}

fn tokens_of(answer: &Answer) -> Tokens {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(answer.headers["cache-control"], "no-store");
    let body = answer.json();
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], 3600);
    assert_eq!(body["scope"], "mcp");
    let text = |name: &str| body[name].as_str().expect("a token").to_string();
    Tokens {
        access: text("access_token"),
        refresh: text("refresh_token"),
    }
}

async fn log_in(router: &Router, client: &str, user: &str) -> Tokens {
    let code = code_of(router, client, user).await;
    tokens_of(&token_with(router, &code_form(client, &code)).await)
}

async fn refresh(router: &Router, client: &str, token: &str) -> Answer {
    token_with(
        router,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", token),
        ],
    )
    .await
}

/// Call the tool `whoami` on `/mcp`.
async fn mcp_whoami_at(router: &Router, host: &str, token: &str) -> Answer {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header("host", host)
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": "whoami", "arguments": {}}})
            .to_string(),
        ))
        .expect("request");
    call(router, request).await
}

async fn mcp_status(router: &Router, token: &str) -> StatusCode {
    mcp_whoami_at(router, "localhost:41095", token).await.status
}

fn user(conn: &mut PgConnection, email: &str) -> Uuid {
    users::table
        .filter(users::email.eq(email))
        .select(users::id)
        .first(conn)
        .unwrap_or_else(|e| panic!("{email}: {e}"))
}

/// A member with the email of a person of Dex. The first sign-in with the
/// verified email takes the row.
fn member(stack: &mut Stack, name: &str, role: OrgRole) -> Uuid {
    let email = format!("{name}@kairos.test");
    let row: User = diesel::insert_into(users::table)
        .values(NewUser {
            external_id: format!("before:{name}"),
            user_name: name.into(),
            email,
            display_name: name.into(),
        })
        .returning(User::as_returning())
        .get_result(&mut stack.conn)
        .expect("user");
    join(stack, row.id, role);
    row.id
}

fn join(stack: &mut Stack, user_id: Uuid, role: OrgRole) {
    diesel::insert_into(organization_members::table)
        .values(NewOrganizationMember {
            organization_id: stack.org,
            user_id,
            role,
        })
        .execute(&mut stack.conn)
        .expect("membership");
}

fn sql(conn: &mut PgConnection, statement: &str) -> usize {
    diesel::sql_query(statement).execute(conn).expect(statement)
}

// ---------------------------------------------------------------------------

#[tokio::test]
async fn off_there_is_no_route_and_the_metadata_names_the_issuer() {
    let stack = stack("kairos_mcp_oauth_off_test", |config| {
        config.mcp_oauth = false
    })
    .await;
    let router = &stack.router;
    for path in [
        "/.well-known/oauth-authorization-server",
        "/api/me/mcp-logins",
    ] {
        assert_eq!(get(router, path, None).await.status, StatusCode::NOT_FOUND);
    }
    // The GUI has each other path, as before.
    let gui = get(router, "/oauth/authorize", None).await;
    assert_eq!(gui.status, StatusCode::OK);
    assert!(gui.headers.get("location").is_none());
    for path in ["/oauth/register", "/oauth/token", "/oauth/revoke"] {
        let answer = Browser::default().post(router, path, &[]).await;
        assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{path}");
    }
    let metadata = get(router, "/.well-known/oauth-protected-resource/mcp", None).await;
    assert_eq!(
        metadata.json(),
        json!({
            "resource": "http://localhost:41095/mcp",
            "authorization_servers": [ISSUER],
            "bearer_methods_supported": ["header"],
            "scopes_supported": ["openid", "email", "profile"],
        })
    );
    assert_eq!(
        mcp_status(router, "kairos_at_x").await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_client_finds_the_server_from_the_401_of_mcp() {
    let stack = stack("kairos_mcp_oauth_metadata_test", |_| {}).await;
    let router = &stack.router;
    let refused = mcp_whoami_at(router, "evil.test", "no").await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        refused.headers["www-authenticate"],
        format!("Bearer resource_metadata=\"{ORIGIN}/.well-known/oauth-protected-resource/mcp\"")
            .as_str(),
        "never from the Host of the request"
    );
    let resource = get(router, "/.well-known/oauth-protected-resource/mcp", None).await;
    assert_eq!(
        resource.json(),
        json!({
            "resource": RESOURCE,
            "authorization_servers": [ORIGIN],
            "bearer_methods_supported": ["header"],
            "scopes_supported": ["mcp"],
            "kairos_oidc_issuer": ISSUER,
        })
    );
    let server = get(router, "/.well-known/oauth-authorization-server", None).await;
    assert_eq!(server.status, StatusCode::OK);
    let server = server.json();
    assert_eq!(server["issuer"], ORIGIN);
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        server["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );
    assert_eq!(
        server["authorization_response_iss_parameter_supported"],
        true
    );
    for (name, path) in [
        ("authorization_endpoint", "/oauth/authorize"),
        ("token_endpoint", "/oauth/token"),
        ("registration_endpoint", "/oauth/register"),
        ("revocation_endpoint", "/oauth/revoke"),
    ] {
        assert_eq!(server[name], format!("{ORIGIN}{path}"));
    }
    // An unknown path of the server is a 404, not the GUI.
    let unknown = get(router, "/oauth/unknown", None).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_registration_is_for_a_public_client_with_a_safe_redirect_uri() {
    let stack = stack("kairos_mcp_oauth_register_test", |_| {}).await;
    let router = &stack.router;
    let good = json!({"redirect_uris": [REDIRECT], "client_name": "<b>App</b>\n",
        "logo_uri": "https://evil.test/logo.png"});
    let answer = register_with(router, good.clone()).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let client = answer.json();
    assert_eq!(client["client_name"], "<b>App</b>");
    assert_eq!(client["token_endpoint_auth_method"], "none");
    assert_eq!(client["redirect_uris"], json!([REDIRECT]));
    assert!(client.get("client_secret").is_none());
    assert!(client.get("logo_uri").is_none());

    let with = |name: &str, value: Value| {
        let mut metadata = good.clone();
        metadata[name] = value;
        metadata
    };
    for bad in [
        json!([]),
        json!(["http://app.example/cb"]),
        json!(["cursor://cb"]),
        json!([REDIRECT, "javascript:alert(1)"]),
        json!(["https://app.example/cb#x"]),
        json!(vec![REDIRECT; 11]),
    ] {
        let answer = register_with(router, with("redirect_uris", bad)).await;
        is_error(&answer, StatusCode::BAD_REQUEST, "invalid_redirect_uri");
    }
    for bad in [
        with("token_endpoint_auth_method", json!("client_secret_basic")),
        with("grant_types", json!(["client_credentials"])),
        with("response_types", json!(["token"])),
        with("redirect_uris", json!("text")),
    ] {
        let answer = register_with(router, bad).await;
        is_error(&answer, StatusCode::BAD_REQUEST, "invalid_client_metadata");
    }
}

#[tokio::test]
async fn the_registrations_of_one_address_have_a_limit() {
    let stack = stack("kairos_mcp_oauth_limit_test", |config| {
        config.trusted_proxy = true;
        // The limit does not depend on the throttle of the logins.
        config.auth_max_failures = 0;
    })
    .await;
    let register_from = |address: &'static str| {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/oauth/register")
            .header("host", "localhost:41095")
            .header("x-forwarded-for", address)
            .header("content-type", "application/json")
            .body(Body::from(json!({"redirect_uris": [REDIRECT]}).to_string()))
            .expect("request");
        call(&stack.router, request)
    };
    for _ in 0..20 {
        assert_eq!(register_from("192.0.2.1").await.status, StatusCode::CREATED);
    }
    let refused = register_from("192.0.2.1").await;
    is_error(
        &refused,
        StatusCode::TOO_MANY_REQUESTS,
        "temporarily_unavailable",
    );
    assert!(refused.headers.contains_key("retry-after"));
    assert_eq!(register_from("192.0.2.2").await.status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_bad_authorization_request_never_reaches_a_wrong_address() {
    let mut stack = stack("kairos_mcp_oauth_authorize_test", |_| {}).await;
    member(&mut stack, "alice", OrgRole::Member);
    let router = &stack.router;
    let client = register(router).await;
    let mut browser = Browser::default();

    // The client or the redirect URI is wrong: a page, no redirect.
    let other = Uuid::new_v4().to_string();
    for changes in [
        [("client_id", None)],
        [("client_id", Some("x"))],
        [("client_id", Some(other.as_str()))],
    ] {
        let page = browser.get(router, &authorize_url(&client, &changes)).await;
        page.is_error_page(StatusCode::BAD_REQUEST, "does not know this app");
    }
    for uri in [
        None,
        Some("https://evil.test/callback"),
        Some("http://127.0.0.1:53682/other"),
        Some("http://127.0.0.1:53682/callback?next=evil"),
        Some("http://localhost:53682/callback"),
        Some("http://127.0.0.1.evil.test/callback"),
    ] {
        let page = browser
            .get(router, &authorize_url(&client, &[("redirect_uri", uri)]))
            .await;
        page.is_error_page(StatusCode::BAD_REQUEST, "did not register the address");
    }
    let twice = format!(
        "{}&redirect_uri=https%3A%2F%2Fevil.test",
        authorize_url(&client, &[])
    );
    browser
        .get(router, &twice)
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "not correct");

    // Each other fault goes to the app.
    let plain = [("code_challenge_method", Some("plain"))];
    for (changes, error) in [
        ([("code_challenge", None)], "invalid_request"),
        ([("code_challenge", Some("short"))], "invalid_request"),
        ([("code_challenge_method", None)], "invalid_request"),
        (plain, "invalid_request"),
        (
            [("response_type", Some("token"))],
            "unsupported_response_type",
        ),
        (
            [("resource", Some("https://other.test/mcp"))],
            "invalid_target",
        ),
    ] {
        let answer = browser.get(router, &authorize_url(&client, &changes)).await;
        let query = answer.to_client();
        assert_eq!(query["error"], error, "{changes:?}");
        assert_eq!(query["state"], "client state&1");
        assert!(!query.contains_key("code"));
    }
    assert!(browser.cookies.is_empty(), "no request started");

    // Each caller can register a client, so a fault does not send the browser
    // to an address of the web (RFC 9700 4.11.2): a page in place of it.
    let web = "https://app.example/callback";
    let answer = register_with(router, json!({"redirect_uris": [web]})).await;
    let web_client = answer.json()["client_id"].as_str().expect("id").to_string();
    let url = authorize_url(
        &web_client,
        &[("redirect_uri", Some(web)), ("code_challenge", None)],
    );
    browser
        .get(router, &url)
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "requires PKCE");

    // No `resource` means `/mcp`, the only one.
    let answer = browser
        .get(router, &authorize_url(&client, &[("resource", None)]))
        .await;
    assert_eq!(answer.status, StatusCode::FOUND);
    let dex = Url::parse(answer.location()).expect("a URL");
    assert!(dex.as_str().starts_with(ISSUER), "{dex}");
    let query: BTreeMap<_, _> = dex.query_pairs().into_owned().collect();
    assert_eq!(query["client_id"], "kairos-web");
    assert_eq!(query["redirect_uri"], format!("{ORIGIN}/oauth/callback"));
    assert_eq!(query["code_challenge_method"], "S256");
    for name in ["state", "nonce", "code_challenge"] {
        assert!(query[name].len() >= 43, "{name}");
    }
}

#[tokio::test]
async fn a_login_gives_a_token_that_works_on_mcp_only() {
    let mut stack = stack("kairos_mcp_oauth_login_test", |_| {}).await;
    let alice = member(&mut stack, "alice", OrgRole::Member);
    let router = &stack.router;
    let client = register(router).await;

    let mut browser = Browser::default();
    let page = to_consent(router, &mut browser, &client, "alice").await;
    for words in [
        "Connect &quot;Codex&quot; to Kairos?",
        "Kairos has not verified it",
        "127.0.0.1",
        "an app on this computer",
        "alice@kairos.test",
        "Acme Inc",
        "It can read and change everything you can through MCP.",
    ] {
        assert!(page.body.contains(words), "{words}: {}", page.body);
    }
    assert!(!page.body.contains("<script"));
    let csp = page.headers["content-security-policy"]
        .to_str()
        .expect("ascii");
    assert!(csp.contains("default-src 'none'") && csp.contains("frame-ancestors 'none'"));
    assert_eq!(page.headers["x-frame-options"], "DENY");
    assert_eq!(page.headers["cache-control"], "no-store");

    let code = code_of(router, &client, "alice").await;
    let tokens = tokens_of(&token_with(router, &code_form(&client, &code)).await);
    let who = mcp_whoami_at(router, "localhost:41095", &tokens.access).await;
    assert_eq!(who.status, StatusCode::OK, "{}", who.body);
    assert!(who.body.contains("alice@kairos.test"), "{}", who.body);
    assert_eq!(user(&mut stack.conn, "alice@kairos.test"), alice);

    // Nowhere else, and not as another kind of token.
    for path in ["/api/whoami", "/api/me/mcp-logins", "/api/boards"] {
        let refused = get(router, path, Some(&tokens.access)).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    let session = Request::builder()
        .method(Method::POST)
        .uri("/api/session")
        .header("authorization", format!("Bearer {}", tokens.access))
        .body(Body::empty())
        .expect("request");
    assert_eq!(call(router, session).await.status, StatusCode::UNAUTHORIZED);
    for token in [&tokens.refresh, &code, &"kairos_at_unknown".to_string()] {
        assert_eq!(mcp_status(router, token).await, StatusCode::UNAUTHORIZED);
    }

    // The JWT of the issuer still works on both.
    let jwt = user_token(&reqwest::Client::new(), "alice").await;
    assert_eq!(mcp_status(router, &jwt).await, StatusCode::OK);
    assert_eq!(
        get(router, "/api/whoami", Some(&jwt)).await.status,
        StatusCode::OK
    );

    // No token is in the database.
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        dump: String,
    }
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT row_to_json(t)::text AS dump FROM oauth_tokens t \
         UNION ALL SELECT row_to_json(a)::text FROM oauth_authorizations a",
    )
    .load(&mut stack.conn)
    .expect("rows");
    assert!(rows.len() >= 3);
    for row in rows {
        for secret in [&tokens.access, &tokens.refresh, &code] {
            assert!(!row.dump.contains(secret.as_str()));
        }
    }
}

#[tokio::test]
async fn a_wrong_code_request_gives_no_token() {
    let mut stack = stack("kairos_mcp_oauth_code_test", |_| {}).await;
    member(&mut stack, "alice", OrgRole::Member);
    let router = &stack.router;
    let client = register(router).await;
    let other = register(router).await;
    let code = code_of(router, &client, "alice").await;
    let good = code_form(&client, &code);
    let wrong_verifier = "x".repeat(43);
    for (changes, status, error) in [
        (vec![("code_verifier", None)], 400, "invalid_request"),
        (
            vec![("code_verifier", Some("short"))],
            400,
            "invalid_request",
        ),
        (
            vec![("code_verifier", Some(wrong_verifier.as_str()))],
            400,
            "invalid_grant",
        ),
        (vec![("code", Some("kairos_ac_x"))], 400, "invalid_grant"),
        (
            vec![("redirect_uri", Some("http://127.0.0.1:1/callback"))],
            400,
            "invalid_grant",
        ),
        (vec![("redirect_uri", None)], 400, "invalid_request"),
        (
            vec![("client_id", Some(other.as_str()))],
            400,
            "invalid_grant",
        ),
        (vec![("client_id", Some("x"))], 401, "invalid_client"),
        (vec![("client_id", None)], 400, "invalid_request"),
        (
            vec![("resource", Some("https://other.test/mcp"))],
            400,
            "invalid_target",
        ),
        (
            vec![("grant_type", Some("password"))],
            400,
            "unsupported_grant_type",
        ),
    ] {
        let answer = token_with(router, &changed(&good, &changes)).await;
        is_error(&answer, StatusCode::from_u16(status).unwrap(), error);
    }
    let mut secret = good.clone();
    secret.push(("client_secret", "x"));
    is_error(
        &token_with(router, &secret).await,
        StatusCode::UNAUTHORIZED,
        "invalid_client",
    );

    // The code still works, once. Its second use ends the login.
    let tokens = tokens_of(&token_with(router, &good).await);
    assert_eq!(mcp_status(router, &tokens.access).await, StatusCode::OK);
    is_error(
        &token_with(router, &good).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    assert_eq!(
        mcp_status(router, &tokens.access).await,
        StatusCode::UNAUTHORIZED,
        "also with the token in the cache"
    );
    is_error(
        &refresh(router, &client, &tokens.refresh).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );

    // An expired code.
    let code = code_of(router, &client, "alice").await;
    sql(
        &mut stack.conn,
        "UPDATE oauth_authorizations SET expires_at = now() WHERE used_at IS NULL",
    );
    is_error(
        &token_with(router, &code_form(&client, &code)).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
}

#[tokio::test]
async fn a_refresh_token_is_replaced_and_its_reuse_ends_the_login() {
    let mut stack = stack("kairos_mcp_oauth_refresh_test", |_| {}).await;
    member(&mut stack, "alice", OrgRole::Member);
    let router = &stack.router;
    let client = register(router).await;
    let first = log_in(router, &client, "alice").await;
    let second = tokens_of(&refresh(router, &client, &first.refresh).await);
    assert_ne!(first.refresh, second.refresh);
    assert_eq!(mcp_status(router, &second.access).await, StatusCode::OK);

    // At the same moment: refused, and the login stays.
    is_error(
        &refresh(router, &client, &first.refresh).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    assert_eq!(mcp_status(router, &second.access).await, StatusCode::OK);

    // Later: the login ends, also for the client with the new token.
    sql(
        &mut stack.conn,
        "UPDATE oauth_tokens SET replaced_at = now() - interval '11 seconds' \
         WHERE replaced_at IS NOT NULL",
    );
    is_error(
        &refresh(router, &client, &first.refresh).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );
    assert_eq!(
        mcp_status(router, &second.access).await,
        StatusCode::UNAUTHORIZED
    );
    is_error(
        &refresh(router, &client, &second.refresh).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );

    // The client ends its own login.
    let third = log_in(router, &client, "alice").await;
    let revoke = async |client: &str| {
        Browser::default()
            .post(
                router,
                "/oauth/revoke",
                &[("token", &third.refresh), ("client_id", client)],
            )
            .await
            .status
    };
    let other = register(router).await;
    assert_eq!(revoke(&other).await, StatusCode::OK);
    assert_eq!(mcp_status(router, &third.access).await, StatusCode::OK);
    assert_eq!(revoke(&client).await, StatusCode::OK);
    assert_eq!(
        mcp_status(router, &third.access).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn an_expired_token_and_a_token_of_another_resource_are_refused() {
    // No cache, so each request reads the rows.
    let mut stack = stack("kairos_mcp_oauth_expiry_test", |config| {
        config.auth_cache_secs = 0;
    })
    .await;
    member(&mut stack, "alice", OrgRole::Member);
    let router = &stack.router;
    let client = register(router).await;
    let tokens = log_in(router, &client, "alice").await;
    assert_eq!(mcp_status(router, &tokens.access).await, StatusCode::OK);

    for (change, undo) in [
        (
            "UPDATE oauth_tokens SET expires_at = now() WHERE kind = 'access'",
            "UPDATE oauth_tokens SET expires_at = now() + interval '1 hour'",
        ),
        (
            "UPDATE oauth_grants SET expires_at = now()",
            "UPDATE oauth_grants SET expires_at = now() + interval '1 hour'",
        ),
        (
            "UPDATE oauth_grants SET resource = 'https://other.test/mcp'",
            "UPDATE oauth_grants SET resource = 'http://localhost:41095/mcp'",
        ),
    ] {
        assert!(sql(&mut stack.conn, change) > 0);
        let refused = mcp_whoami_at(router, "localhost:41095", &tokens.access).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{change}");
        assert!(refused.headers.contains_key("www-authenticate"));
        sql(&mut stack.conn, undo);
        assert_eq!(mcp_status(router, &tokens.access).await, StatusCode::OK);
    }
}

#[tokio::test]
async fn a_token_works_only_on_the_host_of_its_organization() {
    let mut stack = stack("kairos_mcp_oauth_tenant_test", |config| {
        config.single_tenant = None;
        config.base_domain = Some("kairos.test".into());
        config.public_url = Some("https://kairos.test".into());
        config.local_auth = true;
    })
    .await;
    provision_tenant(&mut stack.conn, "beta", "Beta Inc").expect("provision beta");
    let beta: Uuid = organizations::table
        .filter(organizations::slug.eq("beta"))
        .select(organizations::id)
        .first(&mut stack.conn)
        .expect("beta");
    let alice = member(&mut stack, "alice", OrgRole::Member);
    let acme = std::mem::replace(&mut stack.org, beta);
    join(&mut stack, alice, OrgRole::Member);

    // A login in acme, made in the database: the browser steps have their
    // own tests.
    let token = "kairos_at_of_acme";
    let hash = hash_session_token(token);
    sql(
        &mut stack.conn,
        &format!(
            "WITH c AS (INSERT INTO oauth_clients (name, redirect_uris, expires_at) \
                 VALUES ('Codex', '{{}}', now() + interval '1 day') RETURNING id), \
             g AS (INSERT INTO oauth_grants \
                 (client_id, user_id, organization_id, resource, expires_at) \
                 SELECT id, '{alice}', '{acme}', 'https://acme.kairos.test/mcp', \
                     now() + interval '1 day' FROM c RETURNING id) \
             INSERT INTO oauth_tokens (grant_id, kind, token_hash, expires_at) \
                 SELECT id, 'access', '{hash}', now() + interval '1 hour' FROM g"
        ),
    );
    let router = &stack.router;
    let status = async |host: &str| mcp_whoami_at(router, host, token).await.status;
    assert_eq!(status("acme.kairos.test").await, StatusCode::OK);
    assert_eq!(
        status("beta.kairos.test").await,
        StatusCode::UNAUTHORIZED,
        "alice is a member of beta, and the token is not for it"
    );
    assert_eq!(status("kairos.test").await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_person_who_is_no_member_gets_a_page_and_the_app_no_code() {
    let stack = stack("kairos_mcp_oauth_no_member_test", |_| {}).await;
    let router = &stack.router;
    let client = register(router).await;
    let mut browser = Browser::default();
    let start = browser.get(router, &authorize_url(&client, &[])).await;
    let back = dex_sign_in(start.location(), "bob").await;
    browser
        .get(router, &back)
        .await
        .is_error_page(StatusCode::FORBIDDEN, "not a member");

    // The return works once, and only in the browser that started it.
    browser
        .get(router, &back)
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "expired");
    let start = browser.get(router, &authorize_url(&client, &[])).await;
    let back = dex_sign_in(start.location(), "bob").await;
    Browser::default()
        .get(router, &back)
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "different browser");
}

#[tokio::test]
async fn the_app_hears_that_the_issuer_refused_the_sign_in() {
    let stack = stack("kairos_mcp_oauth_refused_test", |_| {}).await;
    let router = &stack.router;
    let client = register(router).await;
    let mut browser = Browser::default();
    let start = browser.get(router, &authorize_url(&client, &[])).await;
    let dex = Url::parse(start.location()).expect("a URL");
    let (_, state) = dex
        .query_pairs()
        .find(|(name, _)| name == "state")
        .expect("state");
    let back = |issuer: &str| {
        let query = encode(&[
            ("error", "access_denied"),
            ("state", state.as_ref()),
            ("iss", issuer),
        ]);
        format!("/oauth/callback?{query}")
    };
    // Not in a different browser, and the state still works after that.
    Browser::default()
        .get(router, &back(ISSUER))
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "different browser");
    let query = browser.get(router, &back(ISSUER)).await.to_client();
    assert_eq!(query["error"], "access_denied");
    assert_eq!(query["state"], "client state&1");
    assert!(!query.contains_key("code"));

    // An answer of a different issuer.
    let start = browser.get(router, &authorize_url(&client, &[])).await;
    let dex = Url::parse(start.location()).expect("a URL");
    let (_, state) = dex
        .query_pairs()
        .find(|(name, _)| name == "state")
        .expect("state");
    let query = encode(&[
        ("code", "x"),
        ("state", state.as_ref()),
        ("iss", "https://other.test"),
    ]);
    browser
        .get(router, &format!("/oauth/callback?{query}"))
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "does not come from");
}

#[tokio::test]
async fn auto_join_works_at_the_sign_in_of_a_client() {
    let mut stack = stack("kairos_mcp_oauth_auto_join_test", |config| {
        config.auto_join_domains = vec!["kairos.test".into()];
    })
    .await;
    let client = register(&stack.router).await;
    let tokens = log_in(&stack.router, &client, "bob").await;
    assert_eq!(
        mcp_status(&stack.router, &tokens.access).await,
        StatusCode::OK
    );
    user(&mut stack.conn, "bob@kairos.test");
}

#[tokio::test]
async fn the_answer_needs_the_page_the_browser_and_the_person() {
    let mut stack = stack("kairos_mcp_oauth_consent_test", |_| {}).await;
    member(&mut stack, "alice", OrgRole::Member);
    let router = &stack.router;
    let client = register(router).await;
    let mut browser = Browser::default();
    let page = to_consent(router, &mut browser, &client, "alice").await;
    let (request, form_token) = (
        hidden(&page.body, "request"),
        hidden(&page.body, "form_token"),
    );
    let allow = [
        ("request", request.as_str()),
        ("form_token", form_token.as_str()),
        ("answer", "allow"),
    ];
    let path = "/oauth/consent";
    for origin in [None, Some("null"), Some("https://evil.test")] {
        let answer = browser
            .send(router, Method::POST, path, Some(&allow), origin)
            .await;
        answer.is_error_page(StatusCode::FORBIDDEN, "does not come from");
    }
    Browser::default()
        .post(router, path, &allow)
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "different browser");
    let wrong = [allow[0], ("form_token", "x"), allow[2]];
    browser
        .post(router, path, &wrong)
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "expired");

    // Deny: the app hears it, and the request ended.
    let mut denied = browser.clone();
    let deny = [allow[0], allow[1], ("answer", "deny")];
    let query = denied.post(router, path, &deny).await.to_client();
    assert_eq!(query["error"], "access_denied");
    assert!(!query.contains_key("code"));
    browser
        .post(router, path, &allow)
        .await
        .is_error_page(StatusCode::BAD_REQUEST, "expired");
}

#[tokio::test]
async fn a_local_account_signs_in_with_the_form() {
    let mut stack = stack("kairos_mcp_oauth_local_test", |config| {
        config.local_auth = true;
        config.oidc_issuer_url = None;
        config.oidc_audience = None;
        config.auth_max_failures = 3;
    })
    .await;
    let alice = member(&mut stack, "alice", OrgRole::Member);
    let hash = hash_password(PASSWORD).expect("hash");
    kairos_db::local_auth::set_password(&mut stack.conn, alice, &hash).expect("password");
    let router = &stack.router;
    let metadata = get(router, "/.well-known/oauth-protected-resource", None).await;
    assert_eq!(metadata.json()["kairos_oidc_issuer"], Value::Null);

    let client = register(router).await;
    let mut browser = Browser::default();
    let page = browser.get(router, &authorize_url(&client, &[])).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(!page.body.contains("identity provider"));
    let request = hidden(&page.body, "request");
    let form = |password: &'static str| {
        [
            ("request", request.clone()),
            ("email", "Alice@kairos.test ".to_string()),
            ("password", password.to_string()),
        ]
    };
    async fn submit(browser: &mut Browser, router: &Router, form: &[(&str, String)]) -> Answer {
        let form: Vec<(&str, &str)> = form.iter().map(|(n, v)| (*n, v.as_str())).collect();
        browser.post(router, "/oauth/login", &form).await
    }
    let wrong = submit(&mut browser, router, &form("wrong")).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert!(wrong.body.contains("not correct"), "{}", wrong.body);
    let signed_in = submit(&mut browser, router, &form(PASSWORD)).await;
    assert_eq!(
        signed_in.status,
        StatusCode::SEE_OTHER,
        "{}",
        signed_in.body
    );
    let page = browser.get(router, signed_in.location()).await;
    assert!(page.body.contains("alice@kairos.test"), "{}", page.body);

    // The throttle of the logins counts here too.
    let page = browser.get(router, &authorize_url(&client, &[])).await;
    let request = hidden(&page.body, "request");
    let form = |password: &str| {
        [
            ("request", request.clone()),
            ("email", "alice@kairos.test".to_string()),
            ("password", password.to_string()),
        ]
    };
    for _ in 0..3 {
        submit(&mut browser, router, &form("wrong")).await;
    }
    let locked = submit(&mut browser, router, &form(PASSWORD)).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(locked.headers.contains_key("retry-after"));
}

#[tokio::test]
async fn a_kairos_session_skips_the_sign_in_and_not_the_consent() {
    let mut stack = stack("kairos_mcp_oauth_session_test", |_| {}).await;
    let alice = member(&mut stack, "alice", OrgRole::Member);
    let token = kairos_server::local_auth::generate_session_token();
    kairos_db::local_auth::create_session(
        &mut stack.conn,
        kairos_db::local_auth::NewLocalSession {
            user_id: alice,
            token_hash: hash_session_token(&token),
            expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
        },
    )
    .expect("session");
    let router = &stack.router;
    let client = register(router).await;
    let mut browser = Browser::default();
    browser.cookies.insert("kairos_session".into(), token);
    let start = browser.get(router, &authorize_url(&client, &[])).await;
    assert_eq!(start.status, StatusCode::FOUND, "{}", start.body);
    assert!(
        start
            .location()
            .starts_with(&format!("{ORIGIN}/oauth/consent?"))
    );
    let page = browser.get(router, start.location()).await;
    assert!(page.body.contains("Allow"), "{}", page.body);
}

#[tokio::test]
async fn a_removed_member_loses_the_login_and_a_person_ends_their_own() {
    let mut stack = stack("kairos_mcp_oauth_removed_test", |_| {}).await;
    let alice = member(&mut stack, "alice", OrgRole::Member);
    let carol = member(&mut stack, "carol", OrgRole::Admin);
    let router = stack.router.clone();
    let http = reqwest::Client::new();
    let (alice_jwt, carol_jwt) = (
        user_token(&http, "alice").await,
        user_token(&http, "carol").await,
    );
    let client = register(&router).await;
    let tokens = log_in(&router, &client, "alice").await;
    let carols = log_in(&router, &client, "carol").await;
    assert_eq!(mcp_status(&router, &tokens.access).await, StatusCode::OK);

    let delete = async |path: String, bearer: &str| {
        let request = Request::builder()
            .method(Method::DELETE)
            .uri(path)
            .header("host", "localhost:41095")
            .header("authorization", format!("Bearer {bearer}"))
            .body(Body::empty())
            .expect("request");
        call(&router, request).await
    };
    let logins = async |bearer: &str| {
        let answer = get(&router, "/api/me/mcp-logins", Some(bearer)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        answer.json()["logins"].as_array().expect("logins").clone()
    };

    // Each person sees and ends their own login, and no other.
    let own = logins(&carol_jwt).await;
    assert_eq!(own.len(), 1);
    assert_eq!(own[0]["client_name"], "Codex");
    let path = format!("/api/me/mcp-logins/{}", own[0]["id"].as_str().expect("id"));
    assert_eq!(
        delete(path.clone(), &alice_jwt).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(mcp_status(&router, &carols.access).await, StatusCode::OK);
    assert_eq!(delete(path, &carol_jwt).await.status, StatusCode::OK);
    assert_eq!(
        mcp_status(&router, &carols.access).await,
        StatusCode::UNAUTHORIZED
    );
    assert!(logins(&carol_jwt).await.is_empty());

    // An admin removes alice: both tokens stop at once.
    let removed = delete(format!("/api/members/{alice}"), &carol_jwt).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    assert_eq!(
        mcp_status(&router, &tokens.access).await,
        StatusCode::UNAUTHORIZED
    );
    is_error(
        &refresh(&router, &client, &tokens.refresh).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );

    // Her return does not restore it.
    join(&mut stack, alice, OrgRole::Member);
    assert_eq!(
        mcp_status(&router, &tokens.access).await,
        StatusCode::UNAUTHORIZED
    );
    is_error(
        &refresh(&router, &client, &tokens.refresh).await,
        StatusCode::BAD_REQUEST,
        "invalid_grant",
    );

    // SCIM removes her too.
    let tokens = log_in(&router, &client, "alice").await;
    assert_eq!(mcp_status(&router, &tokens.access).await, StatusCode::OK);
    let scim = Request::builder()
        .method(Method::POST)
        .uri("/api/scim-tokens")
        .header("authorization", format!("Bearer {carol_jwt}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"name": "okta"}).to_string()))
        .expect("request");
    let scim = call(&router, scim).await;
    assert_eq!(scim.status, StatusCode::CREATED, "{}", scim.body);
    let scim = scim.json()["token"].as_str().expect("token").to_string();
    let removed = delete(format!("/scim/v2/Users/{alice}"), &scim).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        mcp_status(&router, &tokens.access).await,
        StatusCode::UNAUTHORIZED
    );
    join(&mut stack, alice, OrgRole::Member);
    assert_eq!(
        mcp_status(&router, &tokens.access).await,
        StatusCode::UNAUTHORIZED
    );
    assert_ne!(carol, alice);
}
