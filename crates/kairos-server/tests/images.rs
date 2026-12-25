//! KAIROS-T-0822 (COLLIERY-I-0730) — the upload and the read of an image of
//! the content of an item, against the booted production router:
//!
//! - `POST /api/images` takes a png, jpeg, gif or webp file and gives the id
//!   and the markdown; the type comes from the first bytes, not from the
//!   name or the `Content-Type`;
//! - an SVG, a file that is not an image, an empty body and a file over
//!   512 KB are refused, each with its reason, and nothing is stored;
//! - an unknown query parameter is refused and named;
//! - `GET /images/{id}` gives the bytes to a signed-in member, with the
//!   found type and `nosniff`; the session cookie alone is enough, as for an
//!   `<img>` tag;
//! - no sign-in, and a member of another tenant, get no image;
//! - the same bytes sent twice make two images.
//!
//! Runs against the LIVE compose Postgres (`angreal services up`). No Dex.

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{BigInt, Text};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use common::{AUDIENCE, ISSUER, base_config, error_code, recreate_scratch_db, with_database};
use kairos_core::image_type::MAX_IMAGE_BYTES;
use kairos_db::local_auth as db_local_auth;
use kairos_db::models::{NewOrganizationMember, NewUser, OrgRole, User};
use kairos_db::schema::{organization_members, organizations, users};
use kairos_db::{TenantPool, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::local_auth::hash_password;
use kairos_server::middleware::auth::Authenticator;
use uuid::Uuid;

const PASSWORD: &str = "correct-horse-battery-staple";
const SCRATCH_DB: &str = "kairos_images_t0822_test";
const HOST: &str = "kairos.test";

/// A png file of 1 pixel.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// The start of a jpeg, a gif and a webp file. Kairos reads the first bytes
/// only.
const JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00,
];
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
const WEBP: &[u8] = b"RIFF\x1a\x00\x00\x00WEBPVP8L\x0d\x00\x00\x00\x2f\x00\x00\x00";

const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    bytes: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or_else(|e| {
            panic!("not JSON ({e}): {:?}", String::from_utf8_lossy(&self.bytes))
        })
    }
}

async fn send(router: &Router, request: Request<Body>) -> Answer {
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    Answer {
        status,
        headers,
        bytes,
    }
}

/// An upload with a bearer.
fn upload(
    token: &str,
    tenant: &str,
    query: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/images{query}"))
        .header("host", HOST)
        .header("x-tenant", tenant)
        .header("authorization", format!("Bearer {token}"));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder.body(Body::from(body.to_vec())).expect("request")
}

/// A read with a bearer.
fn read(token: &str, tenant: &str, path: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(path)
        .header("host", HOST)
        .header("x-tenant", tenant)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("request")
}

fn member(conn: &mut PgConnection, org: &str, email: &str) -> Uuid {
    let org_id: Uuid = organizations::table
        .filter(organizations::slug.eq(org))
        .select(organizations::id)
        .first(conn)
        .expect("org id");
    let user: User = diesel::insert_into(users::table)
        .values(NewUser {
            external_id: format!("local:{email}"),
            user_name: email.into(),
            email: email.into(),
            display_name: email.into(),
        })
        .returning(User::as_returning())
        .get_result(conn)
        .expect("insert user");
    diesel::insert_into(organization_members::table)
        .values(NewOrganizationMember {
            organization_id: org_id,
            user_id: user.id,
            role: OrgRole::Member,
        })
        .execute(conn)
        .expect("membership");
    let hash = hash_password(PASSWORD).expect("hash");
    db_local_auth::set_password(conn, user.id, &hash).expect("password");
    user.id
}

async fn login(router: &Router, email: &str) -> String {
    let answer = send(
        router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/login")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "email": email, "password": PASSWORD }).to_string(),
            ))
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    answer.json()["token"].as_str().expect("token").to_string()
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

fn images_in(conn: &mut PgConnection, schema: &str) -> i64 {
    sql_query(format!("SELECT count(*) AS n FROM {schema}.images"))
        .get_result::<Count>(conn)
        .expect("count")
        .n
}

#[derive(QueryableByName)]
struct Stored {
    #[diesel(sql_type = Text)]
    content_type: String,
    #[diesel(sql_type = Text)]
    backend: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    uploaded_by: Uuid,
    #[diesel(sql_type = BigInt)]
    stored_bytes: i64,
}

#[tokio::test]
async fn an_image_is_uploaded_and_read_against_live_stack() {
    let admin = recreate_scratch_db(SCRATCH_DB);
    let scratch_url = with_database(&common::admin_database_url(), SCRATCH_DB);
    let mut conn = PgConnection::establish(&scratch_url).expect("connect scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provision acme");
    provision_tenant(&mut conn, "globex", "Globex").expect("provision globex");
    let ada_id = member(&mut conn, "acme", "ada@example.test");
    member(&mut conn, "globex", "bob@example.test");
    let scratch_url = common::ScratchUrl::new(admin, scratch_url);

    let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
    let auth = Arc::new(Authenticator::with_static_keys(ISSUER, AUDIENCE, []));
    let mut config = base_config(&scratch_url);
    config.local_auth = true;
    let router = app::router(app::state_with(config, pool, auth));
    let ada = login(&router, "ada@example.test").await;
    let bob = login(&router, "bob@example.test").await;

    // KAIROS-T-0827: the limit that a client checks is the limit of the
    // server.
    assert_eq!(
        kairos_client::types_images::MAX_IMAGE_BYTES,
        MAX_IMAGE_BYTES
    );

    // --- an upload gives the id and the markdown -------------------------
    // The name and the Content-Type say text: Kairos reads the bytes.
    let answer = send(
        &router,
        upload(
            &ada,
            "acme",
            "?name=notes.txt",
            &[("content-type", "text/plain")],
            PNG,
        ),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json());
    let body = answer.json();
    let id = body["id"].as_str().expect("id").to_string();
    let parsed = Uuid::parse_str(&id).expect("the id is a UUID");
    assert_eq!(parsed.get_version_num(), 4, "the id is random");
    assert_eq!(body["content_type"], "image/png");
    assert_eq!(body["size"], PNG.len());
    assert_eq!(body["url"], format!("/images/{id}"));
    assert_eq!(body["markdown"], format!("![notes.txt](/images/{id})"));

    let stored: Stored = sql_query(
        "SELECT i.content_type, i.backend, i.name, i.uploaded_by, \
                octet_length(b.bytes)::bigint AS stored_bytes \
           FROM org_acme.images i JOIN org_acme.image_bytes b ON b.image_id = i.id \
          WHERE i.id = $1",
    )
    .bind::<diesel::sql_types::Uuid, _>(parsed)
    .get_result(&mut conn)
    .expect("the row and its bytes");
    assert_eq!(stored.content_type, "image/png");
    assert_eq!(stored.backend, "postgres");
    assert_eq!(stored.name, "notes.txt");
    assert_eq!(stored.uploaded_by, ada_id);
    assert_eq!(stored.stored_bytes, PNG.len() as i64);

    // --- a member reads the bytes, with the found type and nosniff -------
    let answer = send(&router, read(&ada, "acme", &format!("/images/{id}"))).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.headers["content-type"], "image/png");
    assert_eq!(answer.headers["x-content-type-options"], "nosniff");
    assert_eq!(answer.headers["cache-control"], "private, max-age=3600");
    assert_eq!(answer.bytes, PNG);

    // --- the session cookie alone is enough, as for an <img> tag ---------
    let answer = send(
        &router,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/images/{id}"))
            .header("host", HOST)
            .header("x-tenant", "acme")
            .header("cookie", format!("kairos_session={ada}"))
            // What a browser sends for an <img> of the page.
            .header("sec-fetch-dest", "image")
            .header("sec-fetch-site", "same-origin")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.bytes, PNG);

    // An upload from the page: the cookie, and the Kairos origin.
    let answer = send(
        &router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/images?name=pasted.png")
            .header("host", HOST)
            .header("x-tenant", "acme")
            .header("cookie", format!("kairos_session={ada}"))
            .header("origin", "https://kairos.test")
            .header("content-type", "image/png")
            .body(Body::from(PNG.to_vec()))
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json());

    // --- no sign-in: no image --------------------------------------------
    let answer = send(
        &router,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/images/{id}"))
            .header("host", HOST)
            .header("x-tenant", "acme")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_ne!(answer.bytes, PNG);
    let answer = send(
        &router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/images")
            .header("host", HOST)
            .header("x-tenant", "acme")
            .body(Body::from(PNG.to_vec()))
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);

    // --- another tenant: no image ----------------------------------------
    // A member of globex asks globex for the image of acme.
    let answer = send(&router, read(&bob, "globex", &format!("/images/{id}"))).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND, "{}", answer.json());
    // A member of globex asks acme.
    let answer = send(&router, read(&bob, "acme", &format!("/images/{id}"))).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.json());
    assert_eq!(error_code(&answer.json()), "MEMBERSHIP_REQUIRED");
    assert_eq!(images_in(&mut conn, "org_globex"), 0);

    // --- an id that no image has -----------------------------------------
    for path in [
        format!("/images/{}", Uuid::new_v4()),
        "/images/not-an-id".to_string(),
    ] {
        let answer = send(&router, read(&ada, "acme", &path)).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(error_code(&answer.json()), "NOT_FOUND");
    }
    // A read takes no query parameter.
    let answer = send(&router, read(&ada, "acme", &format!("/images/{id}?size=2"))).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.json());
    assert_eq!(answer.json()["error"]["details"]["parameter"], "size");

    // --- the same bytes twice: two images --------------------------------
    let again = send(&router, upload(&ada, "acme", "", &[], PNG)).await;
    assert_eq!(again.status, StatusCode::CREATED);
    let again = again.json();
    assert_ne!(again["id"], id.as_str());
    // No name: the alt text is `image`.
    assert_eq!(
        again["markdown"],
        format!("![image](/images/{})", again["id"].as_str().expect("id"))
    );

    // --- each type of the list -------------------------------------------
    for (bytes, media_type) in [
        (JPEG, "image/jpeg"),
        (GIF, "image/gif"),
        (WEBP, "image/webp"),
    ] {
        let answer = send(&router, upload(&ada, "acme", "", &[], bytes)).await;
        assert_eq!(answer.status, StatusCode::CREATED, "{media_type}");
        let body = answer.json();
        assert_eq!(body["content_type"], media_type);
        let got = send(
            &router,
            read(&ada, "acme", body["url"].as_str().expect("url")),
        )
        .await;
        assert_eq!(got.headers["content-type"], media_type);
        assert_eq!(got.bytes, bytes);
    }

    // --- refusals: nothing is stored -------------------------------------
    let before = images_in(&mut conn, "org_acme");

    // An SVG, also when the name and the Content-Type say png.
    let answer = send(
        &router,
        upload(
            &ada,
            "acme",
            "?name=shot.png",
            &[("content-type", "image/png")],
            SVG,
        ),
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let body = answer.json();
    assert_eq!(error_code(&body), "IMAGE_TYPE");
    let message = body["error"]["message"].as_str().expect("message");
    assert!(message.contains("png, jpeg, gif or webp"), "{message}");
    assert!(message.contains("SVG"), "{message}");
    assert_eq!(
        body["error"]["details"]["allowed"],
        json!(["png", "jpeg", "gif", "webp"])
    );

    // A file that is not an image.
    let answer = send(
        &router,
        upload(&ada, "acme", "", &[], b"%PDF-1.7 not an image"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(error_code(&answer.json()), "IMAGE_TYPE");

    // An empty body.
    let answer = send(&router, upload(&ada, "acme", "", &[], b"")).await;
    assert_eq!(
        answer.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        answer.json()
    );
    assert_eq!(error_code(&answer.json()), "VALIDATION");

    // One byte over 512 KB: with no Content-Length, and with it.
    let mut large = PNG.to_vec();
    large.resize(MAX_IMAGE_BYTES + 1, 0);
    let length = large.len().to_string();
    for headers in [vec![], vec![("content-length", length.as_str())]] {
        let answer = send(&router, upload(&ada, "acme", "", &headers, &large)).await;
        assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE, "{headers:?}");
        let body = answer.json();
        assert_eq!(error_code(&body), "IMAGE_TOO_LARGE");
        assert!(
            body["error"]["message"]
                .as_str()
                .expect("message")
                .contains("512 KB"),
            "{body}"
        );
        assert_eq!(body["error"]["details"]["max_bytes"], MAX_IMAGE_BYTES);
    }
    // A body much larger than the limit.
    let mut huge = PNG.to_vec();
    huge.resize(4 * MAX_IMAGE_BYTES, 0);
    let answer = send(&router, upload(&ada, "acme", "", &[], &huge)).await;
    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(&answer.json()), "IMAGE_TOO_LARGE");

    // An unknown query parameter is refused and named.
    let answer = send(&router, upload(&ada, "acme", "?nam=shot.png", &[], PNG)).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.json());
    let body = answer.json();
    assert_eq!(error_code(&body), "VALIDATION");
    assert_eq!(body["error"]["details"]["parameter"], "nam");
    assert_eq!(body["error"]["details"]["allowed"], json!(["name"]));

    assert_eq!(
        images_in(&mut conn, "org_acme"),
        before,
        "a refused upload stores no row"
    );

    // --- an agent key: the scope of the key applies ----------------------
    let agent_key = |body: Value| {
        Request::builder()
            .method(Method::POST)
            .uri("/api/me/agent-keys")
            .header("host", HOST)
            .header("x-tenant", "acme")
            .header("authorization", format!("Bearer {ada}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request")
    };
    // A key with the default scope uploads, as an agent does.
    let answer = send(&router, agent_key(json!({ "name": "writer" }))).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json());
    let writer = answer.json()["key"].as_str().expect("key").to_string();
    let answer = send(
        &router,
        upload(&writer, "acme", "?name=agent.png", &[], PNG),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json());
    // A read-only key reads an image and cannot upload one.
    let answer = send(
        &router,
        agent_key(json!({ "name": "reader", "scope": { "capabilities": [] } })),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json());
    let reader = answer.json()["key"].as_str().expect("key").to_string();
    let answer = send(&router, read(&reader, "acme", &format!("/images/{id}"))).await;
    assert_eq!(answer.status, StatusCode::OK);
    let before_key = images_in(&mut conn, "org_acme");
    let answer = send(&router, upload(&reader, "acme", "", &[], PNG)).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.json());
    assert_eq!(error_code(&answer.json()), "KEY_SCOPE");
    assert_eq!(images_in(&mut conn, "org_acme"), before_key);

    // --- a browser sends no X-Tenant: the tenant of the deployment --------
    // An <img> tag sends the cookie and no header of its own. The tenant
    // comes from the deployment (KAIROS_SINGLE_TENANT, or the host).
    let mut single = base_config(&scratch_url);
    single.local_auth = true;
    single.single_tenant = Some("acme".into());
    let single_pool = TenantPool::new(&scratch_url, 2).await.expect("pool");
    let single_auth = Arc::new(Authenticator::with_static_keys(ISSUER, AUDIENCE, []));
    let single_router = app::router(app::state_with(single, single_pool, single_auth));
    let answer = send(
        &single_router,
        Request::builder()
            .method(Method::GET)
            .uri(format!("/images/{id}"))
            .header("host", HOST)
            .header("cookie", format!("kairos_session={ada}"))
            .header("sec-fetch-dest", "image")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.headers["content-type"], "image/png");
    assert_eq!(answer.bytes, PNG);

    // --- exactly 512 KB passes -------------------------------------------
    let mut full = PNG.to_vec();
    full.resize(MAX_IMAGE_BYTES, 0);
    let answer = send(&router, upload(&ada, "acme", "", &[], &full)).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json());
    assert_eq!(answer.json()["size"], MAX_IMAGE_BYTES);
    let got = send(
        &router,
        read(&ada, "acme", answer.json()["url"].as_str().expect("url")),
    )
    .await;
    assert_eq!(got.bytes.len(), MAX_IMAGE_BYTES);
}
