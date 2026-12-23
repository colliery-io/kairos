//! KAIROS-T-0794 (KAIROS-A-0088): `content` on a create is gone in 0.26.0.
//! The shim of KAIROS-T-0793 took it with a warning in 0.23, 0.24 and 0.25.
//! REST refuses a create body with content, and the refusal names the
//! update. MCP `create_item` refuses `content` and its aliases `body` and
//! `text`, and the refusal names `update_item`. A refused create writes no
//! item. A create with no content writes the template.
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
use kairos_client::types_org::CreateTeamRequest;
use kairos_db::models::{NewOrganizationMember, OrgRole};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::middleware::auth::Authenticator;

const SCRATCH_DB: &str = "kairos_content_on_create_t0793_test";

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
                    "clientInfo": {"name": "kairos-t0793-shim", "version": "0.0.0"},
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
async fn content_on_a_create_works_with_a_deprecation_warning() {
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
    admin
        .create_team(&CreateTeamRequest {
            name: "Web".into(),
            slug: "web".into(),
            code_prefix: "WEB".into(),
            team_type: None,
        })
        .await
        .expect("team");
    let tasks = |conn: &mut PgConnection| -> i64 {
        use kairos_db::schema::tasks::dsl;
        dsl::tasks.count().get_result(conn).expect("the tasks")
    };
    let mut tenant_conn = PgConnection::establish(&scratch_url).expect("the scratch database");
    diesel::sql_query("SET search_path TO org_acme, public")
        .execute(&mut tenant_conn)
        .expect("pinning search_path");

    // 1. REST: a create body with content is refused, the refusal names the
    // field, the release and the update, and no item is written.
    for (path, body) in [
        (
            "/api/tasks",
            json!({"board_id": "web-delivery", "title": "Old client", "content": "The old way."}),
        ),
        (
            "/api/documents",
            json!({"board": "web-delivery", "title": "Old doc", "content": "Old text."}),
        ),
        (
            "/api/strategies",
            json!({"board_id": "strategy", "title": "Old strategy", "content": "Old text."}),
        ),
    ] {
        let (status, answer, _) =
            rest(&base, &svc_token, reqwest::Method::POST, path, Some(body)).await;
        assert!(status == 400 || status == 422, "{path}: {status} {answer}");
        let text = answer.to_string();
        assert!(
            text.contains("content") && text.contains("0.26.0") && text.contains("update"),
            "{path}: {text}"
        );
    }
    assert_eq!(
        tasks(&mut tenant_conn),
        0,
        "a refused create writes no task"
    );

    // 2. REST with no content, or with an empty one: the template.
    for body in [
        json!({"board_id": "web-delivery", "title": "New client"}),
        json!({"board_id": "web-delivery", "title": "Empty content", "content": "  "}),
    ] {
        let (status, answer, _) = rest(
            &base,
            &svc_token,
            reqwest::Method::POST,
            "/api/tasks",
            Some(body),
        )
        .await;
        assert_eq!(status, 201, "{answer}");
        assert!(
            answer["content"]
                .as_str()
                .is_some_and(|c| c.starts_with("## Objective")),
            "{answer}"
        );
    }

    // 3. MCP: `content` and its aliases `body` and `text` are refused, and
    // the refusal names `update_item`.
    let mut mcp = Mcp::connect(&base, &svc_token).await;
    for argument in ["content", "body", "text"] {
        let mut arguments = json!({"item_type": "task", "board": "web-delivery",
                                   "title": format!("Old agent {argument}")});
        arguments[argument] = json!("Old agent text.");
        let (text, error) = mcp.call("create_item", arguments).await;
        assert!(error, "{argument}: {text}");
        assert!(
            text.contains("content") && text.contains("0.26.0") && text.contains("`update_item`"),
            "{argument}: {text}"
        );
    }
    assert_eq!(
        tasks(&mut tenant_conn),
        2,
        "a refused create writes no task"
    );
    let (text, error) = mcp
        .call(
            "create_item",
            json!({"item_type": "task", "board": "web-delivery", "title": "New agent"}),
        )
        .await;
    assert!(!error, "{text}");
    assert!(
        text.contains("Content of version 1, from the template"),
        "{text}"
    );

    // KAIROS-T-0819 (KAIROS-A-0090): a strategy has no hypothesis. The
    // create and the update refuse the field and name it, on REST and MCP.
    let (status, body, _) = rest(
        &base,
        &svc_token,
        reqwest::Method::POST,
        "/api/strategies",
        Some(
            json!({"board_id": "strategy", "title": "Old strategy", "hypothesis": "If we ship it"}),
        ),
    )
    .await;
    assert!(status == 400 || status == 422, "{status} {body}");
    assert!(body.to_string().contains("hypothesis"), "{body}");
    let (status, body, _) = rest(
        &base,
        &svc_token,
        reqwest::Method::POST,
        "/api/strategies",
        Some(json!({"board_id": "strategy", "title": "New strategy"})),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    assert!(body.get("hypothesis").is_none(), "{body}");
    let strategy_code = body["short_code"].as_str().expect("code").to_string();
    let (status, body, _) = rest(
        &base,
        &svc_token,
        reqwest::Method::PATCH,
        &format!("/api/strategies/{strategy_code}"),
        Some(json!({"content": "New text.", "version": 1, "hypothesis": "Changed"})),
    )
    .await;
    assert!(status == 400 || status == 422, "{status} {body}");
    assert!(body.to_string().contains("hypothesis"), "{body}");
    for (tool, arguments) in [
        (
            "create_item",
            json!({"item_type": "strategy", "board": "strategy", "title": "Old agent strategy",
                   "hypothesis": "If we ship it"}),
        ),
        (
            "update_item",
            json!({"short_code": strategy_code, "content": "New text.", "version": 1,
                   "hypothesis": "Changed"}),
        ),
    ] {
        let (text, error) = mcp.call(tool, arguments).await;
        assert!(error, "{tool}: {text}");
        assert!(text.contains("hypothesis"), "{tool}: {text}");
    }
    let (text, error) = mcp
        .call("get_item", json!({"short_code": strategy_code}))
        .await;
    assert!(!error, "{text}");
    assert!(!text.contains("hypothesis"), "{text}");

    // 4. kairos-client sends no content: a create with text is version 2
    // and gives no warning (the client writes the text as an update).
    let created = admin
        .create_task(&kairos_client::types::CreateTaskRequest {
            board_id: Some("web-delivery".into()),
            column_id: None,
            title: "From the client".into(),
            content: "Client text.".into(),
            task_type: None,
            work_class: None,
            team_id: None,
            repository: None,
            from_team: None,
            parent: None,
        })
        .await
        .expect("the client create");
    assert_eq!(
        (created.content.as_str(), created.version),
        ("Client text.", 2)
    );
}
