//! Integration test for KAIROS-T-0893 (KAIROS-A-0094): a team or the
//! organization owns a document, and the document impacts a repository. Until
//! then the owner was a board (COLLIERY-T-0269, COLLIERY-T-3109).
//!
//! THE MODEL.
//!
//! | Link | What it says |
//! |---|---|
//! | document -> team, or the organization | The OWNER. It gives the right to write. |
//! | document -> repository, `impacts` | What the document is ABOUT. It gives NO right. |
//!
//! THE RULES.
//! 1. A create names one owner: `team`, or `organization: true`. None, or
//!    the two, is refused, and the refusal says what to send. A `board` is
//!    refused, and the refusal names `team`. A parent gives no owner.
//! 2. A member of the owner team writes. An organization admin writes all,
//!    and only an admin writes the documents of the organization.
//! 3. The creator can edit. A grant on a board gives no right.
//! 4. The last `supports` edge of a document can go. A document always has
//!    one owner.
//! 5. The change of the owner needs the right on the owner now AND on the
//!    new owner.
//! 6. An `impacts` link needs the right to edit the document or the ADR,
//!    and no right on the repository. The link gives no right.
//! 7. A document is not on a board.
//!
//! This is a security boundary, so the negative cases are the contract.
//! Each refusal is checked where the data is stored.
//!
//! Every check is recorded and the test fails at the end with the full
//! list, so one run shows each broken case and not only the first.
//!
//! Runs against the LIVE compose stack (`angreal services up`). Owns the
//! scratch database `kairos_document_owner_t0269_test`.
//!
//! Cast:
//! - `svc`   — org admin: sets the world up,
//! - `alice` — member of team `web`,
//! - `bob`   — member of team `platform`,
//! - `carol` — org member in no team.

mod common;

use std::sync::Arc;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use common::{
    AUDIENCE, ISSUER, base_config, drop_scratch_db, recreate_scratch_db, spawn_server, user_token,
    with_database,
};
use kairos_client::types::{
    Adr, CreateAdrRequest, CreateDocumentRequest, CreateInitiativeRequest, CreateStrategyRequest,
    CreateTaskRequest, Document, ImpactListQuery, Pagination, SetDocumentOwnerRequest, Task,
    UpdateContentRequest,
};
use kairos_client::types_meta::{ActivityQuery, CreateRelationshipRequest};
use kairos_client::types_org::{AddBoardMemberRequest, AddTeamMemberRequest, CreateTeamRequest};
use kairos_client::types_repositories::CreateRepositoryRequest;
use kairos_client::types_search::{SearchFilter, SearchRequest};
use kairos_client::{EntityKind, Error, KairosClient};
use kairos_db::models::{BoardLevel, NewOrganizationMember, OrgRole};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::middleware::auth::Authenticator;

const SCRATCH_DB: &str = "kairos_document_owner_t0269_test";

/// The owner "the organization" of the helpers below; each other text is a
/// team.
const ORG: &str = "@organization";

/// The text of the refusal of an owner that is not one. `request` is
/// `request` (REST) or `call` (MCP), `fault` is what is wrong, and `team` and
/// `organization` are the names of the inputs.
fn owner_text(request: &str, fault: &str, team: &str, organization: &str) -> String {
    format!(
        "The {request} {fault}. A document has one owner: a team or the organization. Send \
         {team}, the slug or the id of the owner team. For the organization, send \
         {organization} (only an organization admin can)."
    )
}

fn rest_owner_text(fault: &str) -> String {
    owner_text("request", fault, "team", "organization: true")
}

fn mcp_owner_text(fault: &str) -> String {
    owner_text("call", fault, "`team`", "`organization: true`")
}

fn user_id(conn: &mut PgConnection, email: &str) -> Uuid {
    users::table
        .filter(users::email.eq(email))
        .select(users::id)
        .first(conn)
        .unwrap_or_else(|e| panic!("user {email} not provisioned: {e}"))
}

fn org_id(conn: &mut PgConnection, slug: &str) -> Uuid {
    organizations::table
        .filter(organizations::slug.eq(slug))
        .select(organizations::id)
        .first(conn)
        .expect("org row")
}

fn add_member(conn: &mut PgConnection, org: Uuid, user: Uuid, role: OrgRole) {
    diesel::insert_into(organization_members::table)
        .values(NewOrganizationMember {
            organization_id: org,
            user_id: user,
            role,
        })
        .execute(conn)
        .expect("granting membership");
}

fn board_of_level(conn: &mut PgConnection, level: BoardLevel) -> String {
    use kairos_db::schema::boards::dsl;
    let id: Uuid = dsl::boards
        .filter(dsl::board_level.eq(level))
        .filter(dsl::deleted_at.is_null())
        .select(dsl::id)
        .first(conn)
        .unwrap_or_else(|e| panic!("no {level:?} board: {e}"));
    id.to_string()
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

fn count(conn: &mut PgConnection, sql: &str) -> i64 {
    diesel::sql_query(sql)
        .get_result::<Count>(conn)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .count
}

/// The number of documents of the tenant, archived or not.
fn document_count(conn: &mut PgConnection) -> i64 {
    count(conn, "SELECT count(*)::bigint AS count FROM documents")
}

/// The number of `impacts` links of the tenant.
fn impact_count(conn: &mut PgConnection) -> i64 {
    count(conn, "SELECT count(*)::bigint AS count FROM item_impacts")
}

/// The number of entries of the activity log of the tenant.
fn activity_count(conn: &mut PgConnection) -> i64 {
    count(conn, "SELECT count(*)::bigint AS count FROM activity_log")
}

/// The number of `supports` edges that point at `target`.
fn parents_of(conn: &mut PgConnection, target: &str) -> i64 {
    diesel::sql_query(
        "SELECT count(*)::bigint AS count \
           FROM item_relationships r \
           JOIN entity_directory t ON t.id = r.target_id \
          WHERE t.short_code = $1 AND r.relationship::text = 'supports'",
    )
    .bind::<Text, _>(target)
    .get_result::<Count>(conn)
    .expect("counting parents")
    .count
}

/// The number of `impacts` links from `item` to the repository `slug`,
/// read where the links are stored.
fn impacts_between(conn: &mut PgConnection, item: &str, slug: &str) -> i64 {
    diesel::sql_query(
        "SELECT count(*)::bigint AS count \
           FROM item_impacts i \
           JOIN entity_directory d ON d.id = i.item_id \
           JOIN repositories r ON r.id = i.target_id \
          WHERE d.short_code = $1 AND r.slug = $2 AND i.target_kind = 'repository'",
    )
    .bind::<Text, _>(item)
    .bind::<Text, _>(slug)
    .get_result::<Count>(conn)
    .expect("counting impacts")
    .count
}

/// The owner of the document, read from the table: the slug of the team, or
/// [`ORG`].
fn stored_owner(conn: &mut PgConnection, document: &str) -> String {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Nullable<Text>)]
        slug: Option<String>,
    }
    diesel::sql_query(
        "SELECT t.slug FROM documents d LEFT JOIN teams t ON t.id = d.team_id \
          WHERE d.short_code = $1",
    )
    .bind::<Text, _>(document)
    .get_result::<Row>(conn)
    .unwrap_or_else(|e| panic!("no document {document}: {e}"))
    .slug
    .unwrap_or_else(|| ORG.to_string())
}

/// `updated_at` of the document as text, read from the table.
fn stored_updated_at(conn: &mut PgConnection, document: &str) -> String {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        updated_at: String,
    }
    diesel::sql_query("SELECT updated_at::text AS updated_at FROM documents WHERE short_code = $1")
        .bind::<Text, _>(document)
        .get_result::<Row>(conn)
        .unwrap_or_else(|e| panic!("no document {document}: {e}"))
        .updated_at
}

/// The id of the edge, read where the edges are stored.
fn edge_id(conn: &mut PgConnection, source: &str, target: &str, relationship: &str) -> String {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        id: String,
    }
    diesel::sql_query(
        "SELECT r.id::text AS id \
           FROM item_relationships r \
           JOIN entity_directory s ON s.id = r.source_id \
           JOIN entity_directory t ON t.id = r.target_id \
          WHERE s.short_code = $1 AND t.short_code = $2 \
            AND r.relationship::text = $3",
    )
    .bind::<Text, _>(source)
    .bind::<Text, _>(target)
    .bind::<Text, _>(relationship)
    .get_result::<Row>(conn)
    .unwrap_or_else(|e| panic!("no edge {source} -[{relationship}]-> {target}: {e}"))
    .id
}

/// Every check of the run. A failed check is recorded, and the test goes
/// on, so that one run reports each broken case.
#[derive(Default)]
struct Checks {
    passed: usize,
    failures: Vec<String>,
}

impl Checks {
    fn check(&mut self, case: &str, holds: bool, detail: impl std::fmt::Display) {
        if holds {
            self.passed += 1;
        } else {
            self.failures.push(format!("{case}: {detail}"));
        }
    }

    /// The two values are equal.
    fn same<T: PartialEq + std::fmt::Debug>(&mut self, case: &str, got: T, want: T) {
        let holds = got == want;
        self.check(case, holds, format!("got {got:?}, want {want:?}"));
    }

    /// The call must succeed.
    fn allowed<T>(&mut self, case: &str, result: Result<T, Error>) -> Option<T> {
        match result {
            Ok(value) => {
                self.passed += 1;
                Some(value)
            }
            Err(err) => {
                self.failures
                    .push(format!("{case}: expected success, got {err}"));
                None
            }
        }
    }

    /// The call must be refused with 403 `FORBIDDEN`. Returns the message
    /// and the details of the refusal.
    fn refused<T: std::fmt::Debug>(
        &mut self,
        case: &str,
        result: Result<T, Error>,
    ) -> Option<(String, Value)> {
        match result {
            Err(Error::Forbidden {
                code,
                message,
                details,
                ..
            }) if code == "FORBIDDEN" => {
                self.passed += 1;
                Some((message, details))
            }
            Err(err) => {
                self.failures
                    .push(format!("{case}: expected 403 FORBIDDEN, got {err}"));
                None
            }
            Ok(value) => {
                self.failures.push(format!(
                    "{case}: expected 403 FORBIDDEN, but the call SUCCEEDED: {value:?}"
                ));
                None
            }
        }
    }

    /// The call must be refused with this status and this code. Returns
    /// the message and the details of the refusal.
    fn refused_with<T: std::fmt::Debug>(
        &mut self,
        case: &str,
        want_status: u16,
        want_code: &str,
        result: Result<T, Error>,
    ) -> Option<(String, Value)> {
        let got = match result {
            Ok(value) => {
                self.failures.push(format!(
                    "{case}: expected {want_status} {want_code}, but the call SUCCEEDED: \
                     {value:?}"
                ));
                return None;
            }
            Err(Error::Other {
                status,
                code,
                message,
                details,
            }) => (status, code, message, details),
            Err(Error::Validation {
                status,
                message,
                details,
                ..
            }) => (status, "VALIDATION".to_string(), message, details),
            Err(Error::NotFound {
                code,
                message,
                details,
            }) => (404, code, message, details),
            Err(Error::Conflict {
                code,
                message,
                details,
                ..
            }) => (409, code, message, details),
            Err(Error::Forbidden {
                code,
                message,
                details,
                ..
            }) => (403, code, message, details),
            Err(err) => {
                self.failures.push(format!(
                    "{case}: expected {want_status} {want_code}, got {err}"
                ));
                return None;
            }
        };
        let (status, code, message, details) = got;
        if status == want_status && code == want_code {
            self.passed += 1;
            Some((message, details))
        } else {
            self.failures.push(format!(
                "{case}: expected {want_status} {want_code}, got {status} {code}: {message}"
            ));
            None
        }
    }

    /// The MCP call must succeed, with this text.
    fn mcp_text(&mut self, case: &str, (is_error, text): &(bool, String), want: &str) {
        self.check(
            case,
            !is_error && text == want,
            format!("expected the text {want:?}, got is_error={is_error}: {text:?}"),
        );
    }

    /// The MCP call must be refused with this code.
    fn mcp_refused(&mut self, case: &str, code: &str, (is_error, text): &(bool, String)) {
        self.check(
            case,
            *is_error && text.starts_with(&format!("{code}: ")),
            format!("expected {code}, got is_error={is_error}: {text}"),
        );
    }

    fn finish(self) {
        assert!(
            self.failures.is_empty(),
            "{} of {} checks FAILED:\n  - {}",
            self.failures.len(),
            self.failures.len() + self.passed,
            self.failures.join("\n  - ")
        );
        eprintln!("document_owner: {} checks passed", self.passed);
    }
}

/// Minimal MCP session over HTTP (initialize → initialized → tools/call).
struct McpSession {
    http: reqwest::Client,
    url: String,
    token: String,
    tenant: String,
    next_id: u64,
}

impl McpSession {
    async fn open(base_url: &str, token: &str, tenant: &str) -> Self {
        let http = reqwest::Client::new();
        // KAIROS-T-0454: each tool is listed.
        let url = format!("{base_url}/mcp?profile=all");
        let response = http
            .post(&url)
            .bearer_auth(token)
            .header("X-Tenant", tenant)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "kairos-t0269-test", "version": "0.0.0"},
                },
            }))
            .send()
            .await
            .expect("initialize");
        assert_eq!(response.status(), 200, "initialize failed");
        let session = Self {
            http,
            url,
            token: token.to_string(),
            tenant: tenant.to_string(),
            next_id: 0,
        };
        let response = session
            .http
            .post(&session.url)
            .bearer_auth(&session.token)
            .header("X-Tenant", &session.tenant)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .send()
            .await
            .expect("initialized");
        assert_eq!(response.status(), 202, "initialized notify");
        session
    }

    /// One JSON-RPC request; returns the `result`.
    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let response = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("X-Tenant", &self.tenant)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params,
            }))
            .send()
            .await
            .expect("rpc");
        assert_eq!(response.status(), 200, "{method} HTTP status");
        let body = response.text().await.expect("body");
        let message: Value = serde_json::from_str::<Value>(&body)
            .ok()
            .filter(|v| v.get("jsonrpc").is_some())
            .or_else(|| {
                body.lines()
                    .filter_map(|line| line.strip_prefix("data:"))
                    .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
                    .find(|v| v.get("jsonrpc").is_some())
            })
            .unwrap_or_else(|| panic!("no JSON-RPC message in response body: {body:?}"));
        message["result"].clone()
    }

    /// Call a tool; returns `(is_error, text)`.
    async fn call(&mut self, tool: &str, arguments: Value) -> (bool, String) {
        let result = self
            .rpc("tools/call", json!({"name": tool, "arguments": arguments}))
            .await;
        let is_error = result["isError"].as_bool().unwrap_or(false);
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no text content: {result}"))
            .to_string();
        (is_error, text)
    }

    async fn link(&mut self, tool: &str, source: &str, target: &str, rel: &str) -> (bool, String) {
        self.call(
            tool,
            json!({"source": source, "target": target, "relationship": rel}),
        )
        .await
    }
}

async fn task_by(client: &KairosClient, board: &str, title: &str, repo: Option<&str>) -> Task {
    client
        .create_task(&CreateTaskRequest {
            board_id: Some(board.into()),
            column_id: None,
            title: title.into(),
            content: "original content".into(),
            task_type: None,
            work_class: None,
            team_id: None,
            repository: repo.map(str::to_string),
            from_team: None,
            parent: None,
        })
        .await
        .unwrap_or_else(|e| panic!("creating task {title:?}: {e}"))
}

/// The body of a change of the owner.
fn owner(name: &str) -> SetDocumentOwnerRequest {
    SetDocumentOwnerRequest {
        team: (name != ORG).then(|| name.to_string()),
        organization: name == ORG,
        rename: false,
    }
}

/// The body of a document create. `None` names no owner, which the server
/// refuses.
fn document(owner: Option<&str>, parent: Option<&str>, title: &str) -> CreateDocumentRequest {
    CreateDocumentRequest {
        title: title.into(),
        team: owner.filter(|name| *name != ORG).map(str::to_string),
        organization: owner == Some(ORG),
        content: Some("original content".into()),
        template_id: None,
        parent_short_code: parent.map(str::to_string),
    }
}

/// A precondition of the fixture: a document as `client`. The test stops
/// if the server refuses it.
async fn document_by(
    client: &KairosClient,
    owner: Option<&str>,
    parent: Option<&str>,
    title: &str,
) -> Document {
    client
        .create_document(&document(owner, parent, title))
        .await
        .unwrap_or_else(|e| panic!("creating document {title:?}: {e}"))
}

async fn adr_by(client: &KairosClient, board: &str, title: &str) -> Adr {
    client
        .create_adr(&CreateAdrRequest {
            board_id: Some(board.into()),
            column_id: None,
            title: title.into(),
            content: "original content".into(),
            decision_maker: None,
            decision_date: None,
            parent: None,
        })
        .await
        .unwrap_or_else(|e| panic!("creating ADR {title:?}: {e}"))
}

async fn repository_by(client: &KairosClient, slug: &str, team: &str) {
    client
        .create_repository(&CreateRepositoryRequest {
            slug: Some(slug.into()),
            forge: "github".into(),
            repo_full_name: format!("acme/{slug}"),
            repo_url: format!("https://github.com/acme/{slug}"),
            default_branch: None,
            team: team.into(),
            description: None,
        })
        .await
        .unwrap_or_else(|e| panic!("creating repository {slug}: {e}"));
}

/// Try to edit the document as `client`: the title stays, the content is
/// `text`. The edit rule decides.
async fn edit(client: &KairosClient, document: &str, text: &str) -> Result<Document, Error> {
    let current = client.get_document(document).await.expect("read");
    client
        .update_document(
            document,
            &UpdateContentRequest {
                title: None,
                content: text.into(),
                version: current.version,
            },
        )
        .await
}

async fn grant(svc: &KairosClient, board: &str, user: Uuid, capability: &str) {
    svc.add_board_member(
        board,
        &AddBoardMemberRequest {
            user_id: user.to_string(),
            capabilities: vec![capability.into()],
        },
    )
    .await
    .unwrap_or_else(|e| panic!("granting {capability} on {board}: {e}"));
}

/// The entries of the activity log about one item, the newest first.
async fn activity_of(client: &KairosClient, item_id: &str) -> Vec<(String, String)> {
    client
        .activity(&ActivityQuery {
            entity_id: Some(item_id.into()),
            ..ActivityQuery::default()
        })
        .await
        .expect("activity")
        .items
        .into_iter()
        .map(|entry| (entry.action, entry.details))
        .collect()
}

/// No sentence of the message has more than 20 words.
fn short_sentences(message: &str) -> bool {
    message
        .split(['.', '?', '!'])
        .all(|sentence| sentence.split_whitespace().count() <= 20)
}

/// The short codes of the result of a search, of the three types that a
/// repository filter keeps, sorted.
async fn search_codes(client: &KairosClient, filter: SearchFilter) -> Result<Vec<String>, Error> {
    let response = client
        .search(&SearchRequest {
            filter: Some(filter),
            limit: Some(100),
            ..SearchRequest::default()
        })
        .await?;
    let results = response.results;
    let mut codes: Vec<String> = results
        .strategies
        .into_iter()
        .map(|item| item.short_code)
        .chain(results.initiatives.into_iter().map(|item| item.short_code))
        .chain(results.tasks.into_iter().map(|item| item.short_code))
        .chain(results.documents.into_iter().map(|item| item.short_code))
        .chain(results.adrs.into_iter().map(|item| item.short_code))
        .collect();
    codes.sort();
    Ok(codes)
}

fn sorted(mut codes: Vec<String>) -> Vec<String> {
    codes.sort();
    codes
}

#[tokio::test]
async fn a_document_names_its_owner_and_impacts_a_repository_against_live_stack() {
    let mut admin_conn = recreate_scratch_db(SCRATCH_DB);
    let scratch_url = with_database(&common::admin_database_url(), SCRATCH_DB);
    let mut conn = PgConnection::establish(&scratch_url).expect("connecting to scratch database");
    run_public_migrations(&mut conn).expect("running public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    let acme = org_id(&mut conn, "acme");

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
    let router = app::router(app::state_with(
        base_config(&scratch_url),
        pool.clone(),
        auth.clone(),
    ));
    let server = spawn_server(router).await;
    let base = server.base_url.clone();
    let svc = server.client(&svc_token, "acme");
    let alice = server.client(&alice_token, "acme");
    let bob = server.client(&bob_token, "acme");
    let carol = server.client(&carol_token, "acme");

    for client in [&svc, &alice, &bob, &carol] {
        let _ = client.whoami().await;
    }
    let svc_id = user_id(&mut conn, "svc@kairos.test");
    let alice_id = user_id(&mut conn, "alice@kairos.test");
    let bob_id = user_id(&mut conn, "bob@kairos.test");
    let carol_id = user_id(&mut conn, "carol@kairos.test");
    add_member(&mut conn, acme, svc_id, OrgRole::Admin);
    add_member(&mut conn, acme, alice_id, OrgRole::Member);
    add_member(&mut conn, acme, bob_id, OrgRole::Member);
    add_member(&mut conn, acme, carol_id, OrgRole::Member);

    let mut teams = Vec::new();
    for (name, slug) in [("Platform", "platform"), ("Web", "web")] {
        teams.push(
            svc.create_team(&CreateTeamRequest {
                name: name.into(),
                slug: slug.into(),
                code_prefix: kairos_core::short_code::prefix_from_slug(slug),
                team_type: None,
            })
            .await
            .expect("team"),
        );
    }
    let platform_board = teams[0].delivery_board_id.clone().expect("platform board");
    let web_board = teams[1].delivery_board_id.clone().expect("web board");
    const PLATFORM: &str = "platform";
    const WEB: &str = "web";
    const PLATFORM_BOARD: &str = "platform-delivery";
    let (platform_id, web_id) = (teams[0].id.clone(), teams[1].id.clone());
    for (team, member) in [(&teams[0], bob_id), (&teams[1], alice_id)] {
        svc.add_team_member(
            &team.id,
            &AddTeamMemberRequest {
                user_id: member.to_string(),
            },
        )
        .await
        .expect("team member");
    }

    diesel::sql_query("SET search_path TO org_acme, public")
        .execute(&mut conn)
        .expect("pinning search_path");
    let strategy_board = board_of_level(&mut conn, BoardLevel::Strategy);
    let initiative_board = board_of_level(&mut conn, BoardLevel::Initiative);
    let adr_board = board_of_level(&mut conn, BoardLevel::Adr);

    // The repositories. `fidius` is of platform, `hlin` is of web, and
    // `old-lib` gets archived in the test.
    repository_by(&svc, "fidius", "platform").await;
    repository_by(&svc, "hlin", "web").await;
    repository_by(&svc, "old-lib", "platform").await;

    let mut checks = Checks::default();
    let mut alice_mcp = McpSession::open(&base, &alice_token, "acme").await;
    let mut bob_mcp = McpSession::open(&base, &bob_token, "acme").await;
    let mut svc_mcp = McpSession::open(&base, &svc_token, "acme").await;

    // `of_alice` is on the board of web: alice edits it as a member of the
    // team, and bob can NOT edit it. `of_bob` is on the board of platform.
    let of_alice = task_by(&alice, &web_board, "a task of alice", None).await;
    let of_bob = task_by(&bob, &platform_board, "a task of bob", Some("fidius")).await;

    // =======================================================================
    // A. The create
    // =======================================================================
    let created = checks.allowed(
        "A1 REST: a document of a team, by the id, and no parent",
        bob.create_document(&document(Some(&platform_id), None, "A1: owner only"))
            .await,
    );
    let a1 = created.expect("A1 is the base of later cases");
    checks.same(
        "A1: the response has the owner team",
        a1.team_id.clone(),
        Some(platform_id.clone()),
    );
    checks.same(
        "A1: the row has the owner team",
        stored_owner(&mut conn, &a1.short_code),
        PLATFORM.to_string(),
    );
    checks.check(
        "A1: the code has the prefix of the delivery board of the team",
        a1.short_code.starts_with("PLATFORM-D-"),
        &a1.short_code,
    );
    checks.same(
        "A1: the document supports nothing",
        parents_of(&mut conn, &a1.short_code),
        0,
    );
    checks.check(
        "A1: the response has an empty list of impacts",
        a1.impacts.is_empty(),
        format!("{:?}", a1.impacts),
    );

    // A parent gives a document no owner.
    let before = document_count(&mut conn);
    let refusal = checks.refused_with(
        "A2 REST: a document with a parent and no owner is refused",
        422,
        "VALIDATION",
        bob.create_document(&document(None, Some(&of_bob.short_code), "A2: parent only"))
            .await,
    );
    if let Some((message, details)) = refusal {
        checks.same(
            "A2: the refusal says what to send",
            (message, details["field"].as_str().map(str::to_string)),
            (rest_owner_text("names no owner"), Some("team".to_string())),
        );
    }
    for (what, body, fault) in [
        (
            "a null team",
            json!({"title": "A2", "team": null}),
            "names no owner",
        ),
        (
            "an empty team",
            json!({"title": "A2", "team": " "}),
            "names no owner",
        ),
        (
            "organization: false",
            json!({"title": "A2", "organization": false}),
            "names no owner",
        ),
        (
            "a team and the organization",
            json!({"title": "A2", "team": PLATFORM, "organization": true}),
            "names two owners",
        ),
    ] {
        let (status, reply) = svc
            .raw_request(Method::POST, "/api/documents", Some(&body))
            .await
            .expect("POST with no one owner");
        checks.check(
            &format!("A2 REST: {what} is refused, and the refusal says what to send"),
            status == 422
                && reply["error"]["code"] == "VALIDATION"
                && reply["error"]["details"]["field"] == "team"
                && reply["error"]["message"] == rest_owner_text(fault).as_str(),
            format!("{status} {reply}"),
        );
    }
    // A client of before sends a board: one refusal says what to send.
    let (status, body) = bob
        .raw_request(
            Method::POST,
            "/api/documents",
            Some(&json!({"title": "A2: a board", "board": PLATFORM_BOARD})),
        )
        .await
        .expect("POST with a board");
    checks.check(
        "A2 REST: a board is an unknown field, and the refusal names team",
        status == 422
            && body["error"]["code"] == "VALIDATION"
            && body["error"]["details"]["field"] == "board"
            && body["error"]["details"]["did_you_mean"] == "team"
            && body["error"]["message"].as_str().is_some_and(|message| {
                message.contains("Send team:") && message.contains("organization: true")
            }),
        format!("{status} {body}"),
    );
    checks.same(
        "A2: a refused create writes nothing",
        document_count(&mut conn),
        before,
    );

    // The team of bob, and a parent that bob cannot edit: the creator of
    // the document can link it (the link rule).
    let a3 = checks
        .allowed(
            "A3 REST: a document with an owner and a parent",
            bob.create_document(&document(
                Some(PLATFORM),
                Some(&of_alice.short_code),
                "A3: owner and parent",
            ))
            .await,
        )
        .expect("A3 is the base of later cases");
    checks.same(
        "A3: the team is accepted by its slug, and it is the owner",
        a3.team_id.clone(),
        Some(platform_id.clone()),
    );
    checks.same(
        "A3: the document has one parent",
        parents_of(&mut conn, &a3.short_code),
        1,
    );

    let before = document_count(&mut conn);
    let refusal = checks.refused_with(
        "A4 REST: a document with no owner and no parent",
        422,
        "VALIDATION",
        bob.create_document(&document(None, None, "A4: no owner"))
            .await,
    );
    if let Some((message, _)) = refusal {
        checks.same(
            "A4: the refusal says what to send",
            message.clone(),
            rest_owner_text("names no owner"),
        );
        checks.check(
            "A4: the sentences are short",
            short_sentences(&message),
            &message,
        );
    }
    checks.refused_with(
        "A5 REST: a team that does not exist",
        404,
        "NOT_FOUND",
        bob.create_document(&document(Some("no-such-team"), None, "A5: no team"))
            .await,
    );
    let refusal = checks.refused(
        "A6 REST: alice is not a member of the team platform",
        alice
            .create_document(&document(Some(PLATFORM), None, "A6: by alice"))
            .await,
    );
    if let Some((message, details)) = refusal {
        checks.same(
            "A6: the refusal says why",
            message.as_str(),
            "Only a member of the team \"platform\" or an organization admin can write the \
             documents and the ADRs of the team.",
        );
        checks.same(
            "A6: the details name the owner",
            (
                details["required_capability"].as_str(),
                details["team_id"].as_str(),
                details["owner"].as_str(),
                details["board_id"].is_null(),
            ),
            (
                Some("write_docs"),
                Some(platform_id.as_str()),
                Some("platform"),
                true,
            ),
        );
    }
    // The parent of alice does not give her the team of bob.
    checks.refused(
        "A6 REST: a parent that alice can edit gives no right on the owner",
        alice
            .create_document(&document(
                Some(PLATFORM),
                Some(&of_alice.short_code),
                "A6: by alice, with her parent",
            ))
            .await,
    );
    checks.same(
        "A4-A6: a refused create writes nothing",
        document_count(&mut conn),
        before,
    );

    // The same cases by MCP.
    let reply = bob_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP, owner only", "team": PLATFORM}),
        )
        .await;
    let a7 = reply
        .1
        .split_whitespace()
        .nth(2)
        .map(|code| code.trim_end_matches(':').to_string());
    let a7 = a7.expect("the short code of A7");
    checks.mcp_text(
        "A7 MCP: a document of a team",
        &reply,
        &format!("Created document {a7}: A7: MCP, owner only (version 1), owner team platform."),
    );
    checks.same(
        "A7 MCP: the row has the owner team",
        stored_owner(&mut conn, &a7),
        PLATFORM.to_string(),
    );
    let reply = bob_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP, the two", "team": PLATFORM,
                   "parent": of_alice.short_code}),
        )
        .await;
    checks.check(
        "A7 MCP: a document with an owner and a parent",
        !reply.0
            && reply.1.ends_with(&format!(
                "(version 1), owner team platform, supports {}.",
                of_alice.short_code
            )),
        &reply.1,
    );
    let before = document_count(&mut conn);
    let reply = bob_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP, parent only",
                   "parent": of_bob.short_code}),
        )
        .await;
    checks.same(
        "A7 MCP: a document with a parent and no owner is refused",
        reply.clone(),
        (
            true,
            format!(
                "VALIDATION: {}\ndetails: {{\"field\":\"team\"}}",
                mcp_owner_text("names no owner")
            ),
        ),
    );
    let reply = svc_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP, two owners", "team": PLATFORM,
                   "organization": true}),
        )
        .await;
    checks.check(
        "A7 MCP: a document with two owners",
        reply.0
            && reply.1.starts_with(&format!(
                "VALIDATION: {}",
                mcp_owner_text("names two owners")
            )),
        &reply.1,
    );
    let reply = bob_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP", "board": PLATFORM_BOARD}),
        )
        .await;
    checks.check(
        "A7 MCP: a board is refused, and the refusal says what to send",
        reply.0
            && reply.1.starts_with("VALIDATION: ")
            && reply.1.contains("Send `team`")
            && reply.1.contains("`organization: true`")
            && reply.1.contains("\"field\":\"board\""),
        &reply.1,
    );
    // The arguments of the owner are for a document only.
    let reply = bob_mcp
        .call(
            "create_item",
            json!({"item_type": "task", "title": "A7: a task", "team": PLATFORM}),
        )
        .await;
    checks.check(
        "A7 MCP: `team` is refused for a task, and the refusal names board",
        reply.0 && reply.1.contains("applies to documents") && reply.1.contains("Send `board`"),
        &reply.1,
    );
    let reply = bob_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP", "team": "no-such-team"}),
        )
        .await;
    checks.mcp_refused("A7 MCP: a team that does not exist", "NOT_FOUND", &reply);
    let reply = alice_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP, by alice", "team": PLATFORM}),
        )
        .await;
    checks.mcp_refused("A7 MCP: alice for the team platform", "FORBIDDEN", &reply);
    let reply = bob_mcp
        .call(
            "create_item",
            json!({"item_type": "document", "title": "A7: MCP", "team": PLATFORM,
                   "repository": "fidius"}),
        )
        .await;
    checks.check(
        "A7 MCP: `repository` is refused for a document, and the refusal names link_items",
        reply.0 && reply.1.starts_with("VALIDATION: ") && reply.1.contains("link_items"),
        &reply.1,
    );
    checks.same(
        "A7 MCP: a refused create writes nothing",
        document_count(&mut conn),
        before,
    );

    // A8. Only an organization admin writes for the organization.
    for (who, client) in [("bob", &bob), ("carol", &carol)] {
        let refusal = checks.refused(
            &format!("A8: {who} is no organization admin"),
            client
                .create_document(&document(Some(ORG), None, "A8: by a member"))
                .await,
        );
        if let Some((message, details)) = refusal {
            checks.same(
                "A8: the refusal says who can",
                (message.as_str(), details["owner"].as_str()),
                (
                    "Only an organization admin can write the documents and the ADRs of the \
                     organization.",
                    Some("organization"),
                ),
            );
        }
    }
    let of_org = checks
        .allowed(
            "A8: an admin creates a document of the organization",
            svc.create_document(&document(Some(ORG), None, "A8: the organization"))
                .await,
        )
        .expect("a document of the organization");
    checks.same(
        "A8: it has no team, and the prefix of the organization",
        (
            of_org.team_id.clone(),
            of_org.short_code.starts_with("ACME-D-"),
        ),
        (None, true),
    );
    checks.refused(
        "A8: a member does not edit a document of the organization",
        edit(&bob, &of_org.short_code, "taken by bob").await,
    );
    // A grant on a board gives no right on the documents of its team, and
    // the two old capabilities cannot be granted.
    grant(&svc, &platform_board, carol_id, "*").await;
    checks.refused(
        "A8: carol holds each capability of the board, and is in no team",
        carol
            .create_document(&document(Some(PLATFORM), None, "A8: by carol"))
            .await,
    );
    for gone in ["manage_documents", "manage_adrs", "write_docs"] {
        let refusal = checks.refused_with(
            &format!("A8: {gone} cannot be granted"),
            422,
            "VALIDATION",
            svc.add_board_member(
                &platform_board,
                &AddBoardMemberRequest {
                    user_id: carol_id.to_string(),
                    capabilities: vec![gone.into()],
                },
            )
            .await,
        );
        if let Some((message, _)) = refusal {
            checks.check(
                "A8: the refusal says to use the team",
                message.contains("add the person to the team"),
                &message,
            );
        }
    }
    svc.remove_board_member(&platform_board, &carol_id.to_string())
        .await
        .expect("removing the grant of carol");
    svc.add_team_member(
        &web_id,
        &AddTeamMemberRequest {
            user_id: carol_id.to_string(),
        },
    )
    .await
    .expect("carol in the team web");
    let of_carol = checks
        .allowed(
            "A8: carol is a member of the team web now",
            carol
                .create_document(&document(Some(WEB), None, "A8: by carol"))
                .await,
        )
        .expect("the document of carol");

    // A9. A document is not a card of the board of its team.
    let items = svc
        .board_items_all(&platform_board, &Default::default())
        .await;
    let items = items.expect("the items of the board of platform");
    let cards: Vec<String> = items
        .columns
        .iter()
        .flat_map(|column| {
            column
                .tasks
                .iter()
                .map(|task| task.short_code.clone())
                .chain(column.adrs.iter().map(|adr| adr.short_code.clone()))
                .chain(column.initiatives.iter().map(|i| i.short_code.clone()))
                .chain(column.strategies.iter().map(|s| s.short_code.clone()))
        })
        .collect();
    checks.same(
        "A9 REST: the items of the board have the task and no document",
        (sorted(cards), items.total),
        (vec![of_bob.short_code.clone()], 1),
    );
    let reply = svc_mcp
        .call("board_items", json!({"board": PLATFORM_BOARD}))
        .await;
    checks.check(
        "A9 MCP: board_items has the task and no document",
        !reply.0 && reply.1.contains(&of_bob.short_code) && !reply.1.contains(&a1.short_code),
        &reply.1,
    );
    let found = search_codes(
        &svc,
        SearchFilter {
            board_id: Some(platform_board.clone()),
            ..SearchFilter::default()
        },
    )
    .await
    .expect("search by board");
    checks.same(
        "A9: the search filter board_id gives the cards only",
        found,
        vec![of_bob.short_code.clone()],
    );
    let found = search_codes(
        &svc,
        SearchFilter {
            team: Some(WEB.into()),
            ..SearchFilter::default()
        },
    )
    .await
    .expect("search by team");
    checks.same(
        "A9: the search filter team gives the tasks and the documents of the team",
        found,
        sorted(vec![
            of_alice.short_code.clone(),
            of_carol.short_code.clone(),
        ]),
    );

    // =======================================================================
    // B. Who can edit a document of a team
    // =======================================================================
    // The team platform owns `owned`, which supports nothing. The admin
    // created it, so bob edits it as a member of platform only.
    let owned = document_by(&svc, Some(PLATFORM), None, "B: owned by platform").await;
    checks.allowed(
        "B1: a member of the owner team can edit",
        edit(&bob, &owned.short_code, "edited by bob").await,
    );
    checks.allowed(
        "B2: an organization admin can edit",
        edit(&svc, &owned.short_code, "edited by svc").await,
    );
    let refusal = checks.refused(
        "B3: a member of a different team cannot edit",
        edit(&alice, &owned.short_code, "taken by alice").await,
    );
    if let Some((_, details)) = refusal {
        checks.same(
            "B3: the refusal names the owner team",
            (
                details["required_capability"].as_str(),
                details["team_id"].as_str(),
            ),
            (Some("write_docs"), Some(platform_id.as_str())),
        );
    }
    checks.refused(
        "B3: carol, of the team web, cannot edit",
        edit(&carol, &owned.short_code, "taken by carol").await,
    );
    // The creator. carol leaves the team, and creation alone is left.
    svc.remove_team_member(&web_id, &carol_id.to_string())
        .await
        .expect("carol leaves the team");
    checks.allowed(
        "B4: the creator can edit, and is in no team",
        edit(&carol, &of_carol.short_code, "edited by its creator").await,
    );
    checks.refused(
        "B4: carol creates no more document of that team",
        carol
            .create_document(&document(Some(WEB), None, "B4: by carol"))
            .await,
    );

    // The team that the document NAMES is the owner, and not the team of its
    // parent. `two` belongs to platform and supports the task of alice, which
    // is on the board of web.
    let two = document_by(
        &svc,
        Some(PLATFORM),
        Some(&of_alice.short_code),
        "B: of platform, supports web",
    )
    .await;
    checks.refused(
        "B5: a member of the team of the PARENT cannot edit",
        edit(&alice, &two.short_code, "taken by alice").await,
    );
    checks.allowed(
        "B5: a member of the owner team can edit",
        edit(&bob, &two.short_code, "edited by bob").await,
    );
    checks.same(
        "B5: the document has the content of bob",
        svc.get_document(&two.short_code)
            .await
            .expect("read")
            .content,
        "edited by bob".to_string(),
    );
    // =======================================================================
    // C. The last parent, and the owner that stays
    // =======================================================================
    // The last supports edge can go. alice can edit the parent and not the
    // document: the remove is for an editor of the document.
    let two_edge = edge_id(&mut conn, &of_alice.short_code, &two.short_code, "supports");
    let refusal = checks.refused(
        "C2 REST: an editor of the parent only cannot remove the edge",
        alice.delete_relationship(&two_edge).await,
    );
    if let Some((message, _)) = refusal {
        checks.check(
            "C2: the refusal names the owner team of the document",
            message.contains("You need membership of the team that owns the document."),
            &message,
        );
    }
    checks.allowed(
        "C2 REST: the last supports edge can go",
        bob.delete_relationship(&two_edge).await,
    );
    checks.same(
        "C2: the document supports nothing, and it has its owner",
        (
            parents_of(&mut conn, &two.short_code),
            stored_owner(&mut conn, &two.short_code),
        ),
        (0, PLATFORM.to_string()),
    );
    checks.refused(
        "C2: the owner does not change with the remove",
        edit(&alice, &two.short_code, "taken by alice").await,
    );
    checks.allowed(
        "C2: a member of the owner team can edit as before",
        edit(&bob, &two.short_code, "edited again by bob").await,
    );
    // The same by MCP, on the document of case A7 that has the two.
    let mcp_two = document_by(
        &bob,
        Some(PLATFORM),
        Some(&of_bob.short_code),
        "C2: MCP, owner and parent",
    )
    .await;
    let reply = bob_mcp
        .link(
            "unlink_items",
            &of_bob.short_code,
            &mcp_two.short_code,
            "supports",
        )
        .await;
    checks.mcp_text(
        "C2 MCP: the last supports edge can go",
        &reply,
        &format!(
            "Unlinked {} -[supports]-> {}.",
            of_bob.short_code, mcp_two.short_code
        ),
    );

    // A document always has one owner. The rule is for each principal, the
    // admin too, with a parent or with none.
    let with_parent = document_by(
        &svc,
        Some(PLATFORM),
        Some(&of_alice.short_code),
        "C3: owner and parent",
    )
    .await;
    let before = activity_count(&mut conn);
    for (body, fault) in [
        (json!({}), "names no owner"),
        (json!({"team": null}), "names no owner"),
        (
            json!({"team": "web", "organization": true}),
            "names two owners",
        ),
    ] {
        for document in [&two, &with_parent] {
            let (status, reply) = svc
                .raw_request(
                    Method::PATCH,
                    &format!("/api/documents/{}/owner", document.short_code),
                    Some(&body),
                )
                .await
                .expect("PATCH with no one owner");
            checks.check(
                "C3 REST: a document keeps one owner, and the refusal says what to send",
                status == 422
                    && reply["error"]["message"] == rest_owner_text(fault).as_str()
                    && reply["error"]["details"]["field"] == "team",
                format!("{status} {reply}"),
            );
        }
    }
    let (status, reply) = svc
        .raw_request(
            Method::PATCH,
            &format!("/api/documents/{}/owner", two.short_code),
            Some(&json!({"board": "web-delivery"})),
        )
        .await
        .expect("PATCH with a board");
    checks.check(
        "C3 REST: a board is refused, and the refusal names team",
        status == 422 && reply["error"]["details"]["did_you_mean"] == "team",
        format!("{status} {reply}"),
    );
    let (status, reply) = svc
        .raw_request(
            Method::PATCH,
            &format!("/api/documents/{}/board", two.short_code),
            Some(&json!({"board": "web-delivery"})),
        )
        .await
        .expect("PATCH of the old route");
    checks.check(
        "C3 REST: the route of the owner board is gone",
        status == 404,
        format!("{status} {reply}"),
    );
    let mcp_move_text =
        |fault: &str| owner_text("call", fault, "`to_team`", "`to_organization: true`");
    let reply = svc_mcp
        .call("move_item", json!({"short_code": two.short_code}))
        .await;
    checks.same(
        "C3 MCP: move_item with no owner is refused, and the refusal says what to send",
        reply,
        (
            true,
            format!(
                "VALIDATION: {}\ndetails: {{\"field\":\"to_team\"}}",
                mcp_move_text("names no owner")
            ),
        ),
    );
    let reply = svc_mcp
        .call(
            "move_item",
            json!({"short_code": two.short_code, "to_board": "web-delivery"}),
        )
        .await;
    checks.check(
        "C3 MCP: to_board is refused for a document, and the refusal names to_team",
        reply.0 && reply.1.starts_with("VALIDATION: ") && reply.1.contains("Send `to_team`"),
        &reply.1,
    );
    checks.same(
        "C3: the refusals wrote nothing",
        (
            stored_owner(&mut conn, &two.short_code),
            stored_owner(&mut conn, &with_parent.short_code),
            activity_count(&mut conn),
        ),
        (PLATFORM.to_string(), PLATFORM.to_string(), before),
    );

    // =======================================================================
    // D. The change of the owner
    // =======================================================================
    let moves = document_by(&svc, Some(PLATFORM), None, "D: it moves").await;
    let before = (
        stored_updated_at(&mut conn, &moves.short_code),
        activity_count(&mut conn),
    );
    let refusal = checks.refused(
        "D1 REST: bob is in the owner team, and not in the new one",
        bob.set_document_owner(&moves.short_code, &owner(WEB)).await,
    );
    if let Some((message, details)) = refusal {
        checks.same(
            "D1: the refusal names the team that bob is not in",
            message.as_str(),
            &*format!(
                "To change the owner of {}, you must be a member of the owner team now and of \
                 the new owner team. You are not a member of the team \"web\", the new owner. \
                 The creator of a document gets no right to change its owner. An organization \
                 admin can change it.",
                moves.short_code
            ),
        );
        checks.same(
            "D1: the details name the new team",
            details["team_id"].as_str(),
            Some(web_id.as_str()),
        );
    }
    let refusal = checks.refused(
        "D2 REST: alice is in the new team, and not in the owner team",
        alice
            .set_document_owner(&moves.short_code, &owner(WEB))
            .await,
    );
    if let Some((message, details)) = refusal {
        checks.check(
            "D2: the refusal names the owner now",
            message.contains("You are not a member of the team \"platform\", the owner now."),
            &message,
        );
        checks.same(
            "D2: the details name the owner now",
            details["team_id"].as_str(),
            Some(platform_id.as_str()),
        );
    }
    let reply = bob_mcp
        .call(
            "move_item",
            json!({"short_code": moves.short_code, "to_team": WEB}),
        )
        .await;
    checks.mcp_refused("D1 MCP: bob is not in the new team", "FORBIDDEN", &reply);
    // The organization: a member neither gives a document to it nor takes one.
    for (what, document, name) in [
        ("give a document to the organization", &moves, ORG),
        ("take a document of the organization", &of_org, PLATFORM),
    ] {
        checks.refused(
            &format!("D3: a member does not {what}"),
            bob.set_document_owner(&document.short_code, &owner(name))
                .await,
        );
    }
    // The creator gets no right to move. `of_carol` is of the team web, and
    // carol is in no team now.
    checks.refused(
        "D3: the creator of a document cannot change its owner",
        carol
            .set_document_owner(&of_carol.short_code, &owner(PLATFORM))
            .await,
    );
    checks.refused_with(
        "D4: a team that does not exist",
        404,
        "NOT_FOUND",
        svc.set_document_owner(&moves.short_code, &owner("no-such-team"))
            .await,
    );
    let (status, body) = svc
        .raw_request(
            Method::PATCH,
            &format!("/api/documents/{}/owner", moves.short_code),
            Some(&json!({"team": WEB, "column": "Todo"})),
        )
        .await
        .expect("PATCH with an unknown field");
    checks.check(
        "D4: a field that the route does not know is refused, and named",
        status == 422
            && body["error"]["code"] == "VALIDATION"
            && body["error"]["details"]["field"] == "column",
        format!("{status} {body}"),
    );
    checks.same(
        "D1-D4: the refusals wrote nothing",
        (
            stored_owner(&mut conn, &moves.short_code),
            stored_updated_at(&mut conn, &moves.short_code),
            activity_count(&mut conn),
        ),
        (PLATFORM.to_string(), before.0.clone(), before.1),
    );

    // As a member of the two teams, bob moves the document.
    svc.add_team_member(
        &web_id,
        &AddTeamMemberRequest {
            user_id: bob_id.to_string(),
        },
    )
    .await
    .expect("bob in the team web");
    checks.refused(
        "D5: before the move, alice cannot edit",
        edit(&alice, &moves.short_code, "taken by alice").await,
    );
    let moved = checks.allowed(
        "D5 REST: bob is a member of the two teams",
        bob.set_document_owner(&moves.short_code, &owner(WEB)).await,
    );
    if let Some(moved) = moved {
        checks.same(
            "D5: the response has the new team",
            moved.team_id,
            Some(web_id.clone()),
        );
        checks.same(
            "D5: the change of the owner is no new version, and the code stays",
            (moved.version, moved.short_code.as_str()),
            (moves.version, moves.short_code.as_str()),
        );
    }
    checks.same(
        "D5: the row has the new team",
        stored_owner(&mut conn, &moves.short_code),
        WEB.to_string(),
    );
    checks.allowed(
        "D5: after the move, a member of the new team can edit",
        edit(&alice, &moves.short_code, "edited by alice").await,
    );
    let log = activity_of(&svc, &moves.id).await;
    checks.check(
        "D5: the activity log has an entry with the action update",
        log.contains(&("update".to_string(), "owner:platform->web".to_string())),
        format!("{log:?}"),
    );
    // The owner that the document has: a success that writes nothing.
    let before = (
        stored_updated_at(&mut conn, &moves.short_code),
        activity_count(&mut conn),
    );
    checks.allowed(
        "D6 REST: the owner that the document has is a success",
        bob.set_document_owner(&moves.short_code, &owner(WEB)).await,
    );
    let reply = bob_mcp
        .call(
            "move_item",
            json!({"short_code": moves.short_code, "to_team": WEB}),
        )
        .await;
    checks.mcp_text(
        "D6 MCP: the owner that the document has",
        &reply,
        &format!(
            "No change to {}: its owner is team web already.",
            moves.short_code
        ),
    );
    checks.same(
        "D6: the two calls wrote nothing",
        (
            stored_updated_at(&mut conn, &moves.short_code),
            activity_count(&mut conn),
        ),
        before,
    );
    let reply = bob_mcp
        .call(
            "move_item",
            json!({"short_code": moves.short_code, "to_team": PLATFORM}),
        )
        .await;
    checks.mcp_text(
        "D7 MCP: bob moves the document back",
        &reply,
        &format!(
            "Moved {}: owner team web -> team platform.",
            moves.short_code
        ),
    );
    svc.remove_team_member(&web_id, &bob_id.to_string())
        .await
        .expect("bob leaves the team web");
    // An admin gives a document to the organization, and back.
    let reply = svc_mcp
        .call(
            "move_item",
            json!({"short_code": moves.short_code, "to_organization": true}),
        )
        .await;
    checks.mcp_text(
        "D8 MCP: an admin gives the document to the organization",
        &reply,
        &format!(
            "Moved {}: owner team platform -> the organization.",
            moves.short_code
        ),
    );
    checks.refused(
        "D8: a member of the team of before cannot edit now",
        edit(&bob, &moves.short_code, "taken by bob").await,
    );
    checks.allowed(
        "D8 REST: an admin gives it back",
        svc.set_document_owner(&moves.short_code, &owner(PLATFORM))
            .await,
    );
    // A task needs `to_board`, and an initiative does not move.
    let reply = bob_mcp
        .call("move_item", json!({"short_code": of_bob.short_code}))
        .await;
    checks.check(
        "D9 MCP: a task must have to_board",
        reply.0
            && reply
                .1
                .starts_with("VALIDATION: The call has no `to_board`."),
        &reply.1,
    );
    let reply = bob_mcp
        .call(
            "move_item",
            json!({"short_code": of_bob.short_code, "to_team": WEB}),
        )
        .await;
    checks.check(
        "D9 MCP: a task takes no to_team, and the refusal names to_board",
        reply.0 && reply.1.starts_with("VALIDATION: ") && reply.1.contains("Send `to_board`"),
        &reply.1,
    );

    // =======================================================================
    // E. The relationship `impacts`
    // =======================================================================
    let vision = document_by(&svc, Some(PLATFORM), None, "E: the vision of fidius").await;
    let before = (impact_count(&mut conn), activity_count(&mut conn));
    let refusal = checks.refused(
        "E1 REST: alice cannot edit the document, so she writes no link",
        alice
            .add_impact(EntityKind::Document, &vision.short_code, "hlin")
            .await,
    );
    if let Some((message, details)) = refusal {
        checks.same(
            "E1: the refusal says why",
            message.as_str(),
            &*format!(
                "To change an impacts link of {code}, you must be able to edit {code}. You \
                 need membership of the team that owns {code}. The creator of {code} and an \
                 organization admin can also change it. You need no right on the repository.",
                code = vision.short_code
            ),
        );
        checks.same(
            "E1: the details name the right and the owner team",
            (
                details["required_capability"].as_str(),
                details["team_id"].as_str(),
            ),
            (Some("write_docs"), Some(platform_id.as_str())),
        );
    }
    let reply = alice_mcp
        .link("link_items", &vision.short_code, "hlin", "impacts")
        .await;
    checks.mcp_refused("E1 MCP: alice writes no link", "FORBIDDEN", &reply);
    // The refusal of a principal who cannot edit is the same for a
    // repository that does not exist: she learns nothing about it.
    checks.refused(
        "E1: the refusal comes before the repository is read",
        alice
            .add_impact(EntityKind::Document, &vision.short_code, "no-such-repo")
            .await,
    );
    checks.same(
        "E1: the refusals wrote nothing",
        (impact_count(&mut conn), activity_count(&mut conn)),
        before,
    );

    let linked = checks.allowed(
        "E2 REST: bob can edit the document, so he writes the link",
        bob.add_impact(EntityKind::Document, &vision.short_code, "fidius")
            .await,
    );
    if let Some(linked) = linked {
        checks.same(
            "E2: the response is the relationship impacts to the repository",
            (
                linked.relationship.as_str(),
                linked.target_kind.as_str(),
                linked.repository.slug.as_str(),
                linked.repository.repo_full_name.as_str(),
                linked.repository.archived_at,
            ),
            ("impacts", "repository", "fidius", "acme/fidius", None),
        );
    }
    checks.same(
        "E2: the link is stored",
        impacts_between(&mut conn, &vision.short_code, "fidius"),
        1,
    );
    // No right on the repository is needed: `hlin` is of the team web,
    // and bob is not in it.
    let reply = bob_mcp
        .link("link_items", &vision.short_code, "hlin", "impacts")
        .await;
    checks.mcp_text(
        "E2 MCP: bob links the document to a repository of a different team",
        &reply,
        &format!("Linked {} -[impacts]-> repository hlin.", vision.short_code),
    );
    let log = activity_of(&svc, &vision.id).await;
    checks.check(
        "E2: the activity log has the two links, with the action relationship_add",
        [("fidius"), ("hlin")].iter().all(|slug| {
            log.contains(&(
                "relationship_add".to_string(),
                format!(
                    "relationship:impacts:{}->repository:{slug}",
                    vision.short_code
                ),
            ))
        }),
        format!("{log:?}"),
    );

    // The items of case E5, before the count of case E3.
    let strategy = svc
        .create_strategy(&CreateStrategyRequest {
            board_id: strategy_board.clone(),
            column_id: None,
            title: "E: a strategy".into(),
            content: String::new(),
        })
        .await
        .expect("strategy");
    let initiative = svc
        .create_initiative(&CreateInitiativeRequest {
            board_id: initiative_board.clone(),
            column_id: None,
            title: "E: an initiative".into(),
            content: String::new(),
            complexity: None,
            bucket_type: None,
            parent: None,
        })
        .await
        .expect("initiative");
    let before = (impact_count(&mut conn), activity_count(&mut conn));
    let refusal = checks.refused_with(
        "E3 REST: the link that is there",
        422,
        "ALREADY_LINKED",
        bob.add_impact(EntityKind::Document, &vision.short_code, "fidius")
            .await,
    );
    if let Some((message, _)) = refusal {
        checks.same(
            "E3: the text of the refusal",
            message,
            format!(
                "{} impacts the repository \"fidius\" already.",
                vision.short_code
            ),
        );
    }
    let reply = bob_mcp
        .link("link_items", &vision.short_code, "fidius", "impacts")
        .await;
    checks.mcp_refused("E3 MCP: the link that is there", "ALREADY_LINKED", &reply);
    checks.refused_with(
        "E4 REST: a repository that does not exist",
        422,
        "VALIDATION",
        bob.add_impact(EntityKind::Document, &vision.short_code, "no-such-repo")
            .await,
    );
    let reply = bob_mcp
        .link("link_items", &vision.short_code, "no-such-repo", "impacts")
        .await;
    checks.same(
        "E4 MCP: a repository that does not exist",
        reply,
        (
            true,
            "VALIDATION: No live repository has the slug \"no-such-repo\".\ndetails: \
             {\"field\":\"repository\"}"
                .to_string(),
        ),
    );

    // A task does not impact a repository: it links to one.
    let refusal = checks.refused_with(
        "E5 REST: a task as the subject",
        422,
        "RELATIONSHIP_RULE",
        bob.add_impact(EntityKind::Task, &of_bob.short_code, "hlin")
            .await,
    );
    if let Some((message, details)) = refusal {
        checks.same(
            "E5: the refusal says how to link a task",
            message.as_str(),
            &*format!(
                "{code} is a task. Only a document or an ADR can impact a repository. A task \
                 links to a repository. To link {code} to a repository, use PUT \
                 /api/tasks/{code}/repository.",
                code = of_bob.short_code
            ),
        );
        checks.same(
            "E5: the details name the types that can",
            details["allowed_source_types"].clone(),
            json!(["document", "adr"]),
        );
    }
    let reply = bob_mcp
        .link("link_items", &of_bob.short_code, "hlin", "impacts")
        .await;
    checks.check(
        "E5 MCP: a task as the subject, and the refusal names set_repository",
        reply.0
            && reply.1.starts_with(&format!(
                "RELATIONSHIP_RULE: {code} is a task. Only a document or an ADR can impact a \
                 repository. A task links to a repository. To link {code} to a repository, \
                 use the tool set_repository.",
                code = of_bob.short_code
            )),
        &reply.1,
    );
    for (kind, code) in [
        (EntityKind::Strategy, &strategy.short_code),
        (EntityKind::Initiative, &initiative.short_code),
    ] {
        checks.refused_with(
            &format!("E5 REST: {code} as the subject"),
            422,
            "RELATIONSHIP_RULE",
            svc.add_impact(kind, code, "hlin").await,
        );
    }
    checks.same(
        "E3-E5: the refusals wrote nothing",
        (impact_count(&mut conn), activity_count(&mut conn)),
        before,
    );

    // An ADR is a subject.
    let adr = adr_by(&svc, &adr_board, "E: plugins are dynamic libraries").await;
    let linked = checks.allowed(
        "E6 REST: an ADR impacts a repository",
        svc.add_impact(EntityKind::Adr, &adr.short_code, "fidius")
            .await,
    );
    checks.check(
        "E6: the link of the ADR is stored",
        linked.is_some() && impacts_between(&mut conn, &adr.short_code, "fidius") == 1,
        "no link",
    );
    checks.refused(
        "E6: bob cannot edit the ADR, so he writes no link",
        bob.add_impact(EntityKind::Adr, &adr.short_code, "hlin")
            .await,
    );
    let read = svc.get_adr(&adr.short_code).await.expect("read the ADR");
    checks.same(
        "E6: the ADR shows the repository that it impacts",
        read.impacts
            .iter()
            .map(|impact| impact.repository.slug.clone())
            .collect::<Vec<_>>(),
        vec!["fidius".to_string()],
    );

    // THE LINK GIVES NO RIGHT. alice is a member of the team that owns
    // `hlin`, and the vision impacts `hlin`.
    checks.refused(
        "E7: a member of the owner team of the repository cannot edit the document",
        edit(&alice, &vision.short_code, "taken by alice").await,
    );
    checks.refused(
        "E7: and she cannot remove the link to her repository",
        alice
            .remove_impact(EntityKind::Document, &vision.short_code, "hlin")
            .await,
    );
    checks.refused(
        "E7: and she cannot archive the document",
        alice.delete_document(&vision.short_code).await,
    );
    checks.same(
        "E7: the document has the content of before, and the two links",
        (
            svc.get_document(&vision.short_code)
                .await
                .expect("read")
                .content,
            impacts_between(&mut conn, &vision.short_code, "hlin"),
            impacts_between(&mut conn, &vision.short_code, "fidius"),
        ),
        ("original content".to_string(), 1, 1),
    );

    // The remove.
    let removed = checks.allowed(
        "E8 REST: bob removes the link",
        bob.remove_impact(EntityKind::Document, &vision.short_code, "hlin")
            .await,
    );
    if let Some(removed) = removed {
        checks.same(
            "E8: the response names the item and the repository",
            (removed.short_code, removed.repository),
            (vision.short_code.clone(), "hlin".to_string()),
        );
    }
    checks.same(
        "E8: the link is not stored",
        impacts_between(&mut conn, &vision.short_code, "hlin"),
        0,
    );
    let log = activity_of(&svc, &vision.id).await;
    checks.check(
        "E8: the activity log has the remove, with the action relationship_remove",
        log.contains(&(
            "relationship_remove".to_string(),
            format!(
                "relationship:impacts:{}->repository:hlin",
                vision.short_code
            ),
        )),
        format!("{log:?}"),
    );
    let before = activity_count(&mut conn);
    let refusal = checks.refused_with(
        "E9 REST: the remove of a link that is not there",
        404,
        "NOT_FOUND",
        bob.remove_impact(EntityKind::Document, &vision.short_code, "hlin")
            .await,
    );
    if let Some((message, _)) = refusal {
        checks.same(
            "E9: the text of the refusal",
            message,
            format!(
                "{} does not impact the repository \"hlin\".",
                vision.short_code
            ),
        );
    }
    let reply = bob_mcp
        .link("unlink_items", &vision.short_code, "hlin", "impacts")
        .await;
    checks.mcp_refused("E9 MCP: the link that is not there", "NOT_FOUND", &reply);
    checks.same(
        "E9: the refusals wrote nothing",
        activity_count(&mut conn),
        before,
    );

    // An archived repository. The link stays, the read marks it, and the
    // link can be removed. A new link to it is refused.
    checks.allowed(
        "E10: the document impacts the repository old-lib",
        bob.add_impact(EntityKind::Document, &vision.short_code, "old-lib")
            .await,
    );
    checks.allowed(
        "E10: the delete of a repository does not look at the impacts links",
        svc.delete_repository("old-lib").await,
    );
    checks.same(
        "E10: the link to the archived repository stays",
        impacts_between(&mut conn, &vision.short_code, "old-lib"),
        1,
    );
    let read = svc.get_document(&vision.short_code).await.expect("read");
    let shown: Vec<(String, bool)> = read
        .impacts
        .iter()
        .map(|impact| {
            (
                impact.repository.slug.clone(),
                impact.repository.archived_at.is_some(),
            )
        })
        .collect();
    checks.same(
        "E10: the document shows the two links, and marks the archived repository",
        shown,
        vec![("fidius".to_string(), false), ("old-lib".to_string(), true)],
    );
    checks.allowed(
        "E10: the archived repository does not stop an edit of the document",
        edit(&bob, &vision.short_code, "the vision, edited").await,
    );
    let other = document_by(&svc, Some(PLATFORM), None, "E10: a different one").await;
    checks.refused_with(
        "E10 REST: a new link to an archived repository",
        422,
        "VALIDATION",
        svc.add_impact(EntityKind::Document, &other.short_code, "old-lib")
            .await,
    );
    let reply = bob_mcp
        .link("unlink_items", &vision.short_code, "old-lib", "impacts")
        .await;
    checks.mcp_text(
        "E10 MCP: the link to an archived repository can be removed",
        &reply,
        &format!(
            "Unlinked {} -[impacts]-> repository old-lib.",
            vision.short_code
        ),
    );

    // The five relationships of an edge between two items are as before,
    // and an unknown one names `impacts` too.
    let reply = bob_mcp
        .link("link_items", &vision.short_code, "fidius", "is_about")
        .await;
    checks.same(
        "E11 MCP: a relationship that does not exist",
        reply,
        (
            true,
            "VALIDATION: The value \"is_about\" is not a value of relationship. The values \
             are: parent, supports, informs, supersedes, amends, blocks, impacts, external.\n\
             details: {\"allowed\":[\"parent\",\"supports\",\"informs\",\"supersedes\",\
             \"amends\",\"blocks\",\"impacts\",\"external\"],\"field\":\"relationship\"}"
                .to_string(),
        ),
    );
    let result = svc
        .create_relationship(&CreateRelationshipRequest {
            source_short_code: vision.short_code.clone(),
            target_short_code: of_bob.short_code.clone(),
            relationship: "impacts".into(),
        })
        .await;
    checks.check(
        "E11 REST: POST /api/relationships does not take impacts",
        matches!(result, Err(Error::Validation { status: 422, .. })),
        format!("{result:?}"),
    );

    // =======================================================================
    // F. The reads and the filters
    // =======================================================================
    // A vision from the template "Product Vision": the template gives
    // the document type.
    let template: Option<String> = svc
        .list_templates(Pagination {
            limit: Some(200),
            offset: None,
        })
        .await
        .expect("templates")
        .items
        .into_iter()
        .find(|template| template.name == "Product Vision")
        .map(|template| template.id);
    checks.check(
        "F1: a new tenant has the template Product Vision",
        template.is_some(),
        "no template",
    );
    let from_template = svc
        .create_document(&CreateDocumentRequest {
            title: "F: the vision of hlin".into(),
            team: Some(WEB.into()),
            organization: false,
            content: None,
            template_id: template,
            parent_short_code: None,
        })
        .await
        .expect("a document from the template");
    checks.check(
        "F1: the template gives the sections of a product vision",
        // KAIROS-T-0790: the template has guidance and no title.
        [
            "## Purpose",
            "## Product/Solution Overview",
            "## Current State",
            "## Future State",
            "## Success Criteria",
            "## Principles",
            "## Constraints",
        ]
        .iter()
        .all(|heading| from_template.content.contains(heading)),
        &from_template.content,
    );
    svc.add_impact(EntityKind::Document, &from_template.short_code, "hlin")
        .await
        .expect("the vision of hlin impacts hlin");
    svc.set_document_lifecycle(&from_template.short_code, "published")
        .await
        .expect("publishing");
    // An archived document that impacts `hlin`.
    let put_away = document_by(&svc, Some(WEB), None, "F: put away").await;
    svc.add_impact(EntityKind::Document, &put_away.short_code, "hlin")
        .await
        .expect("impacts");
    svc.delete_document(&put_away.short_code)
        .await
        .expect("archive");
    checks.same(
        "F2: the archive of a document removes no link",
        impacts_between(&mut conn, &put_away.short_code, "hlin"),
        1,
    );
    let hlin_adr = adr_by(&svc, &adr_board, "F: hlin has no plugin").await;
    svc.add_impact(EntityKind::Adr, &hlin_adr.short_code, "hlin")
        .await
        .expect("impacts");
    let hlin_task = task_by(&alice, &web_board, "F: a task in hlin", Some("hlin")).await;

    let detail = alice.get_repository("hlin").await.expect("the repository");
    checks.same(
        "F3 REST: the repository shows its documents and its ADRs",
        serde_json::to_value(&detail.impacted_by).expect("json"),
        json!([
            {
                "short_code": from_template.short_code,
                "title": "F: the vision of hlin",
                "entity_type": "document",
                "document_type": "vision",
                "lifecycle": "published",
                "column": null,
            },
            {
                "short_code": hlin_adr.short_code,
                "title": "F: hlin has no plugin",
                "entity_type": "adr",
                "document_type": null,
                "lifecycle": null,
                "column": "Draft",
            },
        ]),
    );
    let detail = alice
        .get_repository_with_archived("hlin")
        .await
        .expect("the repository, with archived items");
    let shown: Vec<(String, bool)> = detail
        .impacted_by
        .iter()
        .map(|item| (item.short_code.clone(), item.archived_at.is_some()))
        .collect();
    checks.same(
        "F3 REST: include_deleted adds the archived document, marked",
        shown,
        vec![
            (from_template.short_code.clone(), false),
            (put_away.short_code.clone(), true),
            (hlin_adr.short_code.clone(), false),
        ],
    );
    let (status, body) = alice
        .raw_request(Method::GET, "/api/repositories/hlin?archived=true", None)
        .await
        .expect("an unknown parameter");
    checks.check(
        "F3 REST: a parameter that the route does not know is refused, and named",
        status == 400 && body["error"]["details"]["parameter"] == "archived",
        format!("{status} {body}"),
    );
    let reply = alice_mcp
        .call("get_repository", json!({"repository": "hlin"}))
        .await;
    checks.check(
        "F3 MCP: get_repository shows the documents and the ADRs",
        !reply.0
            && reply.1.contains(&format!(
                "\n## Documents and ADRs that impact this repository\n\
                 - {} — F: the vision of hlin · document (vision) · lifecycle: published\n\
                 - {} — F: hlin has no plugin · adr · column: Draft\n",
                from_template.short_code, hlin_adr.short_code
            ))
            && !reply.1.contains(&put_away.short_code),
        &reply.1,
    );
    let reply = alice_mcp
        .call(
            "get_repository",
            json!({"repository": "hlin", "include_deleted": true}),
        )
        .await;
    checks.check(
        "F3 MCP: include_deleted adds the archived document, marked",
        !reply.0
            && reply.1.contains(&format!(
                "- {} — F: put away · document · lifecycle: draft [archived]\n",
                put_away.short_code
            )),
        &reply.1,
    );
    let reply = alice_mcp
        .call("get_repository", json!({"repository": "old-lib"}))
        .await;
    checks.mcp_refused("F3 MCP: an archived repository", "NOT_FOUND", &reply);

    let reply = alice_mcp
        .call("get_item", json!({"short_code": from_template.short_code}))
        .await;
    checks.check(
        "F4 MCP: get_item shows the owner and the impacts",
        !reply.0
            && reply.1.contains("\n- owner: team web\n")
            && reply
                .1
                .contains("\n- impacts: repository hlin (github acme/hlin)\n")
            && !reply.1.contains("column:"),
        &reply.1,
    );
    let impacts = alice
        .item_impacts(EntityKind::Document, &put_away.short_code)
        .await;
    checks.check(
        "F4 REST: the impacts of an archived document can be read",
        impacts.as_ref().is_ok_and(|response| {
            response.impacts.len() == 1 && response.impacts[0].repository.slug == "hlin"
        }),
        format!("{impacts:?}"),
    );
    checks.refused_with(
        "F4 REST: the impacts of a task",
        422,
        "RELATIONSHIP_RULE",
        alice
            .item_impacts(EntityKind::Task, &hlin_task.short_code)
            .await,
    );

    // The lists.
    let listed = alice
        .list_documents(ImpactListQuery::of_repository("hlin"))
        .await
        .expect("the documents of hlin");
    checks.same(
        "F5 REST: the list of documents by repository, live rows only",
        (
            listed
                .items
                .iter()
                .map(|document| document.short_code.clone())
                .collect::<Vec<_>>(),
            listed.total,
        ),
        (vec![from_template.short_code.clone()], 1),
    );
    checks.same(
        "F5 REST: a document of a list has its owner and its impacts",
        listed
            .items
            .first()
            .map(|document| (document.team_id.clone(), document.impacts.len())),
        Some((Some(web_id.clone()), 1)),
    );
    let listed = alice
        .list_documents(ImpactListQuery {
            include_deleted: true,
            repository: Some("hlin".into()),
            ..ImpactListQuery::default()
        })
        .await
        .expect("the documents of hlin, with archived rows");
    checks.same(
        "F5 REST: include_deleted adds the archived document",
        sorted(
            listed
                .items
                .iter()
                .map(|document| document.short_code.clone())
                .collect(),
        ),
        sorted(vec![
            from_template.short_code.clone(),
            put_away.short_code.clone(),
        ]),
    );
    let listed = alice
        .list_adrs(ImpactListQuery::of_repository("hlin"))
        .await
        .expect("the ADRs of hlin");
    checks.same(
        "F5 REST: the list of ADRs by repository",
        (
            listed
                .items
                .iter()
                .map(|adr| adr.short_code.clone())
                .collect::<Vec<_>>(),
            listed.total,
        ),
        (vec![hlin_adr.short_code.clone()], 1),
    );
    checks.refused_with(
        "F5 REST: a repository that does not exist",
        422,
        "VALIDATION",
        alice
            .list_documents(ImpactListQuery::of_repository("no-such-repo"))
            .await,
    );
    let all = alice
        .list_documents(Pagination::default())
        .await
        .expect("each document");
    checks.check(
        "F5 REST: with no filter, the list has each live document",
        all.total > 10
            && all
                .items
                .iter()
                .all(|document| document.archived_at.is_none()),
        format!("total {}", all.total),
    );
    let (status, body) = alice
        .raw_request(Method::GET, "/api/strategies?repository=hlin", None)
        .await
        .expect("an unknown parameter");
    checks.check(
        "F5 REST: the list of strategies does not take the filter",
        status == 400 && body["error"]["details"]["parameter"] == "repository",
        format!("{status} {body}"),
    );

    // The search.
    let by_repository = |include_deleted: bool| SearchFilter {
        repository: Some("hlin".into()),
        include_deleted,
        ..SearchFilter::default()
    };
    checks.same(
        "F6: the search by repository gives the tasks, the documents and the ADRs",
        search_codes(&alice, by_repository(false))
            .await
            .expect("search"),
        sorted(vec![
            from_template.short_code.clone(),
            hlin_adr.short_code.clone(),
            hlin_task.short_code.clone(),
        ]),
    );
    checks.same(
        "F6: include_deleted adds the archived document",
        search_codes(&alice, by_repository(true))
            .await
            .expect("search"),
        sorted(vec![
            from_template.short_code.clone(),
            put_away.short_code.clone(),
            hlin_adr.short_code.clone(),
            hlin_task.short_code.clone(),
        ]),
    );
    checks.same(
        "F6: with entity_type, the search gives that type",
        search_codes(
            &alice,
            SearchFilter {
                entity_type: Some(vec!["document".into()]),
                ..by_repository(false)
            },
        )
        .await
        .expect("search"),
        vec![from_template.short_code.clone()],
    );
    checks.same(
        "F6: with task_type, only tasks match",
        search_codes(
            &alice,
            SearchFilter {
                task_type: Some(vec!["task".into()]),
                ..by_repository(false)
            },
        )
        .await
        .expect("search"),
        vec![hlin_task.short_code.clone()],
    );
    checks.same(
        "F6: the search by the repository fidius",
        search_codes(
            &alice,
            SearchFilter {
                repository: Some("fidius".into()),
                ..SearchFilter::default()
            },
        )
        .await
        .expect("search"),
        sorted(vec![
            vision.short_code.clone(),
            adr.short_code.clone(),
            of_bob.short_code.clone(),
        ]),
    );
    let reply = alice_mcp
        .call("search", json!({"filter": {"repository": "hlin"}}))
        .await;
    checks.check(
        "F6 MCP: search by repository gives the three types",
        !reply.0
            && [
                &from_template.short_code,
                &hlin_adr.short_code,
                &hlin_task.short_code,
            ]
            .iter()
            .all(|code| reply.1.contains(code.as_str()))
            && !reply.1.contains(&put_away.short_code),
        &reply.1,
    );

    // The restore brings the document back with its links.
    svc.restore_document(&put_away.short_code)
        .await
        .expect("restore");
    let restored = svc.get_document(&put_away.short_code).await.expect("read");
    checks.same(
        "F7: the restored document has its owner and its link",
        (
            restored.archived_at,
            restored.team_id,
            restored
                .impacts
                .iter()
                .map(|impact| impact.repository.slug.clone())
                .collect::<Vec<_>>(),
        ),
        (None, Some(web_id.clone()), vec!["hlin".to_string()]),
    );

    // =======================================================================
    // G. The archive of a work item, and the delete of a team
    // =======================================================================
    // The cascade of an archive follows `parent` edges, and a document
    // has none. So the archive of an item takes no document.
    let doomed = task_by(&bob, &platform_board, "G: it goes to the archive", None).await;
    let with_board = document_by(
        &bob,
        Some(PLATFORM),
        Some(&doomed.short_code),
        "G: of the team of the item",
    )
    .await;
    let on_web = document_by(
        &svc,
        Some(WEB),
        Some(&doomed.short_code),
        "G: of the team web",
    )
    .await;
    let preview = bob
        .cascade_preview(EntityKind::Task, &doomed.short_code)
        .await
        .expect("preview");
    checks.same(
        "G1: the preview of the archive names no document",
        preview.cascaded_short_codes,
        Vec::<String>::new(),
    );
    let outcome = bob.delete_task(&doomed.short_code).await.expect("archive");
    checks.same(
        "G1: the archive of the item takes no document",
        outcome.cascade_count,
        0,
    );
    for (document, what, editor) in [
        (&with_board, "has the team of the item", &bob),
        (&on_web, "has a different team", &alice),
    ] {
        let read = svc.get_document(&document.short_code).await.expect("read");
        checks.same(
            &format!("G1: the document that {what} is live, with its edge"),
            (
                read.archived_at,
                parents_of(&mut conn, &document.short_code),
            ),
            (None, 1),
        );
        checks.allowed(
            &format!("G1: a member of its owner team can edit the document that {what}"),
            edit(editor, &document.short_code, "edited after the archive").await,
        );
    }

    // A team that owns a live document or ADR is not deleted. The team
    // `papers` has no card on its boards.
    let papers = svc
        .create_team(&CreateTeamRequest {
            name: "Papers".into(),
            slug: "papers".into(),
            code_prefix: "PAPERS".into(),
            team_type: None,
        })
        .await
        .expect("team");
    let kept = document_by(&svc, Some("papers"), None, "G2: of papers").await;
    let refusal = checks.refused_with(
        "G2: the delete of a team that owns a live document",
        422,
        "TEAM_OWNS_DOCS",
        svc.delete_team(&papers.id).await,
    );
    if let Some((message, details)) = refusal {
        checks.same(
            "G2: the refusal names the document and says what to do",
            message,
            format!(
                "The team \"Papers\" owns 1 live document or ADR: [{}]. Archive each one, or \
                 give a document to a different owner (PATCH /api/documents/{{code}}/owner). \
                 Then delete the team.",
                kept.short_code
            ),
        );
        checks.same(
            "G2: the details count and name them",
            (details["item_count"].clone(), details["items"].clone()),
            (json!(1), json!([kept.short_code])),
        );
    }
    svc.delete_document(&kept.short_code)
        .await
        .expect("archive");
    checks.allowed(
        "G2: with no live document, the delete passes",
        svc.delete_team(&papers.id).await,
    );
    let blocked = svc.restore_document(&kept.short_code).await;
    checks.check(
        "G2: a document whose team is deleted does not come back",
        blocked
            .as_ref()
            .is_err_and(|e| e.to_string().contains("its owner team (deleted)")),
        format!("{blocked:?}"),
    );
    // A board is not the owner of a document: a board with no card goes.
    svc.delete_initiative(&initiative.short_code)
        .await
        .expect("archiving the one card of the initiative board");
    checks.allowed(
        "G3: the delete of a board does not look at documents",
        svc.delete_board(&initiative_board).await,
    );

    // =======================================================================
    // H. The schemas of the tools
    // =======================================================================
    let listed = svc_mcp.rpc("tools/list", json!({})).await;
    let tools = listed["tools"].as_array().cloned().unwrap_or_default();
    // KAIROS-T-0332 added rebuild_code_index. KAIROS-T-0359 added
    // hand_off_item and release_item, and KAIROS-T-0362 added cancel_item
    // and purge_task, and KAIROS-T-0363 added archive_completed.
    // KAIROS-T-0385 added the 3 tools of the dispatch rules. KAIROS-T-0434
    // added the 5 tools of the team page. KAIROS-T-0489 added my_work.
    // KAIROS-T-0555 added set_lifecycle. KAIROS-T-0556 added list_members.
    // KAIROS-T-0572 added set_parent. KAIROS-T-0558 added the 3 tools of
    // the webhook targets. set_complexity is one more. KAIROS-T-0737 added
    // send_notice. KAIROS-T-0848 added check_text.
    checks.same("H1: the number of tools", tools.len(), 85);
    let schema_of = |name: &str| -> Value {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .map(|tool| tool["inputSchema"].clone())
            .unwrap_or(Value::Null)
    };
    for name in [
        "create_item",
        "move_item",
        "link_items",
        "unlink_items",
        "get_repository",
        "get_item",
        "search",
    ] {
        checks.same(
            &format!("H1: {name} refuses an argument that it does not know"),
            schema_of(name)["additionalProperties"].clone(),
            json!(false),
        );
    }
    // KAIROS-T-0776: `short_code` or `short_codes`; the tool says which is
    // missing, so the schema requires neither.
    checks.same(
        "H1: move_item requires no argument in the schema",
        schema_of("move_item")["required"].clone(),
        Value::Null,
    );
    checks.check(
        "H1: move_item has short_code and short_codes",
        schema_of("move_item")["properties"]["short_code"].is_object()
            && schema_of("move_item")["properties"]["short_codes"].is_object(),
        schema_of("move_item"),
    );
    checks.same(
        "H1: link_items must have the three arguments of before",
        schema_of("link_items")["required"].clone(),
        json!(["source", "target", "relationship"]),
    );
    checks.check(
        "H1: get_repository has include_deleted",
        schema_of("get_repository")["properties"]["include_deleted"].is_object(),
        schema_of("get_repository"),
    );
    checks.check(
        "H1: the description of board in create_item says that a document has none",
        schema_of("create_item")["properties"]["board"]["description"]
            .as_str()
            .is_some_and(|text| text.contains("a document has no board")),
        schema_of("create_item")["properties"]["board"].clone(),
    );
    let reply = bob_mcp
        .call(
            "move_item",
            json!({"short_code": moves.short_code, "to_team": WEB, "column": "Todo"}),
        )
        .await;
    checks.same(
        "H2: move_item refuses an argument that it does not know",
        reply,
        (
            true,
            "VALIDATION: The call has the argument \"column\". This tool does not accept \
             that argument. The arguments of this tool are: short_code, short_codes, to_board, \
             to_team, to_organization, rename, request_key.\n\
             details: {\"allowed\":[\"short_code\",\"short_codes\",\"to_board\",\"to_team\",\
             \"to_organization\",\"rename\",\"request_key\"],\
             \"field\":\"column\"}"
                .to_string(),
        ),
    );
    let reply = bob_mcp
        .call(
            "link_items",
            json!({"source": vision.short_code, "target": "hlin", "relationship": "impacts",
                   "repository": "hlin"}),
        )
        .await;
    checks.check(
        "H2: link_items refuses an argument that it does not know",
        reply.0
            && reply
                .1
                .starts_with("VALIDATION: The call has the argument \"repository\"."),
        &reply.1,
    );
    checks.same(
        "H2: the refused calls wrote nothing",
        (
            stored_owner(&mut conn, &moves.short_code),
            impacts_between(&mut conn, &vision.short_code, "hlin"),
        ),
        (PLATFORM.to_string(), 0),
    );

    // ======================================================================
    // J. Dictionaries (KAIROS-T-0733, KAIROS-A-0079): one dictionary for the
    // organization, which owns it; none for a team.
    // ======================================================================
    let templates = bob
        .list_templates(Pagination::default())
        .await
        .expect("listing templates");
    let dictionary_template = templates
        .items
        .iter()
        .find(|t| t.slug == "dictionary")
        .map(|t| t.id.clone());
    checks.check(
        "J1: a tenant has the system template dictionary",
        dictionary_template.is_some(),
        "no template with the slug dictionary",
    );
    if let Some(template) = dictionary_template {
        let body = |owner: &str, title: &str| CreateDocumentRequest {
            content: None,
            template_id: Some(template.clone()),
            ..document(Some(owner), None, title)
        };
        if let Some((message, details)) = checks.refused_with(
            "J2: a dictionary of a team is refused",
            422,
            "DICTIONARY_OF_TEAM",
            bob.create_document(&body(PLATFORM, "J2: team dictionary"))
                .await,
        ) {
            checks.check(
                "J2: the refusal names the team, and says what to send",
                message.contains("Send organization: true")
                    && details["team"] == json!(PLATFORM)
                    && details["field"] == json!("team"),
                format!("{message} {details}"),
            );
        }
        let reply = bob_mcp
            .call(
                "create_item",
                json!({"item_type": "document", "title": "J3: MCP team dictionary",
                       "team": PLATFORM, "template": "dictionary"}),
            )
            .await;
        checks.mcp_refused(
            "J3: create_item refuses a dictionary of a team",
            "DICTIONARY_OF_TEAM",
            &reply,
        );
        checks.check(
            "J3: the MCP refusal names the organization",
            reply
                .1
                .contains("Only the organization can own a dictionary"),
            &reply.1,
        );
        checks.same(
            "J4: with no dictionary, GET /api/org/dictionary gives no code and no term",
            alice
                .get_organization_dictionary()
                .await
                .map(|d| (d.short_code, d.terms.len(), d.problems.len()))
                .ok(),
            Some((None, 0, 0)),
        );
        let first = checks.allowed(
            "J4: an admin creates the dictionary of the organization",
            svc.create_document(&body(ORG, "J4: dictionary")).await,
        );
        if let Some(first) = first {
            checks.check(
                "J4: the dictionary has the table of the template",
                first
                    .content
                    .contains("| Word | Part of speech | Meaning |"),
                &first.content,
            );
            if let Some((message, details)) = checks.refused_with(
                "J5: a second dictionary is refused",
                409,
                "DICTIONARY_EXISTS",
                svc.create_document(&body(ORG, "J5: second dictionary"))
                    .await,
            ) {
                checks.check(
                    "J5: the refusal names the dictionary of the organization",
                    message.contains(&first.short_code)
                        && details["existing"] == json!(first.short_code),
                    format!("{message} {details}"),
                );
            }
            checks.refused_with(
                "J6 REST: a move of the dictionary to a team is refused",
                422,
                "DICTIONARY_OF_TEAM",
                svc.set_document_owner(&first.short_code, &owner(PLATFORM))
                    .await,
            );
            let reply = svc_mcp
                .call(
                    "move_item",
                    json!({"short_code": first.short_code, "to_team": PLATFORM}),
                )
                .await;
            checks.mcp_refused(
                "J6 MCP: move_item of the dictionary to a team is refused",
                "DICTIONARY_OF_TEAM",
                &reply,
            );
            checks.check(
                "J6: the refused moves wrote nothing",
                stored_owner(&mut conn, &first.short_code) == ORG,
                stored_owner(&mut conn, &first.short_code),
            );

            // J4 (KAIROS-T-0734, KAIROS-A-0079): GET /api/org/dictionary
            // gives the dictionary of the organization to each member.
            let entries = "| Word | Part of speech | Meaning |\n\
                           |---|---|---|\n\
                           | production document | noun | A document that the team gives out. |\n\
                           | board | noun | A set of columns. |\n\
                           | lane |\n";
            checks.allowed(
                "J4: the dictionary gets its entries",
                edit(&svc, &first.short_code, entries).await,
            );
            if let Some(read) = checks.allowed(
                "J4: a member who cannot write the dictionary reads it",
                alice.get_organization_dictionary().await,
            ) {
                checks.same(
                    "J4: the code of the dictionary",
                    read.short_code.clone(),
                    Some(first.short_code.clone()),
                );
                checks.same(
                    "J4: the terms, sorted by the word",
                    read.terms
                        .iter()
                        .map(|t| {
                            (
                                t.word.as_str(),
                                t.part_of_speech.as_str(),
                                t.meaning.as_str(),
                            )
                        })
                        .collect::<Vec<_>>(),
                    vec![
                        ("board", "noun", "A set of columns."),
                        (
                            "production document",
                            "noun",
                            "A document that the team gives out.",
                        ),
                    ],
                );
                checks.same(
                    "J4: the bad row is a problem with its line",
                    read.problems.iter().map(|p| p.line).collect::<Vec<_>>(),
                    vec![5],
                );
            }
        }
    }

    drop(conn);
    drop(pool);
    drop(server);
    drop_scratch_db(&mut admin_conn, SCRATCH_DB);
    checks.finish();
}
