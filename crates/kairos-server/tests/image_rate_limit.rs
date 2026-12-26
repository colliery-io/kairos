//! KAIROS-T-0843 (COLLIERY-I-0730, KAIROS-A-0091) — the rate limit of the
//! uploads of images, against the booted production router:
//!
//! - one person with no key can upload `KAIROS_IMAGE_UPLOAD_LIMIT_PER_HOUR`
//!   images in one hour; the next upload gets 429 `IMAGE_RATE_LIMITED` with
//!   `limit`, `window_secs` and `retry_after_secs`, and nothing is stored;
//! - a refused upload (an SVG) does not count;
//! - each agent key has a count of its own, apart from the person;
//! - an image older than one hour no longer counts;
//! - the limit 0 is no limit.
//!
//! Runs against the LIVE compose Postgres (`angreal services up`). No Dex.

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::BigInt;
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
use kairos_server::local_auth::hash_password;
use kairos_server::middleware::auth::Authenticator;

const PASSWORD: &str = "correct-horse-battery-staple";
const SCRATCH_DB: &str = "kairos_image_rate_limit_t0843_test";
const HOST: &str = "kairos.test";
const LIMIT: u32 = 2;

/// The start of a png file. Kairos reads the first bytes only.
const PNG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>";

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn upload(router: &Router, token: &str, body: &[u8]) -> (StatusCode, Value) {
    send(
        router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/images?name=shot.png")
            .header("host", HOST)
            .header("x-tenant", "acme")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(body.to_vec()))
            .expect("request"),
    )
    .await
}

async fn agent_key(router: &Router, token: &str, name: &str) -> String {
    let (status, body) = send(
        router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/me/agent-keys")
            .header("host", HOST)
            .header("x-tenant", "acme")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(json!({ "name": name }).to_string()))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["key"].as_str().expect("key").to_string()
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

fn images(conn: &mut PgConnection) -> i64 {
    sql_query("SELECT count(*) AS n FROM org_acme.images")
        .get_result::<Count>(conn)
        .expect("count")
        .n
}

/// The refusal of an upload over the limit, with its details.
fn assert_limited(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(error_code(body), "IMAGE_RATE_LIMITED");
    let details = &body["error"]["details"];
    assert_eq!(details["limit"], LIMIT, "{body}");
    assert_eq!(details["window_secs"], 3600, "{body}");
    let retry = details["retry_after_secs"]
        .as_i64()
        .expect("retry_after_secs");
    assert!((1..=3600).contains(&retry), "{retry}");
    let message = body["error"]["message"].as_str().expect("message");
    assert!(message.contains("Kairos stored nothing"), "{message}");
    assert!(message.contains(&format!("{LIMIT} images")), "{message}");
}

#[tokio::test]
async fn the_uploads_of_one_caller_have_a_limit_for_each_hour_against_live_stack() {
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

    let router_with = |limit: u32| {
        let scratch_url = scratch_url.to_string();
        async move {
            let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
            let auth = Arc::new(Authenticator::with_static_keys(ISSUER, AUDIENCE, []));
            let mut config = base_config(&scratch_url);
            config.local_auth = true;
            config.image_upload_limit_per_hour = limit;
            app::router(app::state_with(config, pool, auth))
        }
    };
    let router = router_with(LIMIT).await;
    let (status, body) = send(
        &router,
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
    assert_eq!(status, StatusCode::OK, "{body}");
    let ada = body["token"].as_str().expect("token").to_string();
    let first_key = agent_key(&router, &ada, "first").await;
    let second_key = agent_key(&router, &ada, "second").await;

    // --- a refused upload does not count ---------------------------------
    // The type, then the size: more refusals than the limit.
    let mut large = PNG.to_vec();
    large.resize(kairos_core::image_type::MAX_IMAGE_BYTES + 1, 0);
    for _ in 0..3 {
        let (status, body) = upload(&router, &ada, SVG).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{body}");
        let (status, body) = upload(&router, &ada, &large).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    }
    assert_eq!(images(&mut conn), 0);

    // --- the person with no key: the limit, then 429 ---------------------
    for n in 1..=LIMIT {
        let (status, body) = upload(&router, &ada, PNG).await;
        assert_eq!(status, StatusCode::CREATED, "upload {n}: {body}");
    }
    let before = images(&mut conn);
    let (status, body) = upload(&router, &ada, PNG).await;
    assert_limited(status, &body);
    assert_eq!(images(&mut conn), before, "nothing is stored");

    // --- each agent key has a count of its own ---------------------------
    for key in [&first_key, &second_key] {
        for n in 1..=LIMIT {
            let (status, body) = upload(&router, key, PNG).await;
            assert_eq!(status, StatusCode::CREATED, "upload {n} of a key: {body}");
        }
        let (status, body) = upload(&router, key, PNG).await;
        assert_limited(status, &body);
    }
    // Uploads of one caller at the same time: the lock and the count let
    // none of them pass the limit.
    let third_key = agent_key(&router, &ada, "third").await;
    let results =
        futures_util::future::join_all((0..6).map(|_| upload(&router, &third_key, PNG))).await;
    let stored = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .count();
    let limited = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::TOO_MANY_REQUESTS)
        .count();
    assert_eq!((stored, limited), (LIMIT as usize, 6 - LIMIT as usize));
    // The person is still at the limit.
    let (status, body) = upload(&router, &ada, PNG).await;
    assert_limited(status, &body);
    assert_eq!(images(&mut conn), i64::from(4 * LIMIT));

    // --- an image older than one hour no longer counts --------------------
    // The images of the person are 2 hours old now; those of the keys stay.
    sql_query(
        "UPDATE org_acme.images SET uploaded_at = now() - interval '2 hours' \
          WHERE agent_key_id IS NULL",
    )
    .execute(&mut conn)
    .expect("age");
    let (status, body) = upload(&router, &ada, PNG).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = upload(&router, &first_key, PNG).await;
    assert_limited(status, &body);

    // --- the limit 0 is no limit -----------------------------------------
    let unlimited = router_with(0).await;
    for n in 1..=3 {
        let (status, body) = upload(&unlimited, &first_key, PNG).await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "upload {n} with no limit: {body}"
        );
    }
}
