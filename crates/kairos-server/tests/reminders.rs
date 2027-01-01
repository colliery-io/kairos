//! Reminders (GitHub issue 455). The acceptance criteria:
//!
//! 1. A person, or an agent key, sets a reminder on an item for a person, a
//!    team or the default (the holder of the claim, else the creator).
//! 2. At its time each recipient gets one `reminder` notification, once.
//! 3. A snooze makes it fire again; done and cancel close it, and only for
//!    the person who set it or a recipient.
//! 4. `get_item`, `board_items` and the board cards show the open reminders.
//! 5. A done or archived item loses its open reminders.
//! 6. The refusals and the rate limit.
//!
//! Runs against the dev Postgres and Dex. Owns the scratch database
//! `kairos_reminders_test`.

mod common;

use std::sync::Arc;

use chrono::{Duration, SecondsFormat, Utc};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use serde_json::{Value, json};
use uuid::Uuid;

use common::{
    AUDIENCE, ISSUER, base_config, recreate_scratch_db, spawn_server, user_token, with_database,
};
use kairos_client::types::CreateTaskRequest;
use kairos_client::types_notifications::{Notification, SetReminderRequest};
use kairos_client::types_org::{AddTeamMemberRequest, CreateTeamRequest};
use kairos_client::types_service_accounts::CreateApiKeyRequest;
use kairos_db::models::{NewOrganizationMember, OrgRole};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::middleware::auth::Authenticator;

const SCRATCH_DB: &str = "kairos_reminders_test";

/// The limit of this test: 6 reminders in one hour for each sender.
const LIMIT: u32 = 6;

fn user(conn: &mut PgConnection, email: &str) -> Uuid {
    users::table
        .filter(users::email.eq(email))
        .select(users::id)
        .first(conn)
        .expect("user row")
}

/// A time `hours` from now, as the API takes it.
fn in_hours(hours: i64) -> String {
    (Utc::now() + Duration::hours(hours)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn request(code: &str, text: &str, to: Option<&str>, team: Option<&str>) -> SetReminderRequest {
    SetReminderRequest {
        short_code: code.into(),
        at: in_hours(1),
        text: text.into(),
        to: to.map(Into::into),
        team: team.map(Into::into),
    }
}

/// Run the pass as if it is `hours` from now.
fn fire(conn: &mut PgConnection, hours: i64) -> u64 {
    kairos_db::reminders::pass(conn, Utc::now() + Duration::hours(hours), &mut || {})
        .expect("reminders pass")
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
                    "clientInfo": {"name": "kairos-reminders", "version": "0.0.0"},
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

    /// The first text block of a tool call (the answer), and whether it is
    /// an error.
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

    async fn call_ok(&mut self, tool: &str, arguments: Value) -> String {
        let (text, error) = self.call(tool, arguments).await;
        assert!(!error, "{tool}: {text}");
        text
    }
}

/// The reminder notifications of a person, newest first.
async fn reminders_of(client: &kairos_client::KairosClient) -> Vec<Notification> {
    client
        .notifications()
        .await
        .expect("notifications")
        .items
        .into_iter()
        .filter(|n| n.kind == "reminder")
        .collect()
}

#[tokio::test]
async fn reminders_fire_once_at_their_time_and_close_with_the_item() {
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
    let alice_token = user_token(&http, "alice").await;
    let bob_token = user_token(&http, "bob").await;
    let carol_token = user_token(&http, "carol").await;
    let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
    let auth = Arc::new(
        Authenticator::discover(ISSUER, AUDIENCE)
            .await
            .expect("OIDC discovery against live Dex"),
    );
    let mut config = base_config(&scratch_url);
    config.notice_limit_per_hour = LIMIT;
    let state = app::state_with(config, pool, auth);
    let server = spawn_server(app::router(state)).await;
    let admin = server.client(&svc_token, "acme");
    let alice = server.client(&alice_token, "acme");
    let bob = server.client(&bob_token, "acme");
    let carol = server.client(&carol_token, "acme");
    for client in [&admin, &alice, &bob, &carol] {
        let _ = client.whoami().await;
    }
    for (email, role) in [
        ("svc@kairos.test", OrgRole::Admin),
        ("alice@kairos.test", OrgRole::Member),
        ("bob@kairos.test", OrgRole::Member),
        ("carol@kairos.test", OrgRole::Member),
    ] {
        let user_id = user(&mut conn, email);
        diesel::insert_into(organization_members::table)
            .values(NewOrganizationMember {
                organization_id: org_id,
                user_id,
                role,
            })
            .execute(&mut conn)
            .expect("granting membership");
    }
    diesel::update(users::table.filter(users::email.eq("bob@kairos.test")))
        .set(users::user_name.eq("bob"))
        .execute(&mut conn)
        .expect("user name");
    let bob_id = user(&mut conn, "bob@kairos.test");
    let carol_id = user(&mut conn, "carol@kairos.test");
    let web = admin
        .create_team(&CreateTeamRequest {
            name: "Web".into(),
            slug: "web".into(),
            code_prefix: "WEB".into(),
            team_type: None,
        })
        .await
        .expect("team");
    for member in [bob_id, carol_id] {
        admin
            .add_team_member(
                &web.id,
                &AddTeamMemberRequest {
                    user_id: member.to_string(),
                },
            )
            .await
            .expect("member of web");
    }
    let task = admin
        .create_task(&CreateTaskRequest {
            board_id: web.delivery_board_id.clone(),
            column_id: None,
            title: "Ship the page".into(),
            content: String::new(),
            task_type: None,
            work_class: None,
            team_id: None,
            repository: None,
            from_team: None,
            parent: None,
        })
        .await
        .expect("task");

    let code = task.short_code.clone();

    // --- 1 and 6. Set, and the refusals --------------------------------------
    let to_bob = alice
        .set_reminder(&request(&code, "Compare the first day.", Some("bob"), None))
        .await
        .expect("reminder to bob");
    assert_eq!(to_bob.state, "scheduled");
    assert_eq!(to_bob.short_code.as_deref(), Some(code.as_str()));
    let default = alice
        .set_reminder(&request(&code, "Look at the job.", None, None))
        .await
        .expect("default reminder");
    assert_eq!(default.to, None);
    let team = alice
        .set_reminder(&request(&code, "Turn off the old one.", None, Some("web")))
        .await
        .expect("team reminder");
    assert_eq!(team.to.as_deref(), Some("web"));

    let mut past = request(&code, "Too late.", None, None);
    past.at = in_hours(-1);
    let mut no_zone = request(&code, "No zone.", None, None);
    no_zone.at = "2999-01-01T10:00:00".into();
    for bad in [
        past,
        no_zone,
        request(&code, "  ", None, None),
        request(&code, "Both.", Some("bob"), Some("web")),
        request("WEB-T-9999", "No item.", None, None),
    ] {
        assert!(alice.set_reminder(&bad).await.is_err(), "{bad:?}");
    }

    // --- 4. The reads --------------------------------------------------------
    let laptop = alice
        .create_agent_key(&CreateApiKeyRequest {
            name: "laptop".into(),
            expires_at: None,
            no_expiry: false,
            scope: None,
        })
        .await
        .expect("agent key");
    let mut agent = Mcp::connect(&server.base_url, &laptop.key).await;
    let text = agent.call_ok("get_item", json!({"short_code": code})).await;
    assert!(text.contains("Compare the first day."), "{text}");
    let text = agent
        .call_ok("board_items", json!({"board": web.delivery_board_id}))
        .await;
    assert!(text.contains(" [reminder "), "{text}");
    let text = agent.call_ok("list_reminders", json!({})).await;
    assert!(text.contains(&default.id), "{text}");

    assert_eq!(fire(&mut conn, 0), 0, "not yet due");

    // A due reminder puts its item on the "for me" page of the recipient.
    let work = bob.my_work().await.expect("work");
    assert!(work.tasks.is_empty(), "not yet due: {work:?}");
    diesel::sql_query(
        "UPDATE org_acme.reminders SET due_at = now() - interval '1 minute' \
          WHERE text = 'Compare the first day.'",
    )
    .execute(&mut conn)
    .expect("make it due");
    let work = bob.my_work().await.expect("work");
    assert_eq!(work.tasks.len(), 1, "{work:?}");
    assert_eq!(work.tasks[0].reasons, vec!["reminded".to_string()]);
    assert_eq!(work.tasks[0].reminders[0].text, "Compare the first day.");
    let work = carol.my_work().await.expect("work");
    assert!(work.tasks.is_empty(), "not her reminder: {work:?}");

    // --- 2. Each fires once, to the right people -----------------------------
    assert_eq!(fire(&mut conn, 2), 3);
    assert_eq!(fire(&mut conn, 2), 0, "once only");
    let bobs = reminders_of(&bob).await;
    assert_eq!(bobs.len(), 2, "his own and the team one: {bobs:?}");
    assert_eq!(reminders_of(&carol).await.len(), 1, "the team one");
    assert!(reminders_of(&alice).await.is_empty());
    // The default goes to the creator: no person has the claim.
    let admins = reminders_of(&admin).await;
    assert_eq!(admins.len(), 1, "{admins:?}");
    assert!(
        admins[0].text.contains("Look at the job."),
        "{}",
        admins[0].text
    );

    // --- 3. Snooze, done, cancel ---------------------------------------------
    let (text, error) = agent
        .call(
            "snooze_reminder",
            json!({"reminder_id": to_bob.id, "at": "2000-01-01T00:00:00Z"}),
        )
        .await;
    assert!(error, "a past time: {text}");
    agent
        .call_ok(
            "snooze_reminder",
            json!({"reminder_id": to_bob.id, "at": in_hours(5)}),
        )
        .await;
    assert_eq!(fire(&mut conn, 6), 1, "the snoozed one fires again");
    assert_eq!(reminders_of(&bob).await.len(), 3);
    let mut carol_agent = Mcp::connect(&server.base_url, &carol_token).await;
    let (text, error) = carol_agent
        .call("complete_reminder", json!({"reminder_id": to_bob.id}))
        .await;
    assert!(error && text.contains("not yours"), "{text}");
    let text = carol_agent
        .call_ok("complete_reminder", json!({"reminder_id": team.id}))
        .await;
    assert!(text.contains(" done "), "{text}");
    let (text, error) = agent
        .call("cancel_reminder", json!({"reminder_id": team.id}))
        .await;
    assert!(error && text.contains("closed the reminder"), "{text}");
    agent
        .call_ok("cancel_reminder", json!({"reminder_id": default.id}))
        .await;

    // A reminder from an agent key names the key in the bell.
    let text = agent
        .call_ok(
            "set_reminder",
            json!({"short_code": code, "at": in_hours(1), "text": "From the agent.", "to": "me"}),
        )
        .await;
    assert!(text.contains("set by an agent"), "{text}");
    assert_eq!(fire(&mut conn, 2), 1);
    let alices = reminders_of(&alice).await;
    assert_eq!(alices.len(), 1, "her own agent tells her: {alices:?}");
    assert_eq!(alices[0].agent_key_name.as_deref(), Some("laptop"));

    // --- 5. The archive of the item closes each open reminder ----------------
    admin.delete_task(&code).await.expect("archive");
    let text = agent.call_ok("list_reminders", json!({})).await;
    assert!(text.contains("No open reminders."), "{text}");
    assert_eq!(fire(&mut conn, 100), 0);

    // A done item closes its reminders and takes no new one.
    let done = carol_agent
        .call_ok(
            "create_item",
            json!({"item_type": "task", "board": web.delivery_board_id, "title": "Done soon"}),
        )
        .await;
    let done = done
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-'))
        .find(|w| w.starts_with("WEB-T-"))
        .expect("the code of the new task")
        .to_string();
    carol_agent
        .call_ok(
            "set_reminder",
            json!({"short_code": done, "at": in_hours(1), "text": "Check it."}),
        )
        .await;
    for column in ["Todo", "Active", "Completed"] {
        carol_agent
            .call_ok(
                "transition_item",
                json!({"short_code": done, "to_column": column}),
            )
            .await;
    }
    let text = carol_agent.call_ok("list_reminders", json!({})).await;
    assert!(text.contains("No open reminders."), "{text}");
    let (text, error) = carol_agent
        .call(
            "set_reminder",
            json!({"short_code": done, "at": in_hours(1), "text": "After done."}),
        )
        .await;
    assert!(error && text.contains("is done"), "{text}");

    // --- 6. The rate limit ---------------------------------------------------
    let other = admin
        .create_task(&CreateTaskRequest {
            board_id: web.delivery_board_id.clone(),
            column_id: None,
            title: "The next one".into(),
            content: String::new(),
            task_type: None,
            work_class: None,
            team_id: None,
            repository: None,
            from_team: None,
            parent: None,
        })
        .await
        .expect("task");
    // Alice set 3 with no key.
    for n in 0..3 {
        alice
            .set_reminder(&request(&other.short_code, "Again.", None, None))
            .await
            .unwrap_or_else(|e| panic!("reminder {n}: {e:?}"));
    }
    let refused = alice
        .set_reminder(&request(&other.short_code, "Too many.", None, None))
        .await
        .expect_err("over the limit");
    assert!(
        format!("{refused:?}").contains("REMINDER_RATE_LIMITED"),
        "{refused:?}"
    );
}
