//! KAIROS-T-0894 (KAIROS-A-0095): an ADR has an owner, a state and no board,
//! over REST and MCP against the booted production router.
//!
//! - who creates and writes an ADR: a member of the owner team, or an admin
//!   for the organization (KAIROS-A-0094);
//! - `decide`, `reopen` and `decision`, and the MCP tool `set_adr_state`: the
//!   right of the owner team and not of the creator, what a mark needs, and
//!   each refusal;
//! - a `supersedes` edge gives and takes the state superseded, and no caller
//!   sets it;
//! - the change of owner, with the code of the new owner;
//! - the 404 of an ADR board from before the migration names whose ADRs it
//!   held;
//! - the filter `state` of the search.
//!
//! The rules of the state are in `kairos-db/tests/adr_state.rs`, and the
//! races in `doc_owner_locks.rs`.
//!
//! Runs against the LIVE compose stack (`angreal services up`). The test
//! owns a scratch database.

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use diesel::connection::SimpleConnection;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use common::{
    AUDIENCE, ISSUER, base_config, error_code, recreate_scratch_db, request, user_token,
    with_database,
};
use kairos_db::models::{NewOrganizationMember, OrgRole};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::middleware::auth::Authenticator;

const TENANT: [(&str, &str); 1] = [("x-tenant", "acme")];
/// The tenant resolves from the host, as for each MCP request.
const HOST_HEADER: &str = "acme.kairos.test";

/// One in-process request against `/mcp`: the status, the headers and the
/// body.
async fn mcp_request(
    router: &Router,
    token: &str,
    session: Option<&str>,
    body: Value,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header("host", HOST_HEADER)
        .header("accept", "application/json, text/event-stream")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(session) = session {
        builder = builder.header("mcp-session-id", session);
    }
    let request = builder.body(Body::from(body.to_string())).expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

/// The JSON-RPC message of a response: plain JSON, or a `data:` line.
fn rpc_message(body: &str) -> Value {
    if let Ok(value) = serde_json::from_str::<Value>(body)
        && value.get("jsonrpc").is_some()
    {
        return value;
    }
    for line in body.lines() {
        if let Some(data) = line.strip_prefix("data:")
            && let Ok(value) = serde_json::from_str::<Value>(data.trim())
            && value.get("jsonrpc").is_some()
        {
            return value;
        }
    }
    panic!("no JSON-RPC message in response body: {body:?}");
}

/// Start an MCP session. Returns the id of the session, when the server
/// issues one (the endpoint is stateless, KAIROS-T-0392).
async fn connect(router: &Router, token: &str) -> Option<String> {
    let (status, headers, body) = mcp_request(
        router,
        token,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "kairos-t0894-test", "version": "0.0.0"},
            },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "initialize: {body}");
    let session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let (status, _, body) = mcp_request(
        router,
        token,
        session.as_deref(),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "initialized: {body}");
    session
}

/// Call one tool. Returns `(is_error, text)`.
async fn call(
    router: &Router,
    token: &str,
    session: Option<&str>,
    tool: &str,
    arguments: Value,
) -> (bool, String) {
    let (status, _, body) = mcp_request(
        router,
        token,
        session,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": tool, "arguments": arguments},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tool}: {body}");
    let result = rpc_message(&body)["result"].clone();
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool}: no text in {result}"))
        .to_string();
    (result["isError"] == true, text)
}

/// The tenant with the teams web and data. `svc` is the admin; alice is in
/// web, bob is in data.
struct World {
    conn: PgConnection,
    url: String,
    router: Router,
    svc: String,
    alice: String,
    bob: String,
    _scratch: common::ScratchConn,
}

impl World {
    async fn boot(scratch_db: &str) -> World {
        let scratch = recreate_scratch_db(scratch_db);
        let scratch_url = with_database(&common::admin_database_url(), scratch_db);
        let mut conn = PgConnection::establish(&scratch_url).expect("the scratch database");
        run_public_migrations(&mut conn).expect("public migrations");
        provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
        let org_id: Uuid = organizations::table
            .filter(organizations::slug.eq("acme"))
            .select(organizations::id)
            .first(&mut conn)
            .expect("acme");
        let http = reqwest::Client::new();
        let svc = user_token(&http, "svc").await;
        let alice = user_token(&http, "alice").await;
        let bob = user_token(&http, "bob").await;
        let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
        let auth = Arc::new(
            Authenticator::discover(ISSUER, AUDIENCE)
                .await
                .expect("OIDC discovery against live Dex"),
        );
        let router = app::router(app::state_with(base_config(&scratch_url), pool, auth));
        let mut world = World {
            conn,
            url: scratch_url.clone(),
            router,
            svc,
            alice,
            bob,
            _scratch: scratch,
        };
        let mut ids = Vec::new();
        for (token, email, role) in [
            (world.svc.clone(), "svc@kairos.test", OrgRole::Admin),
            (world.alice.clone(), "alice@kairos.test", OrgRole::Member),
            (world.bob.clone(), "bob@kairos.test", OrgRole::Member),
        ] {
            let _ = world.send(&token, "GET", "/api/whoami", Value::Null).await;
            let id: Uuid = users::table
                .filter(users::email.eq(email))
                .select(users::id)
                .first(&mut world.conn)
                .expect("the user");
            diesel::insert_into(organization_members::table)
                .values(NewOrganizationMember {
                    organization_id: org_id,
                    user_id: id,
                    role,
                })
                .execute(&mut world.conn)
                .expect("a member");
            ids.push(id);
        }
        for (slug, member) in [("web", ids[1]), ("data", ids[2])] {
            let admin = world.svc.clone();
            let team = world
                .ok(
                    &admin,
                    "POST",
                    "/api/teams",
                    json!({"name": slug, "slug": slug, "code_prefix": slug.to_uppercase()}),
                )
                .await;
            let team = team["id"].as_str().expect("the team");
            world
                .ok(
                    &admin,
                    "POST",
                    &format!("/api/teams/{team}/members"),
                    json!({"user_id": member}),
                )
                .await;
        }
        world
    }

    fn connect(&self) -> PgConnection {
        PgConnection::establish(&self.url).expect("the scratch database")
    }

    async fn send(&self, token: &str, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let method: Method = method.parse().expect("a method");
        let body = (!body.is_null()).then_some(body);
        request(&self.router, method, uri, Some(token), &TENANT, body).await
    }

    async fn ok(&self, token: &str, method: &str, uri: &str, body: Value) -> Value {
        let (status, answer) = self.send(token, method, uri, body).await;
        assert!(status.is_success(), "{method} {uri}: {status} {answer}");
        answer
    }

    /// A refused call: the status and the code are those, and the answer.
    async fn no(
        &self,
        token: &str,
        (method, uri): (&str, &str),
        body: Value,
        (status, code): (u16, &str),
    ) -> Value {
        let (got, answer) = self.send(token, method, uri, body.clone()).await;
        assert_eq!(got.as_u16(), status, "{method} {uri} {body}: {answer}");
        assert_eq!(error_code(&answer), code, "{method} {uri} {body}: {answer}");
        answer
    }

    /// A new ADR of the owner in `body`: its code.
    async fn adr(&self, token: &str, body: Value) -> String {
        let adr = self.ok(token, "POST", "/api/adrs", body).await;
        assert_eq!(adr["state"], "draft", "{adr}");
        adr["short_code"].as_str().expect("a code").to_string()
    }

    async fn read(&self, code: &str) -> Value {
        self.ok(&self.svc, "GET", &format!("/api/adrs/{code}"), Value::Null)
            .await
    }

    async fn state(&self, code: &str) -> String {
        let adr = self.read(code).await;
        adr["state"].as_str().expect("a state").to_string()
    }
}

fn message(answer: &Value) -> &str {
    answer["error"]["message"].as_str().unwrap_or_default()
}

fn decision() -> Value {
    json!({"decision_maker": "Robin", "decision_date": "2026-12-01"})
}

#[tokio::test]
async fn the_owner_gives_the_right_to_make_and_to_edit_an_adr() {
    let w = World::boot("kairos_adr_writes_right_t0894_test").await;
    let code = w
        .adr(&w.alice, json!({"title": "Use rows", "team": "web"}))
        .await;
    assert_eq!(code, "WEB-A-0001", "the prefix of the owner");
    // The edit passes on the team, not on "created it".
    let of_svc = w
        .adr(&w.svc, json!({"title": "Use Rust", "team": "web"}))
        .await;
    let path = format!("/api/adrs/{of_svc}");
    let edit = json!({"content": "Rust.", "version": 1});
    w.ok(&w.alice, "PATCH", &path, edit).await;
    // A person of a different team neither makes nor edits one.
    let refusal = w
        .no(
            &w.bob,
            ("POST", "/api/adrs"),
            json!({"title": "x", "team": "web"}),
            (403, "FORBIDDEN"),
        )
        .await;
    assert_eq!(refusal["error"]["details"]["owner"], "web", "{refusal}");
    let edit = json!({"content": "Not mine.", "version": 2});
    w.no(&w.bob, ("PATCH", &path), edit, (403, "FORBIDDEN"))
        .await;
    // The organization: an admin only.
    let of_the_organization = json!({"title": "One tenant", "organization": true});
    let refusal = w
        .no(
            &w.alice,
            ("POST", "/api/adrs"),
            of_the_organization.clone(),
            (403, "FORBIDDEN"),
        )
        .await;
    assert_eq!(
        refusal["error"]["details"]["owner"], "organization",
        "{refusal}"
    );
    let code = w.adr(&w.svc, of_the_organization).await;
    assert!(w.read(&code).await["team_id"].is_null());

    // MCP: the same owner fields, and the word of the state.
    let session = connect(&w.router, &w.alice).await;
    let (is_error, text) = call(
        &w.router,
        &w.alice,
        session.as_deref(),
        "create_item",
        json!({"item_type": "adr", "title": "Use Tokio", "team": "web"}),
    )
    .await;
    assert!(!is_error && text.contains("WEB-A-"), "{text}");
    let (_, text) = call(
        &w.router,
        &w.alice,
        session.as_deref(),
        "get_item",
        json!({"short_code": "WEB-A-0001"}),
    )
    .await;
    assert!(text.contains("- state: draft"), "{text}");
    assert!(!text.contains("- board:"), "{text}");
}

#[tokio::test]
async fn a_mark_needs_who_and_when_and_is_one_write() {
    let mut w = World::boot("kairos_adr_writes_decide_t0894_test").await;
    let code = w
        .adr(&w.alice, json!({"title": "Use rows", "team": "web"}))
        .await;
    let decide = format!("/api/adrs/{code}/decide");
    let reopen = format!("/api/adrs/{code}/reopen");
    let correct = format!("/api/adrs/{code}/decision");

    // What is missing is named, and nothing is written, the commit neither.
    for (body, missing) in [
        (json!({}), json!(["decision_maker", "decision_date"])),
        (
            json!({"decision_date": "2026-12-01", "accepted_commit": "1a2b3c4"}),
            json!(["decision_maker"]),
        ),
        (json!({"decision_maker": "Robin"}), json!(["decision_date"])),
    ] {
        let refusal = w
            .no(&w.alice, ("POST", &decide), body, (422, "VALIDATION"))
            .await;
        assert_eq!(refusal["error"]["details"]["missing"], missing, "{refusal}");
        assert!(message(&refusal).contains("Send"), "{refusal}");
    }
    let bad = json!({"decision_maker": "Robin", "decision_date": "1 December"});
    w.no(&w.alice, ("POST", &decide), bad, (422, "VALIDATION"))
        .await;
    let adr = w.read(&code).await;
    assert_eq!(adr["state"], "draft");
    assert!(adr["decision_maker"].is_null() && adr["decision_date"].is_null());
    let metadata = format!("/api/adrs/{code}/metadata");
    let commit = |body: Value| {
        body["values"]
            .as_array()
            .expect("the values")
            .iter()
            .find(|value| value["slug"] == "accepted_commit")
            .and_then(|value| value["value"].as_str())
            .map(str::to_string)
    };
    assert_eq!(
        commit(w.ok(&w.svc, "GET", &metadata, Value::Null).await),
        None
    );

    // The mark: the state, the two fields and the commit.
    let mut body = decision();
    body["accepted_commit"] = json!("1a2b3c4");
    let adr = w.ok(&w.alice, "POST", &decide, body).await;
    assert_eq!(
        (&adr["state"], &adr["decision_maker"], &adr["decision_date"]),
        (&json!("decided"), &json!("Robin"), &json!("2026-12-01"))
    );
    assert_eq!(adr["version"], 1, "the state is no version of the text");
    assert_eq!(
        commit(w.ok(&w.svc, "GET", &metadata, Value::Null).await).as_deref(),
        Some("1a2b3c4")
    );

    // A correction keeps the state; a decided ADR keeps the two fields.
    let adr = w
        .ok(
            &w.alice,
            "PATCH",
            &correct,
            json!({"decision_maker": "Sam"}),
        )
        .await;
    assert_eq!(
        (&adr["state"], &adr["decision_maker"], &adr["decision_date"]),
        (&json!("decided"), &json!("Sam"), &json!("2026-12-01"))
    );
    let refusal = w
        .no(
            &w.alice,
            ("PATCH", &correct),
            json!({"decision_date": null}),
            (422, "VALIDATION"),
        )
        .await;
    assert_eq!(
        refusal["error"]["details"]["missing"],
        json!(["decision_date"]),
        "{refusal}"
    );

    // Back to draft keeps who and when, so the next mark needs neither.
    let adr = w.ok(&w.alice, "POST", &reopen, Value::Null).await;
    assert_eq!(
        (&adr["state"], &adr["decision_maker"]),
        (&json!("draft"), &json!("Sam"))
    );
    let adr = w.ok(&w.alice, "POST", &decide, json!({})).await;
    assert_eq!(adr["state"], "decided");

    // The right is that of the owner team: not of a different team, and not
    // of the creator, who edits the text only.
    w.conn
        .batch_execute(&format!(
            "UPDATE org_acme.adrs SET created_by = \
             (SELECT id FROM public.users WHERE email = 'bob@kairos.test') \
             WHERE short_code = '{code}'"
        ))
        .expect("bob as the creator");
    w.ok(
        &w.bob,
        "PATCH",
        &format!("/api/adrs/{code}"),
        json!({"content": "Better words.", "version": 1}),
    )
    .await;
    for (method, path, body) in [
        ("POST", &decide, decision()),
        ("POST", &reopen, Value::Null),
        ("PATCH", &correct, json!({"decision_maker": "Bob"})),
    ] {
        let refusal = w.no(&w.bob, (method, path), body, (403, "FORBIDDEN")).await;
        assert_eq!(refusal["error"]["details"]["owner"], "web", "{refusal}");
    }

    // Nobody sends a state on REST, and there is no transition.
    let refusal = w
        .no(
            &w.alice,
            ("POST", &decide),
            json!({"state": "superseded"}),
            (422, "VALIDATION"),
        )
        .await;
    assert!(message(&refusal).contains("state"), "{refusal}");
    let (status, _) = w
        .send(
            &w.alice,
            "POST",
            &format!("/api/adrs/{code}/transition"),
            json!({"to_column_id": Uuid::nil()}),
        )
        .await;
    assert!(
        matches!(status.as_u16(), 404 | 405),
        "no transition of an ADR: {status}"
    );

    // The history of the ADR names each change.
    let session = connect(&w.router, &w.alice).await;
    let (_, history) = call(
        &w.router,
        &w.alice,
        session.as_deref(),
        "get_history",
        json!({ "short_code": code }),
    )
    .await;
    for change in ["draft -> decided", "decided -> draft", "by Sam"] {
        assert!(history.contains(change), "{change}: {history}");
    }
}

#[tokio::test]
async fn set_adr_state_is_the_same_rules_on_mcp() {
    let w = World::boot("kairos_adr_writes_mcp_t0894_test").await;
    let code = w
        .adr(&w.alice, json!({"title": "Use rows", "team": "web"}))
        .await;
    let alice = connect(&w.router, &w.alice).await;
    let tool = async |arguments: Value| {
        call(
            &w.router,
            &w.alice,
            alice.as_deref(),
            "set_adr_state",
            arguments,
        )
        .await
    };
    for (arguments, says) in [
        (json!({"short_code": code}), "Send `state`"),
        (
            json!({"short_code": code, "state": "superseded"}),
            "supersedes edge",
        ),
        (
            json!({"short_code": code, "state": "decided"}),
            "decision_maker",
        ),
        (
            json!({"short_code": code, "decision_maker": "Robin", "accepted_commit": "1a2b3c4"}),
            "state: decided",
        ),
        (json!({"short_code": code, "state": "done"}), "decided"),
    ] {
        let (is_error, text) = tool(arguments.clone()).await;
        assert!(is_error && text.starts_with("VALIDATION"), "{text}");
        assert!(text.contains(says), "{arguments}: {text}");
    }
    assert_eq!(w.state(&code).await, "draft");
    let (is_error, text) = tool(json!({
        "short_code": code, "state": "decided",
        "decision_maker": "Robin", "decision_date": "2026-12-01", "accepted_commit": "1a2b3c4",
    }))
    .await;
    assert!(!is_error, "{text}");
    let adr = w.read(&code).await;
    assert_eq!(
        (&adr["state"], &adr["decision_maker"]),
        (&json!("decided"), &json!("Robin"))
    );
    let (is_error, text) = tool(json!({"short_code": code, "decision_maker": "Sam"})).await;
    assert!(!is_error, "{text}");
    assert_eq!(w.read(&code).await["decision_maker"], "Sam");
    let (is_error, text) = tool(json!({"short_code": code, "state": "draft"})).await;
    assert!(!is_error, "{text}");
    assert_eq!(w.state(&code).await, "draft");

    // A person of a different team, and a task.
    let bob = connect(&w.router, &w.bob).await;
    let mut arguments = decision();
    arguments["short_code"] = json!(code);
    arguments["state"] = json!("decided");
    let (is_error, text) = call(
        &w.router,
        &w.bob,
        bob.as_deref(),
        "set_adr_state",
        arguments,
    )
    .await;
    assert!(is_error && text.starts_with("FORBIDDEN"), "{text}");
    let task = w
        .ok(
            &w.alice,
            "POST",
            "/api/tasks",
            json!({"title": "The work", "board_id": "web-delivery"}),
        )
        .await;
    let (is_error, text) =
        tool(json!({"short_code": task["short_code"], "state": "decided"})).await;
    assert!(is_error && text.contains("is not an ADR"), "{text}");
}

#[tokio::test]
async fn a_supersedes_edge_gives_and_takes_the_state() {
    let w = World::boot("kairos_adr_writes_supersede_t0894_test").await;
    let old = w
        .adr(&w.alice, json!({"title": "Use rows", "team": "web"}))
        .await;
    let new = w
        .adr(&w.alice, json!({"title": "Use columns", "team": "web"}))
        .await;
    let path = |code: &str, end: &str| format!("/api/adrs/{code}/{end}");
    w.ok(&w.alice, "POST", &path(&old, "decide"), decision())
        .await;
    let edge = w
        .ok(
            &w.alice,
            "POST",
            "/api/relationships",
            json!({"source_short_code": new, "target_short_code": old,
                   "relationship": "supersedes"}),
        )
        .await;
    assert_eq!(w.state(&old).await, "decided", "the source is a draft");
    w.ok(&w.alice, "POST", &path(&new, "decide"), decision())
        .await;
    assert_eq!(w.state(&old).await, "superseded");

    // The state follows the edge only; the two fields can still be corrected.
    for end in ["decide", "reopen"] {
        let body = if end == "decide" {
            decision()
        } else {
            Value::Null
        };
        let refusal = w
            .no(
                &w.alice,
                ("POST", &path(&old, end)),
                body,
                (422, "ADR_SUPERSEDED"),
            )
            .await;
        assert_eq!(
            refusal["error"]["details"]["superseded_by"], new,
            "{refusal}"
        );
    }
    let adr = w
        .ok(
            &w.alice,
            "PATCH",
            &path(&old, "decision"),
            json!({"decision_maker": "Sam"}),
        )
        .await;
    assert_eq!(
        (&adr["state"], &adr["decision_maker"]),
        (&json!("superseded"), &json!("Sam"))
    );

    // The source goes to a draft and back, to the archive and back, and the
    // edge goes: the target follows each time.
    w.ok(&w.alice, "POST", &path(&new, "reopen"), Value::Null)
        .await;
    assert_eq!(w.state(&old).await, "decided");
    w.ok(&w.alice, "POST", &path(&new, "decide"), json!({}))
        .await;
    assert_eq!(w.state(&old).await, "superseded");
    w.ok(&w.alice, "DELETE", &format!("/api/adrs/{new}"), Value::Null)
        .await;
    assert_eq!(w.state(&old).await, "decided");
    w.ok(&w.alice, "POST", &path(&new, "restore"), Value::Null)
        .await;
    assert_eq!(w.state(&old).await, "superseded");

    // The search finds each state, and a filter of tasks excludes them.
    let found = async |filter: Value| -> Vec<String> {
        let body = w
            .ok(&w.bob, "POST", "/api/search", json!({ "filter": filter }))
            .await;
        body["results"]["adrs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|adr| adr["short_code"].as_str().expect("a code").to_string())
            .collect()
    };
    assert_eq!(
        found(json!({"state": ["superseded"]})).await,
        std::slice::from_ref(&old)
    );
    assert_eq!(
        found(json!({"state": ["decided"]})).await,
        std::slice::from_ref(&new)
    );
    assert!(found(json!({"state": ["draft"]})).await.is_empty());
    w.no(
        &w.bob,
        ("POST", "/api/search"),
        json!({"filter": {"state": ["done"]}}),
        (400, "VALIDATION"),
    )
    .await;

    let edge = edge["id"].as_str().expect("the edge");
    w.ok(
        &w.alice,
        "DELETE",
        &format!("/api/relationships/{edge}"),
        Value::Null,
    )
    .await;
    assert_eq!(w.state(&old).await, "decided");
}

/// A `supersedes` edge changes the state of its target, so the right is that of
/// the owner of the target: for the create and for the remove, with a source
/// that is a draft too, and not for the creator of the target.
#[tokio::test]
async fn only_the_owner_of_the_target_lets_an_adr_supersede_it() {
    let w = World::boot("kairos_adr_writes_cross_team_t0894_test").await;
    let path = |code: &str, end: &str| format!("/api/adrs/{code}/{end}");
    let of_web = w
        .adr(&w.alice, json!({"title": "Use rows", "team": "web"}))
        .await;
    let of_data = w
        .adr(&w.bob, json!({"title": "Use columns", "team": "data"}))
        .await;
    w.ok(&w.alice, "POST", &path(&of_web, "decide"), decision())
        .await;
    let edge = json!({"source_short_code": of_data, "target_short_code": of_web,
                      "relationship": "supersedes"});
    // Bob owns the source only, first as a draft and then decided.
    w.no(
        &w.bob,
        ("POST", "/api/relationships"),
        edge.clone(),
        (403, "FORBIDDEN"),
    )
    .await;
    w.ok(&w.bob, "POST", &path(&of_data, "decide"), decision())
        .await;
    w.no(
        &w.bob,
        ("POST", "/api/relationships"),
        edge.clone(),
        (403, "FORBIDDEN"),
    )
    .await;
    let session = connect(&w.router, &w.bob).await;
    let (is_error, text) = call(
        &w.router,
        &w.bob,
        session.as_deref(),
        "link_items",
        json!({"source": of_data, "target": of_web, "relationship": "supersedes"}),
    )
    .await;
    assert!(is_error && text.contains("web"), "{text}");
    assert_eq!(w.state(&of_web).await, "decided");

    // The creator of the target is not its owner after a change of owner.
    let moved = w
        .adr(&w.alice, json!({"title": "Use pages", "team": "web"}))
        .await;
    w.ok(
        &w.svc,
        "PATCH",
        &path(&moved, "owner"),
        json!({"team": "data"}),
    )
    .await;
    w.no(
        &w.alice,
        ("POST", "/api/relationships"),
        json!({"source_short_code": of_web, "target_short_code": moved,
               "relationship": "supersedes"}),
        (403, "FORBIDDEN"),
    )
    .await;

    // Alice owns the target: she links, and Bob cannot take the edge away.
    w.ok(
        &w.bob,
        "PUT",
        &format!("/api/items/{of_web}/watch"),
        json!({}),
    )
    .await;
    let made = w.ok(&w.alice, "POST", "/api/relationships", edge).await;
    assert_eq!(w.state(&of_web).await, "superseded");
    let edge = format!(
        "/api/relationships/{}",
        made["id"].as_str().expect("the edge")
    );
    w.no(&w.bob, ("DELETE", &edge), Value::Null, (403, "FORBIDDEN"))
        .await;

    // The watcher of the target is told of the new state.
    #[derive(diesel::QueryableByName)]
    struct Text {
        #[diesel(sql_type = diesel::sql_types::Text)]
        body: String,
    }
    let mut conn = w.connect();
    let told: Vec<Text> = diesel::sql_query(
        "SELECT to_jsonb(n)::text AS body FROM org_acme.notifications n WHERE n.kind = 'watch'",
    )
    .load(&mut conn)
    .expect("the notifications");
    assert_eq!(told.len(), 1, "one change of state");
    assert!(
        told[0].body.contains(&of_web) && told[0].body.contains("superseded"),
        "{}",
        told[0].body
    );
    w.ok(&w.alice, "DELETE", &edge, Value::Null).await;
    assert_eq!(w.state(&of_web).await, "decided");
}

#[tokio::test]
async fn an_adr_changes_its_owner_as_a_document_does() {
    let w = World::boot("kairos_adr_writes_owner_t0894_test").await;
    let code = w
        .adr(&w.alice, json!({"title": "Use rows", "team": "web"}))
        .await;
    let owner = format!("/api/adrs/{code}/owner");
    // Alice is in web and not in data: the new owner refuses her. Bob is not
    // in web: the owner of now refuses him.
    for token in [&w.alice, &w.bob] {
        w.no(
            token,
            ("PATCH", &owner),
            json!({"team": "data"}),
            (403, "FORBIDDEN"),
        )
        .await;
    }
    for body in [json!({}), json!({"team": "data", "organization": true})] {
        w.no(&w.svc, ("PATCH", &owner), body, (422, "VALIDATION"))
            .await;
    }
    let moved = w
        .ok(
            &w.svc,
            "PATCH",
            &owner,
            json!({"team": "data", "rename": true}),
        )
        .await;
    assert_eq!(moved["short_code"], "DATA-A-0001", "{moved}");
    let by_old = w.read(&code).await;
    assert_eq!(by_old["short_code"], "DATA-A-0001", "the old code finds it");
    // MCP: move_item, back to web with the same words.
    let session = connect(&w.router, &w.svc).await;
    let (is_error, text) = call(
        &w.router,
        &w.svc,
        session.as_deref(),
        "move_item",
        json!({"short_code": "DATA-A-0001", "to_team": "web"}),
    )
    .await;
    assert!(!is_error, "{text}");
    w.ok(&w.alice, "POST", "/api/adrs/DATA-A-0001/decide", decision())
        .await;
}

/// A link from before the migration: the 404 says whose ADRs the board held.
#[tokio::test]
async fn an_old_adr_board_says_where_its_adrs_are() {
    let mut w = World::boot("kairos_adr_writes_old_board_t0894_test").await;
    w.conn
        .batch_execute(
            "INSERT INTO org_acme.boards (name, slug, board_level, team_id, code_prefix, deleted_at) \
             SELECT 'Web ADRs', 'web-adrs', 'adr', id, 'WEB', now() \
               FROM org_acme.teams WHERE slug = 'web'; \
             INSERT INTO org_acme.boards (name, slug, board_level, team_id, code_prefix, deleted_at) \
             VALUES ('Decisions', 'adrs', 'adr', NULL, 'ACME', now());",
        )
        .expect("two boards of the time before");
    for (board, owner) in [("web-adrs", json!("web")), ("adrs", Value::Null)] {
        for path in [
            format!("/api/boards/{board}"),
            format!("/api/boards/{board}/items"),
        ] {
            let refusal = w
                .no(&w.alice, ("GET", &path), Value::Null, (404, "NOT_FOUND"))
                .await;
            let details = &refusal["error"]["details"];
            assert_eq!(details["adr_board"], board, "{path}: {refusal}");
            assert_eq!(details["decisions_of"], owner, "{path}: {refusal}");
        }
    }
    let refusal = w
        .no(
            &w.alice,
            ("GET", "/api/boards/no-such-board"),
            Value::Null,
            (404, "NOT_FOUND"),
        )
        .await;
    assert!(
        refusal["error"]["details"].get("adr_board").is_none(),
        "{refusal}"
    );
}
