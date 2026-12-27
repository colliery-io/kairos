//! KAIROS-T-0884, KAIROS-T-0889 (KAIROS-A-0088): the slug of a template and
//! of a metadata definition has the rule of the slug of a team, a board and
//! a stream. Until 0.30.0 a slug that breaks the rule
//! works and gives a warning: the header `Kairos-Warning` on REST, a
//! `Warning:` line on MCP. In 0.30.0 the write refuses it.
//!
//! Against the live compose stack (Postgres + Dex).

mod common;

use std::sync::Arc;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use serde_json::{Value, json};
use uuid::Uuid;

use common::{
    AUDIENCE, ISSUER, base_config, recreate_scratch_db, spawn_server, user_token, with_database,
};
use kairos_db::models::{NewOrganizationMember, OrgRole};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::middleware::auth::Authenticator;

const SCRATCH_DB: &str = "kairos_slug_warning_t0889_test";

fn user_id(conn: &mut PgConnection, email: &str) -> Uuid {
    users::table
        .filter(users::email.eq(email))
        .select(users::id)
        .first(conn)
        .expect("user row")
}

/// One JSON-RPC message of an MCP response: plain JSON or SSE `data:`.
fn rpc_message(body: &str) -> Value {
    if let Ok(value) = serde_json::from_str::<Value>(body)
        && value.get("jsonrpc").is_some()
    {
        return value;
    }
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
        .find(|value| value.get("jsonrpc").is_some())
        .unwrap_or_else(|| panic!("no JSON-RPC message in {body:?}"))
}

/// A minimal MCP session over HTTP.
struct Mcp {
    http: reqwest::Client,
    url: String,
    token: String,
    session: Option<String>,
    next_id: i64,
}

impl Mcp {
    async fn post(&mut self, body: Value) -> (reqwest::StatusCode, String) {
        let mut request = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("x-tenant", "acme")
            .header("accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        let response = request.send().await.expect("MCP request");
        let status = response.status();
        if let Some(session) = response.headers().get("mcp-session-id") {
            self.session = Some(session.to_str().expect("session id").to_string());
        }
        (status, response.text().await.expect("MCP body"))
    }

    async fn connect(base_url: &str, token: &str) -> Mcp {
        let mut mcp = Mcp {
            http: reqwest::Client::new(),
            url: format!("{base_url}/mcp"),
            token: token.to_string(),
            session: None,
            next_id: 0,
        };
        let (status, body) = mcp
            .post(json!({
                "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "kairos-t0884", "version": "0.0.0"},
                },
            }))
            .await;
        assert!(status.is_success(), "initialize: {body}");
        let (status, body) = mcp
            .post(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        assert!(status.is_success(), "initialized: {body}");
        mcp
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        self.next_id += 1;
        let (status, body) = self
            .post(json!({
                "jsonrpc": "2.0", "id": self.next_id, "method": "tools/call",
                "params": {"name": tool, "arguments": arguments},
            }))
            .await;
        assert!(status.is_success(), "{tool}: {body}");
        let result = rpc_message(&body)["result"].clone();
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool} gave no text: {result}"))
            .to_string();
        (text, result["isError"].as_bool().unwrap_or(false))
    }
}

async fn rest(
    base_url: &str,
    token: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> (u16, Value, Vec<String>) {
    let mut request = reqwest::Client::new()
        .request(method, format!("{base_url}{path}"))
        .bearer_auth(token)
        .header("x-tenant", "acme");
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.expect("request");
    let status = response.status().as_u16();
    let warnings = response
        .headers()
        .get_all("kairos-warning")
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_string))
        .collect();
    (
        status,
        response.json::<Value>().await.unwrap_or(Value::Null),
        warnings,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slug_that_breaks_the_rule_gives_a_warning() {
    let _admin_conn = recreate_scratch_db(SCRATCH_DB);
    let scratch_url = with_database(&common::admin_database_url(), SCRATCH_DB);
    let mut conn = PgConnection::establish(&scratch_url).expect("connecting to scratch database");
    run_public_migrations(&mut conn).expect("running public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    let org_id: Uuid = organizations::table
        .filter(organizations::slug.eq("acme"))
        .select(organizations::id)
        .first(&mut conn)
        .expect("acme org row");
    let http = reqwest::Client::new();
    let svc_token = user_token(&http, "svc").await;
    let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
    let auth = Arc::new(
        Authenticator::discover(ISSUER, AUDIENCE)
            .await
            .expect("OIDC discovery against live Dex"),
    );
    let state = app::state_with(base_config(&scratch_url), pool, auth);
    let server = spawn_server(app::router(state)).await;
    let base = server.base_url.clone();
    let admin = server.client(&svc_token, "acme");
    let _ = admin.whoami().await;
    diesel::insert_into(organization_members::table)
        .values(NewOrganizationMember {
            organization_id: org_id,
            user_id: user_id(&mut conn, "svc@kairos.test"),
            role: OrgRole::Admin,
        })
        .execute(&mut conn)
        .expect("membership");
    let post = reqwest::Method::POST;
    let patch = reqwest::Method::PATCH;
    let is_the_warning = |text: &str, slug: &str| {
        text.contains(slug) && text.contains("^[a-z][a-z0-9_-]{1,62}$") && text.contains("0.30.0")
    };

    // 1. REST create: a slug that breaks the rule works, with the warning.
    let (status, bad, warnings) = rest(
        &base,
        &svc_token,
        post.clone(),
        "/api/templates",
        Some(json!({"name": "Old", "slug": "Not A Slug"})),
    )
    .await;
    assert_eq!(status, 201, "{bad}");
    assert_eq!(bad["slug"], "Not A Slug");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(is_the_warning(&warnings[0], "Not A Slug"), "{warnings:?}");

    // A write that fails has no warning: the slug is taken.
    let (status, answer, warnings) = rest(
        &base,
        &svc_token,
        post.clone(),
        "/api/templates",
        Some(json!({"name": "Old again", "slug": "Not A Slug"})),
    )
    .await;
    assert_eq!(status, 422, "{answer}");
    assert!(warnings.is_empty(), "{warnings:?}");

    // The form of a UUID breaks the rule too.
    let (status, answer, warnings) = rest(
        &base,
        &svc_token,
        post.clone(),
        "/api/templates",
        Some(json!({"name": "Id", "slug": "abcdef12-0000-7000-8000-000000000003"})),
    )
    .await;
    assert_eq!(status, 201, "{answer}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");

    // 2. A correct slug has no warning.
    let (status, good, warnings) = rest(
        &base,
        &svc_token,
        post.clone(),
        "/api/templates",
        Some(json!({"name": "New", "slug": "support-request"})),
    )
    .await;
    assert_eq!(status, 201, "{good}");
    assert!(warnings.is_empty(), "{warnings:?}");

    // 3. REST update: only a NEW slug that breaks the rule gives the
    // warning. The other fields of a template with an old slug do not, and
    // the same slug again does not.
    let bad_path = format!("/api/templates/{}", bad["id"].as_str().expect("id"));
    for body in [
        json!({"content": "## Goal"}),
        json!({"slug": "Not A Slug", "name": "Old 2"}),
    ] {
        let (status, answer, warnings) =
            rest(&base, &svc_token, patch.clone(), &bad_path, Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert!(warnings.is_empty(), "{warnings:?}");
    }
    let good_path = format!("/api/templates/{}", good["id"].as_str().expect("id"));
    // A slug with a character that a header cannot hold still warns.
    let (status, answer, warnings) = rest(
        &base,
        &svc_token,
        patch.clone(),
        &good_path,
        Some(json!({"slug": "café"})),
    )
    .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["slug"], "café");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(is_the_warning(&warnings[0], "caf"), "{warnings:?}");

    // 4. MCP: the same rule, as a line of the text.
    let mut mcp = Mcp::connect(&base, &svc_token).await;
    let (text, error) = mcp
        .call(
            "save_template",
            json!({"name": "Agent", "slug": "Agent Slug"}),
        )
        .await;
    assert!(!error, "{text}");
    assert!(text.contains("Warning: "), "{text}");
    assert!(is_the_warning(&text, "Agent Slug"), "{text}");
    let (text, error) = mcp
        .call(
            "save_template",
            json!({"template": "Agent Slug", "slug": "agent-slug"}),
        )
        .await;
    assert!(!error, "{text}");
    assert!(!text.contains("Warning: "), "{text}");
    let (text, error) = mcp
        .call(
            "save_template",
            json!({"template": "agent-slug", "slug": "Agent 2"}),
        )
        .await;
    assert!(!error, "{text}");
    assert!(text.contains("Warning: "), "{text}");
    assert!(is_the_warning(&text, "Agent 2"), "{text}");

    // 5. A metadata definition has the same rule (KAIROS-T-0889). The
    // default definitions of a new organization follow it.
    let (status, list, _) = rest(
        &base,
        &svc_token,
        reqwest::Method::GET,
        "/api/metadata-definitions?limit=200",
        None,
    )
    .await;
    assert_eq!(status, 200, "{list}");
    let defaults = list["items"].as_array().expect("items");
    assert!(!defaults.is_empty(), "{list}");
    for definition in defaults {
        let slug = definition["slug"].as_str().expect("slug");
        assert!(kairos_core::slug::is_valid_slug(slug), "{slug}");
    }
    let field =
        |name: &str, slug: &str| json!({"name": name, "slug": slug, "field_type": "string"});
    for (body, status_expected, warned) in [
        (field("Severity", "severity=high"), 201, true),
        // A write that fails has no warning: the slug is taken.
        (field("Again", "severity=high"), 422, false),
        (field("Region", "sales-region"), 201, false),
    ] {
        let (status, answer, warnings) = rest(
            &base,
            &svc_token,
            post.clone(),
            "/api/metadata-definitions",
            Some(body),
        )
        .await;
        assert_eq!(status, status_expected, "{answer}");
        assert_eq!(warnings.len(), usize::from(warned), "{warnings:?}");
        if warned {
            assert!(
                is_the_warning(&warnings[0], "severity=high"),
                "{warnings:?}"
            );
            assert!(
                warnings[0].contains("The metadata definition slug"),
                "{warnings:?}"
            );
        }
    }
    let (_, list, _) = rest(
        &base,
        &svc_token,
        reqwest::Method::GET,
        "/api/metadata-definitions?limit=200",
        None,
    )
    .await;
    let old = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|d| d["slug"] == "severity=high")
        .expect("the definition with the old slug")
        .clone();
    let old_path = format!(
        "/api/metadata-definitions/{}",
        old["id"].as_str().expect("id")
    );
    for (body, warned) in [
        (json!({"name": "Severity 2"}), false),
        (
            json!({"slug": "severity=high", "name": "Severity 3"}),
            false,
        ),
        (json!({"slug": "Severity Level"}), true),
        (json!({"slug": "severity"}), false),
    ] {
        let (status, answer, warnings) = rest(
            &base,
            &svc_token,
            patch.clone(),
            &old_path,
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(warnings.len(), usize::from(warned), "{body}: {warnings:?}");
    }
    for (arguments, warned) in [
        (
            json!({"name": "Agent field", "slug": "Agent Field", "field_type": "string"}),
            true,
        ),
        (
            json!({"definition": "Agent Field", "slug": "agent-field"}),
            false,
        ),
        (
            json!({"definition": "agent-field", "slug": "Field 2"}),
            true,
        ),
    ] {
        let (text, error) = mcp.call("save_metadata_definition", arguments).await;
        assert!(!error, "{text}");
        assert_eq!(
            text.contains("Warning: The metadata definition slug"),
            warned,
            "{text}"
        );
    }
}
