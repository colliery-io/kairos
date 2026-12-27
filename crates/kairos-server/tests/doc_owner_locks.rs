//! KAIROS-T-0893 (KAIROS-A-0094): the owner that a write is checked on is
//! the owner that the document or the ADR has when the write happens.
//!
//! - a change of owner, and each edit of a document and of an ADR, on REST
//!   and on MCP, while an admin gives the item to a different team: the
//!   write waits, reads the new owner, and is refused,
//! - an ADR goes on an ADR board only: REST, MCP `create_item` and the
//!   promote of a note.
//!
//! Runs against the LIVE compose stack (`angreal services up`). Each test
//! owns a scratch database.

mod common;

use std::sync::Arc;
use std::time::Duration;

use diesel::connection::SimpleConnection;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Integer, Nullable, Text};
use serde_json::{Value, json};
use uuid::Uuid;

use common::{
    AUDIENCE, ISSUER, ScratchConn, TestServer, base_config, recreate_scratch_db, spawn_server,
    user_token, with_database,
};
use kairos_db::models::{NewOrganizationMember, OrgRole};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::middleware::auth::Authenticator;

/// A person of the test, on the two surfaces.
#[derive(Clone)]
struct Caller {
    http: reqwest::Client,
    base: String,
    token: String,
    session: Option<String>,
}

/// One write: on REST, or a tool of MCP. `{code}` is the code of the item.
#[derive(Clone)]
enum Write {
    Rest(&'static str, &'static str, Value),
    Mcp(&'static str, Value),
}

impl Caller {
    async fn connect(server: &TestServer, token: &str) -> Caller {
        let mut caller = Caller {
            http: reqwest::Client::new(),
            base: server.base_url.clone(),
            token: token.to_string(),
            session: None,
        };
        // The first request makes the user row; the session comes later.
        caller.rest("GET", "/api/whoami", Value::Null).await;
        caller.session = None;
        caller
    }

    async fn rest(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let mut request = self
            .http
            .request(
                method.parse().expect("a method"),
                format!("{}{path}", self.base),
            )
            .bearer_auth(&self.token)
            .header("x-tenant", "acme");
        if !body.is_null() {
            request = request.json(&body);
        }
        let response = request.send().await.expect("a response");
        let status = response.status().as_u16();
        let text = response.text().await.expect("a body");
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.rest(method, path, body).await;
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {answer}"
        );
        answer
    }

    async fn rpc(&self, body: Value) -> (Option<String>, Value) {
        let mut request = self
            .http
            .post(format!("{}/mcp", self.base))
            .bearer_auth(&self.token)
            .header("x-tenant", "acme")
            .header("accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        let response = request.send().await.expect("an MCP response");
        let session = response
            .headers()
            .get("mcp-session-id")
            .map(|value| value.to_str().expect("a session id").to_string());
        let text = response.text().await.expect("an MCP body");
        let message = std::iter::once(text.as_str())
            .chain(text.lines().filter_map(|line| line.strip_prefix("data:")))
            .find_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
            .unwrap_or(Value::Null);
        (session, message)
    }

    /// Open the MCP session.
    async fn open(&mut self) {
        let (session, _) = self
            .rpc(json!({
                "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "kairos-t0893-locks", "version": "0.0.0"},
                },
            }))
            .await;
        self.session = session;
        self.rpc(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
    }

    /// The text of a tool, and whether it is a refusal.
    async fn tool(&self, tool: &str, arguments: Value) -> (bool, String) {
        let (_, message) = self
            .rpc(json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": arguments},
            }))
            .await;
        let result = &message["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool} gave no text: {message}"));
        (
            result["isError"].as_bool().unwrap_or(false),
            text.to_string(),
        )
    }

    /// Do the write on the item `code`. The answer: the code of the refusal,
    /// or `None` when the server did it; and the answer as text.
    async fn write(&self, write: &Write, code: &str) -> (Option<String>, String) {
        let fill = |value: &Value| -> Value {
            serde_json::from_str(&value.to_string().replace("{code}", code)).expect("JSON")
        };
        match write {
            Write::Rest(method, path, body) => {
                let (status, answer) = self
                    .rest(method, &path.replace("{code}", code), fill(body))
                    .await;
                let refusal = (status >= 400).then(|| {
                    answer["error"]["code"]
                        .as_str()
                        .unwrap_or("NO CODE")
                        .to_string()
                });
                (refusal, answer.to_string())
            }
            Write::Mcp(tool, arguments) => {
                let (is_error, text) = self.tool(tool, fill(arguments)).await;
                let refusal =
                    is_error.then(|| text.split(':').next().unwrap_or_default().to_string());
                (refusal, text)
            }
        }
    }
}

struct Fixture {
    conn: PgConnection,
    scratch_url: String,
    /// An organization admin.
    admin: Caller,
    /// Robin: a member of the teams `alpha` and `gamma`, not of `beta`.
    robin: Caller,
    beta: Uuid,
    _server: TestServer,
    _scratch: ScratchConn,
}

/// The teams alpha, beta and gamma. `alpha` has the ADR board `alpha-adrs`.
async fn fixture(scratch_db: &str) -> Fixture {
    let scratch = recreate_scratch_db(scratch_db);
    let scratch_url = with_database(&common::admin_database_url(), scratch_db);
    let mut conn = PgConnection::establish(&scratch_url).expect("the scratch database");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    let http = reqwest::Client::new();
    let pool = TenantPool::new(&scratch_url, 6).await.expect("pool");
    let auth = Arc::new(
        Authenticator::discover(ISSUER, AUDIENCE)
            .await
            .expect("Dex"),
    );
    let server = spawn_server(app::router(app::state_with(
        base_config(&scratch_url),
        pool,
        auth,
    )))
    .await;
    let mut admin = Caller::connect(&server, &user_token(&http, "svc").await).await;
    let mut robin = Caller::connect(&server, &user_token(&http, "alice").await).await;
    let org: Uuid = organizations::table
        .filter(organizations::slug.eq("acme"))
        .select(organizations::id)
        .first(&mut conn)
        .expect("the organization");
    let mut robin_id = String::new();
    for (email, role) in [
        ("svc@kairos.test", OrgRole::Admin),
        ("alice@kairos.test", OrgRole::Member),
    ] {
        let user: Uuid = users::table
            .filter(users::email.eq(email))
            .select(users::id)
            .first(&mut conn)
            .expect("the user");
        diesel::insert_into(organization_members::table)
            .values(NewOrganizationMember {
                organization_id: org,
                user_id: user,
                role,
            })
            .execute(&mut conn)
            .expect("a member");
        robin_id = user.to_string();
    }
    let mut beta = Uuid::nil();
    for slug in ["alpha", "beta", "gamma"] {
        let team = admin
            .ok(
                "POST",
                "/api/teams",
                json!({"name": slug, "slug": slug, "code_prefix": slug.to_uppercase()}),
            )
            .await;
        let id = team["id"].as_str().expect("the id of the team");
        if slug == "beta" {
            beta = id.parse().expect("a UUID");
        } else {
            admin
                .ok(
                    "POST",
                    &format!("/api/teams/{id}/members"),
                    json!({"user_id": robin_id}),
                )
                .await;
        }
        if slug == "alpha" {
            admin
                .ok(
                    "POST",
                    "/api/boards",
                    json!({"name": "Alpha ADRs", "slug": "alpha-adrs", "board_level": "adr",
                           "team_id": id, "code_prefix": "ALPHA"}),
                )
                .await;
        }
    }
    conn.batch_execute("SET search_path TO org_acme, public")
        .expect("the tenant");
    admin.open().await;
    robin.open().await;
    Fixture {
        conn,
        scratch_url,
        admin,
        robin,
        beta,
        _server: server,
        _scratch: scratch,
    }
}

/// What a write of this test could change.
#[derive(QueryableByName, Debug, PartialEq, Eq)]
struct Row {
    #[diesel(sql_type = Nullable<Text>)]
    team: Option<String>,
    #[diesel(sql_type = Text)]
    content: String,
    #[diesel(sql_type = Integer)]
    version: i32,
    #[diesel(sql_type = Text)]
    lifecycle: String,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    archived: bool,
    #[diesel(sql_type = BigInt)]
    notes: i64,
    #[diesel(sql_type = BigInt)]
    metadata: i64,
    #[diesel(sql_type = BigInt)]
    external: i64,
    #[diesel(sql_type = BigInt)]
    impacts: i64,
}

impl Fixture {
    fn row(&mut self, family: &str, code: &str) -> Row {
        let lifecycle = if family == "documents" {
            "i.lifecycle::text"
        } else {
            "''"
        };
        diesel::sql_query(format!(
            "SELECT (SELECT slug FROM teams WHERE id = i.team_id) AS team, i.content, i.version, \
                    {lifecycle} AS lifecycle, i.deleted_at IS NOT NULL AS archived, \
                    (SELECT count(*) FROM item_notes n WHERE n.item_id = i.id) AS notes, \
                    (SELECT count(*) FROM item_metadata m WHERE m.item_id = i.id) AS metadata, \
                    (SELECT count(*) FROM item_external_refs e WHERE e.item_id = i.id) AS external, \
                    (SELECT count(*) FROM item_impacts p WHERE p.item_id = i.id) AS impacts \
               FROM {family} i WHERE i.short_code = $1"
        ))
        .bind::<Text, _>(code)
        .get_result(&mut self.conn)
        .expect("the row of the item")
    }

    /// An item of the team alpha that the admin made, so that Robin has the
    /// right through the team only.
    async fn item(&self, family: &str, archived: bool) -> String {
        let body = if family == "documents" {
            json!({"title": "The plan", "team": "alpha"})
        } else {
            json!({"title": "The decision", "board_id": "alpha-adrs"})
        };
        let made = self.admin.ok("POST", &format!("/api/{family}"), body).await;
        let code = made["short_code"].as_str().expect("a code").to_string();
        self.admin
            .ok(
                "PATCH",
                &format!("/api/{family}/{code}"),
                json!({"content": "One text.", "version": 1}),
            )
            .await;
        if archived {
            self.admin
                .ok("DELETE", &format!("/api/{family}/{code}"), Value::Null)
                .await;
        }
        code
    }

    /// Robin does `write` while an admin gives the item to `beta`: the row
    /// is written and not committed when the write starts. The write is
    /// refused, and the item is as the admin left it.
    async fn race(&mut self, family: &str, archived: bool, write: Write, what: &str) {
        let code = self.item(family, archived).await;
        let mut holder = PgConnection::establish(&self.scratch_url).expect("a second connection");
        holder
            .batch_execute(&format!(
                "SET search_path TO org_acme, public; BEGIN; \
                 UPDATE {family} SET team_id = '{}' WHERE short_code = '{code}'",
                self.beta
            ))
            .expect("the change of the admin");
        let (robin, target) = (self.robin.clone(), code.clone());
        let task = tokio::spawn(async move { robin.write(&write, &target).await });
        // The write must reach the lock of the row before the commit.
        let mut waits = 0i64;
        for _ in 0..400 {
            waits = diesel::sql_query(
                "SELECT count(*) AS n FROM pg_stat_activity \
                  WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .get_result::<Count>(&mut self.conn)
            .expect("the waits")
            .n;
            if waits > 0 || task.is_finished() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(waits > 0, "{what}: the write did not wait for the row");
        holder.batch_execute("COMMIT").expect("the commit");
        let expected = self.row(family, &code);
        let (refusal, answer) = task.await.expect("the write");
        assert_eq!(refusal.as_deref(), Some("FORBIDDEN"), "{what}: {answer}");
        let after = self.row(family, &code);
        assert_eq!(after, expected, "{what}: the item changed");
        assert_eq!(after.team.as_deref(), Some("beta"), "{what}");
    }
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Robin gives a document of alpha to gamma while an admin gives it to
/// beta: Robin has no right on a document of beta, so it stays there.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_owner_checks_the_owner_of_the_locked_row() {
    let mut f = fixture("kairos_doc_owner_locks_t0893_test").await;
    f.race(
        "documents",
        false,
        Write::Rest(
            "PATCH",
            "/api/documents/{code}/owner",
            json!({"team": "gamma"}),
        ),
        "REST owner",
    )
    .await;
    f.race(
        "documents",
        false,
        Write::Mcp(
            "move_item",
            json!({"short_code": "{code}", "to_team": "gamma"}),
        ),
        "MCP move_item",
    )
    .await;
}

/// Each edit of a document and of an ADR, on the two surfaces.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_checks_the_owner_of_the_locked_row() {
    let mut f = fixture("kairos_doc_edit_locks_t0893_test").await;
    let priority = f
        .admin
        .ok(
            "POST",
            "/api/metadata-definitions",
            json!({"name": "Area", "slug": "area", "field_type": "string"}),
        )
        .await;
    assert!(priority["id"].is_string(), "{priority}");
    f.admin
        .ok(
            "POST",
            "/api/repositories",
            json!({"slug": "shop", "repo_full_name": "acme/shop", "team": "beta", "repo_url": "https://example.com/shop",
                   "forge": "github"}),
        )
        .await;
    let edit = json!({"content": "Robin's text.", "version": 2});
    for (family, one) in [("documents", "document"), ("adrs", "adr")] {
        let path: &'static str = Box::leak(format!("/api/{family}/{{code}}").into_boxed_str());
        let under = |end: &str| -> &'static str {
            Box::leak(format!("/api/{family}/{{code}}/{end}").into_boxed_str())
        };
        let mut cases = vec![
            (
                false,
                "REST content",
                Write::Rest("PATCH", path, edit.clone()),
            ),
            (
                false,
                "REST archive",
                Write::Rest("DELETE", path, Value::Null),
            ),
            (
                true,
                "REST restore",
                Write::Rest("POST", under("restore"), Value::Null),
            ),
            (
                false,
                "REST metadata",
                Write::Rest(
                    "PATCH",
                    under("metadata"),
                    json!({"values": {"area": "web"}}),
                ),
            ),
            (
                false,
                "REST note",
                Write::Rest("POST", under("notes"), json!({"text": "A note."})),
            ),
            (
                false,
                "REST external reference",
                Write::Rest(
                    "POST",
                    under("external"),
                    json!({"uri": "https://example.com/page"}),
                ),
            ),
            (
                false,
                "REST impacts",
                Write::Rest("POST", under("impacts"), json!({"repository": "shop"})),
            ),
            (
                false,
                "MCP update_item",
                Write::Mcp(
                    "update_item",
                    json!({"short_code": "{code}", "content": "Robin's text.", "version": 2}),
                ),
            ),
            (
                false,
                "MCP edit_item",
                Write::Mcp(
                    "edit_item",
                    json!({"short_code": "{code}", "search": "One", "replace": "Robin's"}),
                ),
            ),
            (
                false,
                "MCP append_note",
                Write::Mcp(
                    "append_note",
                    json!({"short_code": "{code}", "text": "A note."}),
                ),
            ),
            (
                false,
                "MCP set_metadata",
                Write::Mcp(
                    "set_metadata",
                    json!({"short_code": "{code}", "values": {"area": "web"}}),
                ),
            ),
            (
                false,
                "MCP delete_item",
                Write::Mcp(
                    "delete_item",
                    json!({"short_code": "{code}", "confirm": true}),
                ),
            ),
            (
                true,
                "MCP restore_item",
                Write::Mcp("restore_item", json!({"short_code": "{code}"})),
            ),
        ];
        if family == "documents" {
            cases.push((
                false,
                "REST lifecycle",
                Write::Rest(
                    "PATCH",
                    under("lifecycle"),
                    json!({"lifecycle": "published"}),
                ),
            ));
            cases.push((
                false,
                "MCP set_lifecycle",
                Write::Mcp(
                    "set_lifecycle",
                    json!({"short_code": "{code}", "lifecycle": "published"}),
                ),
            ));
        }
        for (archived, what, write) in cases {
            f.race(family, archived, write, &format!("{what} of a {one}"))
                .await;
        }
    }
}

/// An ADR goes on an ADR board only, and the refusal names the ADR board of
/// the team of the board, when the team has one.
#[tokio::test(flavor = "multi_thread")]
async fn an_adr_goes_on_an_adr_board_only() {
    let mut f = fixture("kairos_adr_board_only_t0893_test").await;
    let boards = f
        .admin
        .ok("GET", "/api/boards?limit=100", Value::Null)
        .await;
    let delivery = |prefix: &str| {
        boards["items"]
            .as_array()
            .expect("boards")
            .iter()
            .find(|b| b["board_level"] == "delivery" && b["code_prefix"] == prefix)
            .and_then(|b| b["slug"].as_str())
            .unwrap_or_else(|| panic!("no delivery board {prefix}: {boards}"))
            .to_string()
    };
    let (alpha, beta) = (delivery("ALPHA"), delivery("BETA"));
    let task = f
        .admin
        .ok(
            "POST",
            "/api/tasks",
            json!({"title": "The work", "board_id": alpha}),
        )
        .await;
    let task = task["short_code"].as_str().expect("a code").to_string();
    f.admin
        .ok(
            "POST",
            &format!("/api/tasks/{task}/notes"),
            json!({"text": "We decided."}),
        )
        .await;
    let promote: &'static str =
        Box::leak(format!("/api/tasks/{task}/notes/n-1/promote").into_boxed_str());
    for (board, send) in [
        (alpha.as_str(), "alpha-adrs"),
        (beta.as_str(), "the slug or the id of an ADR board"),
        ("strategy", "the slug or the id of an ADR board"),
    ] {
        let writes = [
            Write::Rest(
                "POST",
                "/api/adrs",
                json!({"title": "A decision", "board_id": board}),
            ),
            Write::Mcp(
                "create_item",
                json!({"item_type": "adr", "title": "A decision", "board": board}),
            ),
            Write::Rest("POST", promote, json!({"kind": "adr", "board": board})),
            Write::Mcp(
                "promote_note",
                json!({"short_code": task, "note_id": "n-1", "kind": "adr", "board": board}),
            ),
        ];
        for (at, write) in writes.iter().enumerate() {
            let (refusal, answer) = f.admin.write(write, "").await;
            let what = format!("write {at} on {board}: {answer}");
            assert_eq!(refusal.as_deref(), Some("VALIDATION"), "{what}");
            assert!(answer.contains("An ADR goes on an ADR board"), "{what}");
            assert!(answer.contains(send), "{what}");
        }
    }
    let adrs: Count = diesel::sql_query("SELECT count(*) AS n FROM adrs")
        .get_result(&mut f.conn)
        .expect("the ADRs");
    assert_eq!(adrs.n, 0, "a refused create leaves no ADR");
    // A person with no right on the board learns the board first, and not a
    // team to join.
    let on_beta = Write::Rest("POST", "/api/adrs", json!({"title": "x", "board_id": beta}));
    let (refusal, answer) = f.robin.write(&on_beta, "").await;
    assert_eq!(refusal.as_deref(), Some("VALIDATION"), "{answer}");
    f.robin
        .ok(
            "POST",
            promote,
            json!({"kind": "adr", "board": "alpha-adrs"}),
        )
        .await;
}
