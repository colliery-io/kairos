//! KAIROS-T-0825 (COLLIERY-I-0730, KAIROS-A-0091 rule 6) — the object store
//! backend of the images, against the booted production router and the
//! S3-compatible store of the dev stack (`kairos-dev-s3`, Adobe S3Mock on
//! 41900):
//!
//! - with no object store set, a new image goes to Postgres;
//! - with `KAIROS_IMAGES_STORE=s3`, a new image goes to the bucket, under
//!   `<prefix>/<tenant>/<id>`, and Postgres keeps only its row;
//! - a read finds an image in each backend, so an image that was in
//!   Postgres before the change still reads;
//! - the sweep deletes the object of an image that is not in use;
//! - a put that the object store refuses fails the upload, and no row
//!   stays.
//!
//! Runs against the LIVE compose stack (`angreal services up`). No Dex.

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Method, Request, StatusCode};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{BigInt, Text, Uuid as SqlUuid};
use futures_util::future::BoxFuture;
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use tower::ServiceExt as _;
use uuid::Uuid;

use common::{AUDIENCE, ISSUER, base_config, error_code, recreate_scratch_db, with_database};
use kairos_db::local_auth as db_local_auth;
use kairos_db::models::{NewOrganizationMember, NewUser, OrgRole, User};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::blocking::BlockingTenantPool;
use kairos_server::image_store::{
    ImageBackend, ImageSettings, ImageStore, ObjectImages, PostgresImages, StoreResult,
};
use kairos_server::local_auth::hash_password;
use kairos_server::middleware::auth::Authenticator;
use kairos_server::periodic::image_sweep_run;
use kairos_server::site_store::StoreConfig;

const PASSWORD: &str = "correct-horse-battery-staple";
const SCRATCH_DB: &str = "kairos_image_object_store_t0825_test";
const HOST: &str = "kairos.test";

/// The start of a png file. Kairos reads the first bytes only.
const PNG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

fn s3_endpoint() -> String {
    std::env::var("KAIROS_TEST_S3_ENDPOINT").unwrap_or_else(|_| "http://localhost:41900".into())
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    (status, bytes)
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {:?}", String::from_utf8_lossy(bytes)))
}

/// Upload one image. Gives the status and the JSON of the answer.
async fn upload(router: &Router, token: &str) -> (StatusCode, Value) {
    let (status, bytes) = send(
        router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/images?name=shot.png")
            .header("host", HOST)
            .header("x-tenant", "acme")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(PNG.to_vec()))
            .expect("request"),
    )
    .await;
    (status, json(&bytes))
}

async fn read(router: &Router, token: &str, id: Uuid) -> (StatusCode, Vec<u8>) {
    send(
        router,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/images/{id}"))
            .header("host", HOST)
            .header("x-tenant", "acme")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await
}

fn id_of(body: &Value) -> Uuid {
    Uuid::parse_str(body["id"].as_str().expect("id")).expect("uuid")
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

fn count(conn: &mut PgConnection, query: &str) -> i64 {
    sql_query(query).get_result::<Count>(conn).expect("count").n
}

#[derive(QueryableByName)]
struct Stored {
    #[diesel(sql_type = Text)]
    backend: String,
    #[diesel(sql_type = BigInt)]
    bytes_in_postgres: i64,
}

/// The backend of the row of the image, and the rows of its bytes in
/// Postgres.
fn stored(conn: &mut PgConnection, id: Uuid) -> (String, i64) {
    let row: Stored = sql_query(
        "SELECT i.backend, \
                (SELECT count(*) FROM org_acme.image_bytes b WHERE b.image_id = i.id) \
                    AS bytes_in_postgres \
           FROM org_acme.images i WHERE i.id = $1",
    )
    .bind::<SqlUuid, _>(id)
    .get_result(conn)
    .expect("the row of the image");
    (row.backend, row.bytes_in_postgres)
}

/// An object store that refuses each put.
struct Refuses;

impl ImageBackend for Refuses {
    fn name(&self) -> &'static str {
        kairos_db::images::OBJECT_STORE
    }

    fn put<'a>(&'a self, _: &'a str, _: Uuid, _: Bytes) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(async {
            Err(kairos_server::image_store::unavailable(
                "the test object store refuses the put",
            ))
        })
    }

    fn get<'a>(&'a self, _: &'a str, _: Uuid) -> BoxFuture<'a, StoreResult<Option<Bytes>>> {
        Box::pin(async { Ok(None) })
    }

    fn delete<'a>(&'a self, _: &'a str, _: Uuid) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn a_new_image_goes_to_the_object_store_against_live_stack() {
    // S3Mock takes any credentials; object_store reads them from the
    // standard variables, as a deployment does.
    // SAFETY: this binary has one test, so no other thread reads the
    // environment while it is set.
    unsafe {
        std::env::set_var("AWS_ACCESS_KEY_ID", "kairos-test");
        std::env::set_var("AWS_SECRET_ACCESS_KEY", "kairos-test");
    }

    let admin = recreate_scratch_db(SCRATCH_DB);
    let scratch_url = with_database(&common::admin_database_url(), SCRATCH_DB);
    let mut conn = PgConnection::establish(&scratch_url).expect("connect scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provision acme");
    let org_id: Uuid = organizations::table
        .filter(organizations::slug.eq("acme"))
        .select(organizations::id)
        .first(&mut conn)
        .expect("org id");
    let user: User = diesel::insert_into(users::table)
        .values(NewUser {
            external_id: "local:ada".into(),
            user_name: "ada@example.test".into(),
            email: "ada@example.test".into(),
            display_name: "Ada".into(),
        })
        .returning(User::as_returning())
        .get_result(&mut conn)
        .expect("insert user");
    diesel::insert_into(organization_members::table)
        .values(NewOrganizationMember {
            organization_id: org_id,
            user_id: user.id,
            role: OrgRole::Member,
        })
        .execute(&mut conn)
        .expect("membership");
    let hash = hash_password(PASSWORD).expect("hash");
    db_local_auth::set_password(&mut conn, user.id, &hash).expect("password");
    let scratch_url = common::ScratchUrl::new(admin, scratch_url);

    // A router of the deployment with the given image settings.
    let state_of = |settings: ImageSettings| {
        let scratch_url = scratch_url.to_string();
        async move {
            let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
            let auth = Arc::new(Authenticator::with_static_keys(ISSUER, AUDIENCE, []));
            let mut config = base_config(&scratch_url);
            config.local_auth = true;
            config.images = settings;
            app::state_with(config, pool, auth)
        }
    };

    // --- no object store: a new image goes to Postgres -------------------
    let postgres_only = app::router(state_of(ImageSettings::default()).await);
    let (status, body) = send(
        &postgres_only,
        Request::builder()
            .method(Method::POST)
            .uri("/api/login")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "email": "ada@example.test", "password": PASSWORD }).to_string(),
            ))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = json(&body)["token"].as_str().expect("token").to_string();

    let (status, body) = upload(&postgres_only, &token).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let before = id_of(&body);
    assert_eq!(stored(&mut conn, before), ("postgres".to_string(), 1));

    // --- the operator sets the object store ------------------------------
    let s3 = StoreConfig::S3 {
        bucket: "kairos-sites".into(),
        prefix: Some(format!("t0825-{}", Uuid::new_v4())),
        endpoint: Some(s3_endpoint()),
        region: Some("us-east-1".into()),
    };
    let settings = ImageSettings {
        store: Some(s3.clone()),
    };
    let with_store = state_of(settings).await;
    let store = with_store.image_store.clone();
    let with_store = app::router(with_store);
    // The same bucket, read with a client of the test.
    let bucket = ObjectImages::new(&s3).expect("the S3 store starts");

    // A new image goes to the bucket. Postgres has its row and no bytes.
    let (status, body) = upload(&with_store, &token).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let after = id_of(&body);
    assert_eq!(stored(&mut conn, after), ("object_store".to_string(), 0));
    let object = bucket
        .get("acme", after)
        .await
        .expect("the bucket answers")
        .expect("the object of the image");
    assert_eq!(&object[..], PNG);
    assert!(
        bucket
            .key("acme", after)
            .to_string()
            .ends_with(&format!("/acme/{after}")),
        "the key has the tenant and the id: {}",
        bucket.key("acme", after)
    );

    // --- a read finds an image in each backend ---------------------------
    let (status, bytes) = read(&with_store, &token, after).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, PNG);
    // The image that was in Postgres before the change still reads.
    let (status, bytes) = read(&with_store, &token, before).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, PNG);
    assert_eq!(stored(&mut conn, before), ("postgres".to_string(), 1));

    // --- a delete removes the bytes from the backend that holds them -----
    // The two images are in no content. 4 days pass, and the sweep runs.
    sql_query("UPDATE org_acme.images SET uploaded_at = now() - interval '4 days'")
        .execute(&mut conn)
        .expect("age");
    let removed = image_sweep_run(scratch_url.to_string(), store, chrono::Utc::now(), None)
        .await
        .expect("the sweep");
    assert_eq!(removed, 2);
    assert_eq!(
        count(&mut conn, "SELECT count(*) AS n FROM org_acme.images"),
        0
    );
    assert_eq!(
        count(&mut conn, "SELECT count(*) AS n FROM org_acme.image_bytes"),
        0,
        "the bytes in Postgres"
    );
    assert!(
        bucket
            .get("acme", after)
            .await
            .expect("the bucket answers")
            .is_none(),
        "the object in the bucket"
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) AS n FROM org_acme.image_removals"
        ),
        0,
        "no record of bytes that are still there"
    );
    let (status, _) = read(&with_store, &token, after).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // --- a put that the object store refuses ------------------------------
    let mut refusing = state_of(ImageSettings::default()).await;
    refusing.image_store = ImageStore::with_backends(vec![
        Arc::new(Refuses),
        Arc::new(PostgresImages::new(BlockingTenantPool::new(
            &scratch_url,
            2,
        ))),
    ]);
    let refusing = app::router(refusing);
    let (status, body) = upload(&refusing, &token).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(error_code(&body), "IMAGE_STORE_UNAVAILABLE");
    assert_eq!(
        count(&mut conn, "SELECT count(*) AS n FROM org_acme.images"),
        0,
        "a refused upload stores no row"
    );
    // A put that failed late can still arrive: the sweep has a record.
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) AS n FROM org_acme.image_removals"
        ),
        1
    );

    // --- the operator takes the object store away -------------------------
    // An image goes to the bucket. Then a server with no object store set
    // reads it, and sweeps it.
    let (status, body) = upload(&with_store, &token).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let in_bucket = id_of(&body);
    let (status, bytes) = read(&postgres_only, &token, in_bucket).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(error_code(&json(&bytes)), "IMAGE_STORE_UNAVAILABLE");
    sql_query("UPDATE org_acme.images SET uploaded_at = now() - interval '4 days'")
        .execute(&mut conn)
        .expect("age");
    let no_object_store = ImageStore::postgres(BlockingTenantPool::new(&scratch_url, 2));
    let removed = image_sweep_run(
        scratch_url.to_string(),
        no_object_store,
        chrono::Utc::now(),
        None,
    )
    .await
    .expect("the sweep");
    assert_eq!(removed, 1, "the row goes");
    // The object stays, and so does its record, for a server with the store.
    assert!(
        bucket
            .get("acme", in_bucket)
            .await
            .expect("the bucket answers")
            .is_some()
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) AS n FROM org_acme.image_removals"
        ),
        2
    );
    // The store is set again: the next run deletes the object.
    let again = ImageStore::new(
        &ImageSettings {
            store: Some(s3.clone()),
        },
        BlockingTenantPool::new(&scratch_url, 2),
    )
    .expect("the store");
    image_sweep_run(scratch_url.to_string(), again, chrono::Utc::now(), None)
        .await
        .expect("the sweep");
    assert!(
        bucket
            .get("acme", in_bucket)
            .await
            .expect("the bucket answers")
            .is_none()
    );
    assert_eq!(
        count(
            &mut conn,
            "SELECT count(*) AS n FROM org_acme.image_removals"
        ),
        0
    );
}
