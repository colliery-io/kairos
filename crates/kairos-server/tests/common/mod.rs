//! Shared integration-test helpers (KAIROS-T-0017/T-0018, restructured for
//! the KAIROS-T-0024 client-backed suite): scratch-database lifecycle
//! against the live compose Postgres, real Dex tokens via the password
//! grant, a real ephemeral-port server for `kairos_client::KairosClient`
//! (the standard way API tests talk to the router), and in-process
//! requests for the protocol-level cases that stay raw (malformed tokens,
//! raw WS handshakes, MCP, OpenAPI probes).
//!
//! Each `tests/*.rs` binary compiles this module independently and uses a
//! different subset, so unused-item lints are expected noise here.
#![allow(dead_code)]

pub mod bedrock_http;
pub mod chat_http;
pub mod embed_http;
pub mod git_http;
pub mod github_http;
pub mod hook_http;
pub mod issues_http;
#[path = "../../../kairos-db/tests/common/scratch.rs"]
pub mod scratch;

pub use scratch::scratch_db_name;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use kairos_client::KairosClient;
use kairos_server::config::{AppConfig, LogFormat};

/// Same default as `.angreal/task_db.py`'s `DATABASE_URL`.
pub const DEFAULT_DATABASE_URL: &str = "postgres://kairos:kairos@localhost:41432/kairos";

/// The live dev/test issuer (`.angreal/dex/config.yaml`).
pub const ISSUER: &str = "http://localhost:41558/dex";

/// The audience the server accepts = the client id user tokens are minted
/// through: Dex sets `aud` to the requesting OAuth client id, so user
/// tokens are obtained via the `kairos-cli` public client (KAIROS-T-0017).
pub const AUDIENCE: &str = "kairos-cli";

/// The compose Postgres admin URL (`DATABASE_URL` env or the default).
pub fn admin_database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string())
}

/// The URL of a scratch database: replaces the database name (final path
/// segment) with this run's name for `db_name` ([`scratch_db_name`],
/// KAIROS-T-0445).
pub fn with_database(url: &str, db_name: &str) -> String {
    let (base, _) = url
        .rsplit_once('/')
        .expect("DATABASE_URL must contain a database path segment");
    format!("{base}/{}", scratch_db_name(db_name))
}

/// Attempts for each transient scratch-DB lifecycle op against the SHARED
/// compose Postgres (KAIROS-T-0048).
///
/// The scratch-DB lifecycle (`connect` / `DROP DATABASE ... FORCE` /
/// `CREATE DATABASE`) runs against a Postgres shared by every integration
/// binary. Under a burst of concurrent provisioning any single step can hit
/// a momentary, self-clearing error — a `too many clients` spike, a connect
/// refused while another binary's `DROP ... FORCE` terminates backends, or
/// server-side create-database contention. Single-shotting these with
/// `.expect(...)` turns such a blip into an instant early-setup panic before
/// any assertion runs (the T-0048 flake signature). Bounded backoff absorbs
/// the blip without touching any product code or weakening any assertion; a
/// genuinely-down stack still fails fast enough (a few hundred ms total).
const DB_SETUP_ATTEMPTS: u32 = 6;

/// Base backoff between scratch-DB retry attempts; doubles each attempt,
/// capped at [`DB_SETUP_BACKOFF_CAP`].
const DB_SETUP_BACKOFF_BASE: std::time::Duration = std::time::Duration::from_millis(50);

/// Ceiling on the per-attempt backoff.
const DB_SETUP_BACKOFF_CAP: std::time::Duration = std::time::Duration::from_secs(2);

/// Run a transient shared-Postgres op with bounded exponential backoff,
/// panicking (with the last error) only after [`DB_SETUP_ATTEMPTS`] failures.
fn retry_db<T, E: std::fmt::Display>(what: &str, mut op: impl FnMut() -> Result<T, E>) -> T {
    let mut backoff = DB_SETUP_BACKOFF_BASE;
    for attempt in 1..=DB_SETUP_ATTEMPTS {
        match op() {
            Ok(value) => return value,
            Err(e) if attempt < DB_SETUP_ATTEMPTS => {
                eprintln!(
                    "[test-harness] {what} failed (attempt {attempt}/{DB_SETUP_ATTEMPTS}): {e}; \
                     retrying in {backoff:?}"
                );
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(DB_SETUP_BACKOFF_CAP);
            }
            Err(e) => panic!("{what} failed after {DB_SETUP_ATTEMPTS} attempts: {e}"),
        }
    }
    unreachable!("loop returns or panics on the final attempt")
}

/// Connect to the shared compose Postgres admin database, retrying transient
/// failures ([`retry_db`]).
fn connect_admin() -> PgConnection {
    let admin_url = admin_database_url();
    retry_db(
        &format!(
            "connect to compose postgres at {admin_url} (is the stack up? `angreal services up`)"
        ),
        || PgConnection::establish(&admin_url),
    )
}

/// Drop (if present) and recreate the scratch database for `scratch_db`
/// on the shared compose server (shared-services discipline: each test
/// owns its own database and nothing else). The name is this run's name
/// for the base ([`scratch_db_name`], KAIROS-T-0445), so two runs at once
/// never touch each other's databases.
///
/// Returns the admin connection as a [`ScratchConn`]: it derefs to the
/// `PgConnection` and drops the scratch database when it goes out of
/// scope, also when the test panics. Keep it alive for the whole test.
///
/// Every step retries transient shared-Postgres errors with bounded backoff
/// (KAIROS-T-0048): the target database name is unique per run, so the
/// `DROP`/`CREATE` pair is idempotent under retry and re-running it after a
/// partial failure never clobbers another binary's state.
pub fn recreate_scratch_db(scratch_db: &str) -> ScratchConn {
    let name = scratch_db_name(scratch_db);
    let mut admin_conn = connect_admin();
    retry_db("dropping scratch database", || {
        sql_query(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")).execute(&mut admin_conn)
    });
    retry_db("creating scratch database", || {
        sql_query(format!("CREATE DATABASE {name}")).execute(&mut admin_conn)
    });
    ScratchConn {
        conn: admin_conn,
        name,
    }
}

/// The admin connection of a scratch database: it derefs to the
/// `PgConnection`, and dropping it drops the database (errors ignored, see
/// [`scratch::ScratchGuard`]).
pub struct ScratchConn {
    conn: PgConnection,
    name: String,
}

impl std::ops::Deref for ScratchConn {
    type Target = PgConnection;

    fn deref(&self) -> &PgConnection {
        &self.conn
    }
}

impl std::ops::DerefMut for ScratchConn {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.conn
    }
}

impl Drop for ScratchConn {
    fn drop(&mut self) {
        scratch::drop_quietly(&mut self.conn, &self.name);
    }
}

/// The URL of a scratch database that owns its [`ScratchConn`]: it derefs
/// to (and displays as) the URL, and dropping it drops the database. For
/// fixture helpers that hand back only the URL.
pub struct ScratchUrl {
    url: String,
    _admin: ScratchConn,
}

impl ScratchUrl {
    pub fn new(admin: ScratchConn, url: String) -> Self {
        Self { url, _admin: admin }
    }
}

impl std::ops::Deref for ScratchUrl {
    type Target = str;

    fn deref(&self) -> &str {
        &self.url
    }
}

impl std::fmt::Display for ScratchUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.url)
    }
}

/// Drop the scratch database after the test (retries transient errors,
/// KAIROS-T-0048).
pub fn drop_scratch_db(admin_conn: &mut PgConnection, scratch_db: &str) {
    let name = scratch_db_name(scratch_db);
    retry_db("dropping scratch database after test", || {
        sql_query(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")).execute(admin_conn)
    });
}

/// Obtain a real token from the live Dex via the password grant.
pub async fn dex_token(
    http: &reqwest::Client,
    client_id: &str,
    client_secret: Option<&str>,
    username: &str,
    password: &str,
) -> String {
    let mut form = vec![
        ("grant_type", "password"),
        ("username", username),
        ("password", password),
        ("scope", "openid email profile"),
        ("client_id", client_id),
    ];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    let response: Value = http
        .post(format!("{ISSUER}/token"))
        .form(&form)
        .send()
        .await
        .unwrap_or_else(|e| panic!("cannot reach Dex at {ISSUER}: {e} (is the stack up?)"))
        .error_for_status()
        .unwrap_or_else(|e| panic!("password grant for {username} failed: {e}"))
        .json()
        .await
        .expect("token response is JSON");
    response["access_token"]
        .as_str()
        .expect("access_token present")
        .to_string()
}

/// A user token from the seeded `kairos-cli` public client
/// (`.angreal/dex/config.yaml` static passwords are `{user}-password`).
pub async fn user_token(http: &reqwest::Client, user: &str) -> String {
    dex_token(
        http,
        "kairos-cli",
        None,
        &format!("{user}@kairos.test"),
        &format!("{user}-password"),
    )
    .await
}

/// The standard test config: multi-tenant with `kairos.test` as the base
/// domain (tests usually resolve tenants via `X-Tenant`).
pub fn base_config(scratch_url: &str) -> AppConfig {
    AppConfig {
        database_url: scratch_url.to_string(),
        pool_size: 16,
        pool_min_idle: 0,
        job_pool_size: 6,
        bind_addr: "127.0.0.1:0".parse().expect("addr"),
        oidc_issuer_url: Some(ISSUER.to_string()),
        oidc_audience: Some(AUDIENCE.to_string()),
        base_domain: Some("kairos.test".to_string()),
        single_tenant: None,
        single_tenant_name: None,
        auto_join_domains: vec![],
        deployment_admins: vec![],
        log_level: "info".to_string(),
        log_format: LogFormat::Json,
        // The dev Swagger UI is opt-in (KAIROS-T-0023); tests that need it
        // flip this on a copy.
        dev_ui: false,
        // GUI serving (KAIROS-T-0039): no dist dir by default (tests that
        // exercise the SPA fallback set one on a copy).
        web_dist: None,
        // No background refresher in tests: they assert on exact embedding
        // counts, and a sweep running underneath would make those flaky.
        embed_refresh_secs: 0,
        code_index_dir: None,
        role: Default::default(),
        code_index_poll_secs: 0,
        code_index_threads: 4,
        code_index_min_rebuild_secs: 0,
        code_index_ref_days: 30,
        code_index_deps_cap_mb: 10240,
        code_index_min_free_mb: 5120,
        code_index_scip_memory_mib: 0,
        code_index_deps_env: Vec::new(),
        code_index_tool_downloads: false,
        web_client_id: "kairos-web".to_string(),
        api_bearer: kairos_server::config::ApiBearer::AccessToken,
        web_client_secret: None,
        // Forge integration (KAIROS-T-0097): configured by default so the
        // connection surface is exercisable; tests that need the
        // unconfigured 501 path clear these on a copy.
        public_url: Some("https://kairos.test".to_string()),
        webhook_signing_key: Some("test-webhook-signing-key".to_string()),
        secrets_key: None,
        // KAIROS-T-0196: no trace export in tests. Spans are still created — the
        // request span is unconditional — they just go nowhere, which is what an
        // unconfigured deployment does too.
        otel_endpoint: None,
        otel_sample_ratio: 1.0,
        auth_max_failures: 5,
        auth_failure_window_secs: 300,
        auth_lockout_secs: 60,
        auth_cache_secs: 60,
        request_timeout_secs: 30,
        trusted_proxy: false,
        local_auth: false,
        session_ttl_secs: 14 * 24 * 60 * 60,
        api_key_ttl_days: 90,
        stale_claim_days: 14,
        notice_limit_per_hour: 20,
        image_upload_limit_per_hour: 60,
        api_key_rotation_grace_secs: 24 * 60 * 60,
        jobs: Default::default(),
        webhooks: Default::default(),
        writeback: Default::default(),
        cli_download_url: None,
        cli_dir: None,
        pages: Default::default(),
        images: Default::default(),
        bootstrap_admin: None,
        bootstrap_password: None,
        bootstrap_password_hash: None,
    }
}

/// A team for the delivery board of a fixture (COLLIERY-T-0230): a row in
/// `teams` and nothing more, inserted in the CURRENT `search_path` tenant
/// schema. Returns the id to give to `kairos_db::create_board`.
///
/// A delivery board always has a team, so a fixture that makes a delivery
/// board directly must make its team first. The team has no members and no
/// delivery board of its own: it implies no capability for any user, and
/// the fixture stays as it was in all other respects.
pub fn seed_team(conn: &mut PgConnection, name: &str, slug: &str) -> uuid::Uuid {
    use kairos_db::schema::teams;
    diesel::insert_into(teams::table)
        .values(kairos_db::models::teams::NewTeam {
            name: name.to_string(),
            slug: slug.to_string(),
            team_type: kairos_db::models::TeamType::StreamAligned,
        })
        .returning(teams::id)
        .get_result(conn)
        .unwrap_or_else(|e| panic!("inserting team {slug:?}: {e}"))
}

/// A team for the docs of a fixture (KAIROS-A-0094): `members` write the
/// documents that it owns. It has no board, so the codes of its documents
/// have the prefix of the tenant. Call it on the schema of the tenant.
pub fn docs_team(conn: &mut PgConnection, slug: &str, members: &[uuid::Uuid]) -> uuid::Uuid {
    use kairos_db::schema::team_members;
    let team_id = seed_team(conn, slug, slug);
    for user_id in members {
        diesel::insert_into(team_members::table)
            .values(kairos_db::models::teams::NewTeamMember {
                team_id,
                user_id: *user_id,
            })
            .execute(conn)
            .unwrap_or_else(|e| panic!("a member of {slug:?}: {e}"));
    }
    team_id
}

/// [`docs_team`] that also owns the ADR board `adrs`: `members` write the ADRs
/// that a test creates there. The board has no team when a tenant is new, and
/// then only an organization admin writes its ADRs.
pub fn adr_team(conn: &mut PgConnection, slug: &str, members: &[uuid::Uuid]) -> uuid::Uuid {
    use kairos_db::schema::boards;
    let team_id = docs_team(conn, slug, members);
    diesel::update(boards::table.filter(boards::slug.eq("adrs")))
        .set(boards::team_id.eq(team_id))
        .execute(conn)
        .expect("the team of the ADR board");
    team_id
}

/// One in-process request against the production router: any method/URI,
/// optional bearer token, extra headers, optional JSON body. Returns the
/// status and the parsed JSON body (`Null` for empty bodies).
pub async fn request(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    // KAIROS-T-0792 (KAIROS-A-0087): a create takes no content. A create
    // body with text is sent with no content, and the text goes in an
    // update of version 1 after the create, as kairos-client does. The
    // answer has the status of the create and the item after the update.
    if let Some((family, text, create)) = create_with_text(&method, uri, body.as_ref()) {
        let (status, created) =
            request_raw(router, method, uri, token, headers, Some(create)).await;
        if !status.is_success()
            || text.trim().is_empty()
            || created["content"] == Value::String(text.clone())
        {
            return (status, created);
        }
        let code = created["short_code"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let version = created["version"].clone();
        let (filled, item) = request_raw(
            router,
            Method::PATCH,
            &format!("/api/{family}/{code}"),
            token,
            headers,
            Some(serde_json::json!({ "content": text, "version": version })),
        )
        .await;
        assert!(
            filled.is_success(),
            "the update after the create: {filled} {item}"
        );
        return (status, item);
    }
    request_raw(router, method, uri, token, headers, body).await
}

/// A create of an item (`POST /api/{family}`) whose body has `content`: the
/// family, the text (maybe empty), and the body with no content
/// (KAIROS-T-0792).
pub fn create_with_text(
    method: &Method,
    uri: &str,
    body: Option<&Value>,
) -> Option<(String, String, Value)> {
    if method != Method::POST {
        return None;
    }
    let path = uri.split('?').next().unwrap_or(uri);
    let family = path.strip_prefix("/api/")?;
    if !["tasks", "initiatives", "strategies", "documents", "adrs"].contains(&family) {
        return None;
    }
    let mut create = body?.clone();
    let text = create.as_object_mut()?.remove("content")?;
    let text = text.as_str().unwrap_or_default().to_string();
    Some((family.to_string(), text, create))
}

/// [`request`] as it is: no change of a create body.
pub async fn request_raw(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = match body {
        Some(json) => builder
            .header("content-type", "application/json")
            .body(Body::from(json.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let body: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("non-JSON body: {e}"))
    };
    (status, body)
}

/// The `error.code` of an S-0005 error envelope (panics on any other
/// shape).
pub fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or_else(|| {
        panic!("expected S-0005 error envelope, got: {body}");
    })
}

/// A live instance of the production router on an ephemeral local port —
/// what `KairosClient`-backed tests (KAIROS-T-0024) talk to. The serve
/// task lives until the test process exits (tests are one `#[tokio::test]`
/// each, so nothing outlives its runtime).
pub struct TestServer {
    /// The bound address (`127.0.0.1:{port}`).
    pub addr: std::net::SocketAddr,
    /// `http://127.0.0.1:{port}`.
    pub base_url: String,
}

/// Serve `router` on an ephemeral 127.0.0.1 port.
pub async fn spawn_server(router: Router) -> TestServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binding an ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("test server");
    });
    TestServer {
        addr,
        base_url: format!("http://{addr}"),
    }
}

impl TestServer {
    /// A typed client for this server: fixed bearer token, tenant via the
    /// `X-Tenant` fallback.
    pub fn client(&self, token: &str, tenant: &str) -> KairosClient {
        KairosClient::with_static_token(&self.base_url, token).with_tenant(tenant)
    }

    /// A typed client WITHOUT tenant resolution (cross-tenant
    /// deployment-admin routes, tenant-failure probes).
    pub fn client_untenanted(&self, token: &str) -> KairosClient {
        KairosClient::with_static_token(&self.base_url, token)
    }
}

/// Turn the board policy `parent_gate` off for the board (KAIROS-T-0641),
/// for a fixture that walks a task to Active under an initiative that it
/// does not walk to Active. The client needs `configure_boards` on the
/// board. `board` is the slug or the id of the board.
pub async fn parent_gate_off(client: &KairosClient, board: &str) {
    let detail = client.get_board(board).await.expect("the board");
    client
        .update_board(
            &detail.board.id,
            &kairos_client::types_org::UpdateBoardRequest {
                parent_gate: Some(false),
                ..Default::default()
            },
        )
        .await
        .expect("parent_gate off");
}
