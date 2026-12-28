//! KAIROS-T-0823 (COLLIERY-I-0730, KAIROS-A-0091 rules 7 and 8) — which
//! images are in use, against a booted server:
//!
//! - a write of the main content of a task, a document and an ADR that names
//!   `/images/<id>` puts the image in use, through the REST API and through
//!   the MCP tools `update_item` and `edit_item`;
//! - a write that removes the image sets its time of last use; an image
//!   that two items name stays in use until both drop it;
//! - a note that names an image does not put it in use, and an old version
//!   does not keep it in use;
//! - an archived item keeps its images in use;
//! - an `<img>` that asks for an image that is gone gets 404 with the
//!   picture "image removed"; another client gets the error envelope.
//!
//! Runs against the LIVE compose stack (`angreal services up`): Postgres and
//! Dex. Owns the scratch database `kairos_image_uses_t0823_test`.

mod common;

use std::sync::Arc;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{Bool, Nullable, Timestamptz, Uuid as SqlUuid};
use reqwest::{Method, StatusCode};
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

const SCRATCH_DB: &str = "kairos_image_uses_t0823_test";

/// The start of a png file. Kairos reads the first bytes only.
const PNG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

/// A client of the test server, as the admin of acme.
struct Api {
    http: reqwest::Client,
    base_url: String,
    token: String,
}

impl Api {
    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(&self.token)
            .header("x-tenant", "acme")
    }

    /// A JSON call. Panics when the status is not `expect`.
    async fn json(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        expect: StatusCode,
    ) -> Value {
        let mut request = self.request(method.clone(), path);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.expect("request");
        let status = response.status();
        let text = response.text().await.expect("body");
        assert_eq!(status, expect, "{method} {path}: {text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// Upload one image, and give its id.
    async fn upload(&self, name: &str) -> Uuid {
        let response = self
            .request(Method::POST, &format!("/api/images?name={name}"))
            .body(PNG.to_vec())
            .send()
            .await
            .expect("upload");
        assert_eq!(response.status(), StatusCode::CREATED);
        let body: Value = response.json().await.expect("json");
        Uuid::parse_str(body["id"].as_str().expect("id")).expect("uuid")
    }

    /// Write `content` as the main content of the item, and give the new
    /// version.
    async fn write(&self, family: &str, code: &str, version: i64, content: &str) -> i64 {
        let item = self
            .json(
                Method::PATCH,
                &format!("/api/{family}/{code}"),
                Some(json!({ "content": content, "version": version })),
                StatusCode::OK,
            )
            .await;
        item["version"].as_i64().expect("version")
    }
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

/// One call of an MCP tool (the endpoint is stateless). Gives the text, and
/// panics on a tool error.
async fn mcp_call(api: &Api, id: i64, tool: &str, arguments: Value) -> String {
    let response = api
        .request(Method::POST, "/mcp")
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        }))
        .send()
        .await
        .expect("MCP request");
    let status = response.status();
    let body = response.text().await.expect("MCP body");
    assert!(status.is_success(), "{tool}: {status} {body}");
    let result = rpc_message(&body)["result"].clone();
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool} gave no text: {result}"))
        .to_string();
    assert!(
        !result["isError"].as_bool().unwrap_or(false),
        "{tool}: {text}"
    );
    text
}

#[derive(QueryableByName)]
struct Use {
    #[diesel(sql_type = Bool)]
    used: bool,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    last_used_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Whether the image is in use, and its time of last use.
fn state(conn: &mut PgConnection, image: Uuid) -> (bool, bool) {
    let row: Use = sql_query(
        "SELECT EXISTS (SELECT 1 FROM org_acme.image_uses u WHERE u.image_id = i.id) AS used, \
                i.last_used_at \
           FROM org_acme.images i WHERE i.id = $1",
    )
    .bind::<SqlUuid, _>(image)
    .get_result(conn)
    .expect("the image");
    (row.used, row.last_used_at.is_some())
}

#[derive(QueryableByName)]
struct Rows {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    n: i64,
}

const IN_USE: (bool, bool) = (true, false);
const NEVER_USED: (bool, bool) = (false, false);
const LEFT: (bool, bool) = (false, true);

fn md(image: Uuid) -> String {
    format!("![shot](/images/{image})")
}

#[tokio::test]
async fn the_current_content_of_an_item_puts_an_image_in_use_against_live_stack() {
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
    let token = user_token(&http, "svc").await;
    let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
    let auth = Arc::new(
        Authenticator::discover(ISSUER, AUDIENCE)
            .await
            .expect("OIDC discovery against live Dex"),
    );
    let server = spawn_server(app::router(app::state_with(
        base_config(&scratch_url),
        pool,
        auth,
    )))
    .await;
    let api = Api {
        http,
        base_url: server.base_url.clone(),
        token,
    };
    // The first request provisions the user; then the user is the admin.
    let _ = api.request(Method::GET, "/api/whoami").send().await;
    let user: Uuid = users::table
        .filter(users::email.eq("svc@kairos.test"))
        .select(users::id)
        .first(&mut conn)
        .expect("user row");
    diesel::insert_into(organization_members::table)
        .values(NewOrganizationMember {
            organization_id: org_id,
            user_id: user,
            role: OrgRole::Admin,
        })
        .execute(&mut conn)
        .expect("membership");

    // A team with its delivery board; a task, a document and an ADR.
    let team = api
        .json(
            Method::POST,
            "/api/teams",
            Some(json!({ "name": "Web", "slug": "web", "code_prefix": "WEB" })),
            StatusCode::CREATED,
        )
        .await;
    let board = team["delivery_board_id"]
        .as_str()
        .expect("board")
        .to_string();
    let task = api
        .json(
            Method::POST,
            "/api/tasks",
            Some(json!({ "board_id": board, "title": "A task with a screenshot" })),
            StatusCode::CREATED,
        )
        .await;
    let task_code = task["short_code"].as_str().expect("code").to_string();
    let document = api
        .json(
            Method::POST,
            "/api/documents",
            Some(json!({ "team": "web", "title": "A document with a diagram" })),
            StatusCode::CREATED,
        )
        .await;
    let document_code = document["short_code"].as_str().expect("code").to_string();
    let adr = api
        .json(
            Method::POST,
            "/api/adrs",
            Some(json!({ "organization": true, "title": "An ADR with a chart" })),
            StatusCode::CREATED,
        )
        .await;
    let adr_code = adr["short_code"].as_str().expect("code").to_string();
    let mut task_version = task["version"].as_i64().expect("version");
    let mut document_version = document["version"].as_i64().expect("version");
    let adr_version = adr["version"].as_i64().expect("version");

    let shared = api.upload("shared.png").await;
    let in_document = api.upload("document.png").await;
    let in_adr = api.upload("adr.png").await;
    let in_note = api.upload("note.png").await;
    let by_mcp = api.upload("mcp.png").await;
    for image in [shared, in_document, in_adr, in_note, by_mcp] {
        assert_eq!(state(&mut conn, image), NEVER_USED);
    }

    // --- a write of main content puts the image in use: each type --------
    task_version = api
        .write(
            "tasks",
            &task_code,
            task_version,
            &format!("## Objective\n\nSee {}.\n", md(shared)),
        )
        .await;
    assert_eq!(state(&mut conn, shared), IN_USE, "a task");
    document_version = api
        .write(
            "documents",
            &document_code,
            document_version,
            &format!("{}\n\n{}\n", md(shared), md(in_document)),
        )
        .await;
    assert_eq!(state(&mut conn, in_document), IN_USE, "a document");
    api.write("adrs", &adr_code, adr_version, &format!("{}\n", md(in_adr)))
        .await;
    assert_eq!(state(&mut conn, in_adr), IN_USE, "an ADR");

    // An id that no image has makes no row, and the write passes.
    let stranger = Uuid::new_v4();
    task_version = api
        .write(
            "tasks",
            &task_code,
            task_version,
            &format!("{}\n\n{}\n", md(shared), md(stranger)),
        )
        .await;
    assert_eq!(state(&mut conn, shared), IN_USE);

    // --- a note does not count -------------------------------------------
    api.json(
        Method::POST,
        &format!("/api/tasks/{task_code}/notes"),
        Some(json!({ "text": format!("A note with {}", md(in_note)) })),
        StatusCode::OK,
    )
    .await;
    assert_eq!(state(&mut conn, in_note), NEVER_USED, "a note");

    // --- two items name one image: in use until both drop it -------------
    task_version = api
        .write(
            "tasks",
            &task_code,
            task_version,
            "## Objective\n\nNo image.\n",
        )
        .await;
    let (used, left) = state(&mut conn, shared);
    assert!(used, "the document still names the image");
    assert!(left, "the image left the task: the time of last use is set");
    document_version = api
        .write(
            "documents",
            &document_code,
            document_version,
            &format!("{}\n", md(in_document)),
        )
        .await;
    assert_eq!(state(&mut conn, shared), LEFT, "both items dropped it");

    // --- an old version does not count -----------------------------------
    // Version 2 of the task names the image; the current content does not.
    let old = api
        .json(
            Method::GET,
            &format!("/api/tasks/{task_code}/history?version=2"),
            None,
            StatusCode::OK,
        )
        .await;
    assert!(
        old.to_string().contains(&format!("/images/{shared}")),
        "version 2 names the image: {old}"
    );
    assert_eq!(state(&mut conn, shared), LEFT);

    // --- the MCP tools ---------------------------------------------------
    for message in [
        json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "kairos-t0823-image-uses", "version": "0.0.0" },
            },
        }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    ] {
        let response = api
            .request(Method::POST, "/mcp")
            .header("accept", "application/json, text/event-stream")
            .json(&message)
            .send()
            .await
            .expect("MCP request");
        assert!(response.status().is_success(), "MCP initialize");
    }
    let text = mcp_call(
        &api,
        1,
        "update_item",
        json!({
            "short_code": task_code,
            "content": format!("## Objective\n\nBy MCP: {}\n", md(by_mcp)),
            "version": task_version,
        }),
    )
    .await;
    assert!(text.contains(&task_code), "{text}");
    assert_eq!(state(&mut conn, by_mcp), IN_USE, "update_item");
    mcp_call(
        &api,
        2,
        "edit_item",
        json!({
            "short_code": task_code,
            "search": md(by_mcp),
            "replace": "no image",
        }),
    )
    .await;
    assert_eq!(state(&mut conn, by_mcp), LEFT, "edit_item removed it");
    mcp_call(
        &api,
        3,
        "edit_item",
        json!({
            "short_code": task_code,
            "search": "no image",
            "replace": md(by_mcp),
        }),
    )
    .await;
    // In use again. The time of last use stays, and does not count.
    assert!(state(&mut conn, by_mcp).0, "edit_item put it back");

    // The MCP write of a document and of an ADR.
    let doc_by_mcp = api.upload("doc-mcp.png").await;
    mcp_call(
        &api,
        4,
        "update_item",
        json!({
            "short_code": document_code,
            "content": format!("{}\n\n{}\n", md(in_document), md(doc_by_mcp)),
            "version": document_version,
        }),
    )
    .await;
    assert_eq!(
        state(&mut conn, doc_by_mcp),
        IN_USE,
        "update_item, a document"
    );
    let adr_by_mcp = api.upload("adr-mcp.png").await;
    mcp_call(
        &api,
        5,
        "edit_item",
        json!({
            "short_code": adr_code,
            "search": md(in_adr),
            "replace": format!("{} {}", md(in_adr), md(adr_by_mcp)),
        }),
    )
    .await;
    assert_eq!(state(&mut conn, adr_by_mcp), IN_USE, "edit_item, an ADR");

    // An id with no hyphens is not an image for the read route, so the
    // text that makes no use shows no image.
    let compact = in_document.simple().to_string();
    let body = api
        .json(
            Method::GET,
            &format!("/images/{compact}"),
            None,
            StatusCode::NOT_FOUND,
        )
        .await;
    assert_eq!(body["error"]["code"], "NOT_FOUND");

    // --- an archived item keeps its images in use ------------------------
    for (family, code, image) in [
        ("tasks", &task_code, by_mcp),
        ("documents", &document_code, in_document),
    ] {
        api.json(
            Method::DELETE,
            &format!("/api/{family}/{code}"),
            None,
            StatusCode::OK,
        )
        .await;
        assert!(state(&mut conn, image).0, "an archived item: {family}");
    }
    api.json(
        Method::DELETE,
        &format!("/api/adrs/{adr_code}"),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(state(&mut conn, in_adr), IN_USE, "an archived ADR");

    // --- the database refuses the delete of an image that is in use ------
    let refused = sql_query("DELETE FROM org_acme.images WHERE id = $1")
        .bind::<SqlUuid, _>(in_adr)
        .execute(&mut conn);
    assert!(refused.is_err(), "an image in use cannot be deleted");

    // --- a purge of the item removes its uses ----------------------------
    // The task is archived: the purge deletes its row. Only the task named
    // the image, so the image goes too (KAIROS-T-0824).
    api.json(
        Method::POST,
        &format!("/api/tasks/{task_code}/purge"),
        None,
        StatusCode::OK,
    )
    .await;
    let left: i64 = sql_query(
        "SELECT (SELECT count(*) FROM org_acme.image_uses WHERE image_id = $1) \
              + (SELECT count(*) FROM org_acme.images WHERE id = $1) AS n",
    )
    .bind::<SqlUuid, _>(by_mcp)
    .get_result::<Rows>(&mut conn)
    .expect("count")
    .n;
    assert_eq!(left, 0, "the task is purged: no use and no image");

    // --- an image that is gone: the picture "image removed" --------------
    // Delete the image that only version 2 of the task names, as the sweep
    // does. An <img> of the old version then asks for it.
    sql_query("DELETE FROM org_acme.images WHERE id = $1")
        .bind::<SqlUuid, _>(shared)
        .execute(&mut conn)
        .expect("delete");
    let response = api
        .request(Method::GET, &format!("/images/{shared}"))
        .header("sec-fetch-dest", "image")
        .header(
            "accept",
            "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
        )
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()["content-type"], "image/svg+xml");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["cache-control"], "no-store");
    let picture = response.text().await.expect("body");
    assert!(picture.starts_with("<svg "), "{picture}");
    assert!(picture.contains(">image removed</text>"), "{picture}");
    assert!(!picture.contains("<script"), "{picture}");
    // An id with a wrong form never was an image: the error envelope.
    let response = api
        .request(Method::GET, "/images/not-an-id")
        .header("sec-fetch-dest", "image")
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()["content-type"], "application/json");
    // The Accept of an <img> alone is enough.
    let response = api
        .request(Method::GET, &format!("/images/{}", Uuid::new_v4()))
        .header("accept", "image/webp,*/*")
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers()["content-type"], "image/svg+xml");
    // Another client gets the error envelope.
    let body = api
        .json(
            Method::GET,
            &format!("/images/{shared}"),
            None,
            StatusCode::NOT_FOUND,
        )
        .await;
    assert_eq!(body["error"]["code"], "NOT_FOUND");
    // An image that is there is not changed by the headers of an <img>.
    let response = api
        .request(Method::GET, &format!("/images/{in_document}"))
        .header("sec-fetch-dest", "image")
        .send()
        .await
        .expect("request");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
}
