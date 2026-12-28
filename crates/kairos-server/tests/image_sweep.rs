//! KAIROS-T-0824 (COLLIERY-I-0730, KAIROS-A-0091 rule 8) — the sweep of the
//! images that are not in use, and the images of a purged task, against a
//! booted server:
//!
//! - an image that no content named goes 3 days after its upload, and an
//!   image that left the content goes 3 days after its last use; before
//!   the 3 days, each stays;
//! - an image that is in use stays, whatever its times: one that came back
//!   into content, and one of an archived item;
//! - the sweep removes the row and the bytes, in Postgres and in another
//!   backend, and logs the number of images that it removed; when the other
//!   backend is down, the next run deletes its bytes;
//! - a write that puts an image back while the sweep deletes it wins: the
//!   image stays;
//! - a purge of a task removes the images that only that task uses, and
//!   keeps an image that another item uses.
//!
//! Runs against the LIVE compose stack (`angreal services up`): Postgres and
//! Dex. Owns the scratch database `kairos_image_sweep_t0824_test`.

mod common;

use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};
use futures_util::future::BoxFuture;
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
use kairos_server::blocking::BlockingTenantPool;
use kairos_server::image_store::{ImageBackend, ImageStore, PostgresImages, StoreResult};
use kairos_server::middleware::auth::Authenticator;
use kairos_server::periodic::image_sweep_run;

const SCRATCH_DB: &str = "kairos_image_sweep_t0824_test";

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

    /// The status of a read of the image.
    async fn read(&self, image: Uuid) -> StatusCode {
        self.request(Method::GET, &format!("/images/{image}"))
            .send()
            .await
            .expect("read")
            .status()
    }
}

fn md(image: Uuid) -> String {
    format!("![shot](/images/{image})")
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// The rows of the image in `images` and in `image_bytes`.
fn rows(conn: &mut PgConnection, image: Uuid) -> (i64, i64) {
    let count = |conn: &mut PgConnection, table: &str, column: &str| {
        sql_query(format!(
            "SELECT count(*) AS n FROM org_acme.{table} WHERE {column} = $1"
        ))
        .bind::<SqlUuid, _>(image)
        .get_result::<Count>(conn)
        .expect("count")
        .n
    };
    (
        count(conn, "images", "id"),
        count(conn, "image_bytes", "image_id"),
    )
}

/// The removed images whose bytes another backend still holds.
fn removals(conn: &mut PgConnection) -> i64 {
    sql_query("SELECT count(*) AS n FROM org_acme.image_removals")
        .get_result::<Count>(conn)
        .expect("count")
        .n
}

const THERE: (i64, i64) = (1, 1);
const GONE: (i64, i64) = (0, 0);

/// Make the image as old as `days`: its upload, and its last use when it
/// has one.
fn age(conn: &mut PgConnection, image: Uuid, days: i32) {
    sql_query(format!(
        "UPDATE org_acme.images \
            SET uploaded_at = now() - interval '{days} days', \
                last_used_at = CASE WHEN last_used_at IS NULL THEN NULL \
                                    ELSE now() - interval '{days} days' END \
          WHERE id = $1"
    ))
    .bind::<SqlUuid, _>(image)
    .execute(conn)
    .expect("age");
}

/// A backend that keeps nothing and records each delete.
#[derive(Default)]
struct Recorder {
    deleted: Mutex<Vec<(String, Uuid)>>,
    /// True: each delete fails, as a backend that is down.
    down: std::sync::atomic::AtomicBool,
}

impl ImageBackend for Recorder {
    fn name(&self) -> &'static str {
        kairos_db::images::OBJECT_STORE
    }

    fn put<'a>(&'a self, _: &'a str, _: Uuid, _: Bytes) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn get<'a>(&'a self, _: &'a str, _: Uuid) -> BoxFuture<'a, StoreResult<Option<Bytes>>> {
        Box::pin(async { Ok(None) })
    }

    fn delete<'a>(&'a self, tenant: &'a str, id: Uuid) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(async move {
            if self.down.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(kairos_server::error::ApiError::internal(
                    "the test backend is down",
                ));
            }
            self.deleted
                .lock()
                .expect("lock")
                .push((tenant.to_string(), id));
            Ok(())
        })
    }
}

/// The lines that the server logs, kept for the test.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
    type Writer = Log;

    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("lock")).to_string()
    }
}

#[tokio::test]
async fn an_image_that_is_not_in_use_goes_after_3_days_against_live_stack() {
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
            Some(json!({ "board_id": board, "title": "A task with images" })),
            StatusCode::CREATED,
        )
        .await;
    let task_code = task["short_code"].as_str().expect("code").to_string();
    let mut task_version = task["version"].as_i64().expect("version");
    let document = api
        .json(
            Method::POST,
            "/api/documents",
            Some(json!({ "team": "web", "title": "A document with images" })),
            StatusCode::CREATED,
        )
        .await;
    let document_code = document["short_code"].as_str().expect("code").to_string();
    let mut document_version = document["version"].as_i64().expect("version");
    let adr = api
        .json(
            Method::POST,
            "/api/adrs",
            Some(json!({ "organization": true, "title": "An ADR with an image" })),
            StatusCode::CREATED,
        )
        .await;
    let adr_code = adr["short_code"].as_str().expect("code").to_string();
    let adr_version = adr["version"].as_i64().expect("version");

    // The images, by what the test does with each.
    let never_old = api.upload("never-old.png").await;
    let never_new = api.upload("never-new.png").await;
    let left_old = api.upload("left-old.png").await;
    let left_new = api.upload("left-new.png").await;
    let came_back = api.upload("came-back.png").await;
    let archived = api.upload("archived.png").await;
    let only_task = api.upload("only-task.png").await;
    let shared = api.upload("shared.png").await;
    let racing = api.upload("racing.png").await;

    // The task names 5 images, then drops 3 of them.
    task_version = api
        .write(
            "tasks",
            &task_code,
            task_version,
            &[left_old, left_new, came_back, only_task, shared]
                .map(md)
                .join("\n\n"),
        )
        .await;
    task_version = api
        .write(
            "tasks",
            &task_code,
            task_version,
            &[only_task, shared].map(md).join("\n\n"),
        )
        .await;
    // The document names the shared image. Then one image comes back.
    document_version = api
        .write("documents", &document_code, document_version, &md(shared))
        .await;
    document_version = api
        .write(
            "documents",
            &document_code,
            document_version,
            &[shared, came_back].map(md).join("\n\n"),
        )
        .await;
    // The ADR names an image, and goes to the archive.
    api.write("adrs", &adr_code, adr_version, &md(archived))
        .await;
    api.json(
        Method::DELETE,
        &format!("/api/adrs/{adr_code}"),
        None,
        StatusCode::OK,
    )
    .await;

    // Time passes: 4 days for some, 2 days for the others.
    for image in [never_old, left_old, came_back, archived, only_task, shared] {
        age(&mut conn, image, 4);
    }
    for image in [never_new, left_new] {
        age(&mut conn, image, 2);
    }
    // The last use counts, not the upload: this image is 10 days old, and
    // it left the content 2 days ago.
    sql_query("UPDATE org_acme.images SET uploaded_at = now() - interval '10 days' WHERE id = $1")
        .bind::<SqlUuid, _>(left_new)
        .execute(&mut conn)
        .expect("an old upload");
    // An image of another backend, 4 days old and never in use: only its
    // row is in Postgres.
    let elsewhere = Uuid::new_v4();
    sql_query(
        "INSERT INTO org_acme.images \
             (id, content_type, size_bytes, name, uploaded_by, uploaded_at, backend) \
         VALUES ($1, 'image/png', 12, 'elsewhere', $2, now() - interval '4 days', 'object_store')",
    )
    .bind::<SqlUuid, _>(elsewhere)
    .bind::<SqlUuid, _>(user)
    .execute(&mut conn)
    .expect("the row of an image of another backend");

    // --- the sweep -------------------------------------------------------
    let recorder = Arc::new(Recorder::default());
    // The other backend is down for the first run.
    recorder
        .down
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let store = || {
        ImageStore::with_backends(vec![
            Arc::new(PostgresImages::new(BlockingTenantPool::new(
                &scratch_url,
                2,
            ))),
            Arc::clone(&recorder) as Arc<dyn ImageBackend>,
        ])
    };
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .finish();
    let removed = {
        let _guard = tracing::subscriber::set_default(subscriber);
        image_sweep_run(scratch_url.clone(), store(), chrono::Utc::now(), None)
            .await
            .expect("the sweep")
    };
    assert_eq!(removed, 3, "never_old, left_old and elsewhere");

    // The row and the bytes are gone, in each backend.
    assert_eq!(rows(&mut conn, never_old), GONE, "never used, 4 days");
    assert_eq!(rows(&mut conn, left_old), GONE, "left the content, 4 days");
    assert_eq!(rows(&mut conn, elsewhere), GONE, "another backend");
    // The other backend was down: the record of its bytes stays.
    assert!(recorder.deleted.lock().expect("lock").is_empty());
    assert_eq!(removals(&mut conn), 1, "the next run tries again");
    assert_eq!(api.read(never_old).await, StatusCode::NOT_FOUND);
    // Before the 3 days, each stays.
    assert_eq!(rows(&mut conn, never_new), THERE, "never used, 2 days");
    assert_eq!(rows(&mut conn, left_new), THERE, "left the content, 2 days");
    // In use: each stays, whatever its times.
    assert_eq!(
        rows(&mut conn, came_back),
        THERE,
        "it came back into content"
    );
    assert_eq!(rows(&mut conn, archived), THERE, "an archived item");
    assert_eq!(rows(&mut conn, only_task), THERE);
    assert_eq!(rows(&mut conn, shared), THERE);
    assert_eq!(api.read(archived).await, StatusCode::OK);

    // The log has the number of images that the sweep removed.
    let text = log.text();
    let line = text
        .lines()
        .find(|line| line.contains("image sweep: pass done"))
        .unwrap_or_else(|| panic!("no line of the sweep in the log: {text}"));
    assert!(line.contains("removed=3"), "{line}");

    // A second run removes no image. The other backend is up again: the
    // run deletes the bytes that the first run left, and forgets them.
    recorder
        .down
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let removed = image_sweep_run(scratch_url.clone(), store(), chrono::Utc::now(), None)
        .await
        .expect("the sweep");
    assert_eq!(removed, 0);
    assert_eq!(
        *recorder.deleted.lock().expect("lock"),
        [("acme".to_string(), elsewhere)],
        "the bytes of the other backend, and only those"
    );
    assert_eq!(
        removals(&mut conn),
        0,
        "the bytes are gone: no record is left"
    );

    // --- an image that comes back in the 3 days stays --------------------
    // It left the content 2 days ago. The document names it again, and
    // then 2 more days pass.
    document_version = api
        .write(
            "documents",
            &document_code,
            document_version,
            &[shared, came_back, left_new].map(md).join("\n\n"),
        )
        .await;
    age(&mut conn, left_new, 4);
    let removed = image_sweep_run(scratch_url.clone(), store(), chrono::Utc::now(), None)
        .await
        .expect("the sweep");
    assert_eq!(removed, 0);
    assert_eq!(rows(&mut conn, left_new), THERE, "it is in use again");

    // --- a write that puts the image back while the sweep deletes it -----
    // `racing` is 4 days old and not in use. A transaction that is not
    // committed puts it into the content of the document.
    age(&mut conn, racing, 4);
    let mut writer = PgConnection::establish(&scratch_url).expect("writer");
    sql_query("SET search_path TO org_acme, public")
        .execute(&mut writer)
        .expect("search_path");
    sql_query("BEGIN").execute(&mut writer).expect("begin");
    sql_query("UPDATE documents SET content = content || $1 WHERE short_code = $2")
        .bind::<Text, _>(format!("\n\n{}", md(racing)))
        .bind::<Text, _>(&document_code)
        .execute(&mut writer)
        .expect("the write of content");
    // The delete waits for the writer.
    let url = scratch_url.clone();
    let (done, result) = std::sync::mpsc::channel();
    let sweeper = std::thread::spawn(move || {
        let mut conn = PgConnection::establish(&url).expect("sweeper");
        sql_query("SET search_path TO org_acme, public")
            .execute(&mut conn)
            .expect("search_path");
        let removed = kairos_db::images::delete_if_unused(&mut conn, racing, None);
        done.send(removed).expect("send");
    });
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(
        result.try_recv().is_err(),
        "the delete waits while the write is not committed"
    );
    sql_query("COMMIT").execute(&mut writer).expect("commit");
    let removed = result
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the delete ends after the commit")
        .expect("no database error");
    sweeper.join().expect("sweeper");
    assert_eq!(removed, None, "the write won: the image is in use");
    assert_eq!(rows(&mut conn, racing), THERE);

    // --- a purge of a task ------------------------------------------------
    // The task names `only_task` and `shared`; the document names `shared`.
    let _ = task_version;
    api.json(
        Method::DELETE,
        &format!("/api/tasks/{task_code}"),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(rows(&mut conn, only_task), THERE, "an archive keeps it");
    api.json(
        Method::POST,
        &format!("/api/tasks/{task_code}/purge"),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        rows(&mut conn, only_task),
        GONE,
        "only the task used it: it goes with the purge, with no wait"
    );
    assert_eq!(api.read(only_task).await, StatusCode::NOT_FOUND);
    assert_eq!(rows(&mut conn, shared), THERE, "the document uses it");
    assert_eq!(api.read(shared).await, StatusCode::OK);

    let _ = document_version;
}
