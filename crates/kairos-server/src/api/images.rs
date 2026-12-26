//! The images that the content of an item shows (KAIROS-T-0822,
//! COLLIERY-I-0730; the rules are KAIROS-A-0091):
//!
//! - `POST /api/images`: the body is the bytes of one image. The answer has
//!   the id of the image and the markdown that shows it.
//! - `GET /images/{id}`: the bytes of the image. The route is outside
//!   `/api`, because the URL is in the content of items and a person reads
//!   it there. It is behind the same auth and tenant checks as `/api`. For
//!   an image that is gone, an `<img>` of a page gets the picture "image
//!   removed" (KAIROS-T-0823).
//!
//! WHO CAN UPLOAD AND READ. Each principal that passes the auth and the
//! tenant check: a person, an agent key, a service account. An image is on
//! no board until the content of an item names it, so no board capability
//! applies (KAIROS-A-0006 has no global capability; KAIROS-A-0091 rules 4
//! and 5). A read needs no more: each member reads each item.
//!
//! HOW MANY. One agent key, or one person with no key, can upload
//! `KAIROS_IMAGE_UPLOAD_LIMIT_PER_HOUR` images in one hour (default 60; 0
//! turns the limit off). Over the limit: 429 `IMAGE_RATE_LIMITED`, and
//! nothing is stored (KAIROS-T-0843).
//!
//! WHAT KAIROS TAKES. A png, jpeg, gif or webp file of
//! [`MAX_IMAGE_BYTES`] at most. Kairos finds the type from the first bytes
//! of the file ([`ImageType::of`]), not from the name or from the
//! `Content-Type` of the request. An SVG file is refused: it can hold a
//! script.
//!
//! WHERE THE BYTES GO. [`crate::image_store`]: the row of the image names
//! its backend. The row is written first, then the bytes. When the backend
//! refuses the bytes, the row is deleted and the upload fails.
//!
//! This is NOT one transaction, unlike each other write of the API
//! ([`crate::api`]): the bytes of an image can be in an object store, which
//! no database transaction covers. A server that stops between the two
//! leaves a row with no bytes. No client has its id (the answer was not
//! sent), a read of it gives 404, and no content names it, so the sweep of
//! the images that are not in use removes it.

use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use diesel::Connection as _;
use kairos_client::types_images::{UploadImageQuery, UploadedImage};
use kairos_core::image_type::{self, ImageType, MAX_IMAGE_BYTES};
use kairos_db::images::NewImage;
use serde_json::json;
use uuid::Uuid;

use crate::app::AppState;
use crate::error::ApiError;
use crate::image_store::ImageStore;
use crate::input::ApiQuery;
use crate::middleware::auth::AuthContext;
use crate::middleware::tenant::TenantContext;

/// How long a browser keeps an image: one hour. The bytes of an id never
/// change, and the answer is `private`: only the browser of the member
/// keeps it. Not longer, so that a deleted image and a signed-out browser
/// do not show it for long.
const CACHE_CONTROL: &str = "private, max-age=3600";

/// The longest wait for the store to keep the bytes of an upload. Below
/// the request timeout of `/api` (30 s by default).
const PUT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// `POST /api/images`.
pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/api/images", post(upload_image))
}

/// `GET /images/{id}`. [`crate::app::router`] puts the auth and the tenant
/// check on it.
pub(crate) fn read_router() -> Router<AppState> {
    Router::new().route("/images/{id}", get(get_image))
}

/// The store of the images of this server.
fn store(state: &AppState) -> ImageStore {
    ImageStore::of(state)
}

/// An image in the OpenAPI document: the bytes of a png, jpeg, gif or webp
/// file.
#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
pub struct ImageFile(#[allow(dead_code)] Vec<u8>);

/// The names of the types, for a refusal.
fn type_names() -> Vec<&'static str> {
    ImageType::ALL.into_iter().map(ImageType::name).collect()
}

fn too_large() -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "IMAGE_TOO_LARGE",
        format!(
            "The image is larger than 512 KB. Kairos takes an image of {MAX_IMAGE_BYTES} bytes \
             at most. Make the image smaller, then send it again."
        ),
    )
    .with_details(json!({ "field": "body", "max_bytes": MAX_IMAGE_BYTES }))
}

fn not_an_image() -> ApiError {
    ApiError::new(
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "IMAGE_TYPE",
        "The body is not a png, jpeg, gif or webp image. Kairos reads the type from the first \
         bytes of the file, not from its name. Kairos does not take an SVG file.",
    )
    .with_details(json!({ "field": "body", "allowed": type_names() }))
}

/// 429 `IMAGE_RATE_LIMITED` (KAIROS-T-0843): the uploader sent `limit`
/// images in the last hour.
fn rate_limited(limit: u32, retry_after: i64) -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "IMAGE_RATE_LIMITED",
        format!(
            "You uploaded {limit} images in the last hour. That is the limit for each agent \
             key (a person with no key counts as one). Kairos stored nothing. Send the image \
             again after {retry_after} seconds."
        ),
    )
    .with_details(json!({
        "limit": limit,
        "window_secs": kairos_db::images::UPLOAD_WINDOW.num_seconds(),
        "retry_after_secs": retry_after,
    }))
}

fn no_image(id: &str) -> ApiError {
    ApiError::not_found(format!("No image has the id {id:?}."))
        .with_details(json!({ "field": "id" }))
}

/// The picture that a page shows in the place of an image that is gone
/// (KAIROS-T-0823, KAIROS-A-0091 rule 8): the words "image removed". Kairos
/// makes this SVG itself, so the rule against an uploaded SVG does not
/// apply.
const REMOVED_SVG: &str = concat!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="180" height="40" viewBox="0 0 180 40" "##,
    r##"role="img" aria-label="image removed">"##,
    r##"<rect x="0.5" y="0.5" width="179" height="39" rx="4" fill="none" stroke="#888" "##,
    r##"stroke-dasharray="4 3"/>"##,
    r##"<text x="90" y="25" text-anchor="middle" font-family="system-ui, sans-serif" "##,
    r##"font-size="14" fill="#888">image removed</text></svg>"##,
);

/// Does the request come from an `<img>` of a page? A browser sends
/// `Sec-Fetch-Dest: image`, and an `Accept` that starts with an image type.
fn for_an_img_tag(headers: &HeaderMap) -> bool {
    let value = |name: header::HeaderName| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.trim().to_ascii_lowercase())
    };
    value(header::HeaderName::from_static("sec-fetch-dest")).is_some_and(|dest| dest == "image")
        || value(header::ACCEPT).is_some_and(|accept| accept.starts_with("image/"))
}

/// The answer for an id with the correct form that no image has. The status
/// is 404 in each case. An id with a wrong form always gets the error
/// envelope: no image had it.
/// An `<img>` of a page gets the picture "image removed": a browser draws
/// the body of the answer, so an old version of an item whose image is gone
/// shows the words and not a broken image. Each other client gets the error
/// envelope.
fn missing(headers: &HeaderMap, id: &str) -> Result<Response, ApiError> {
    if !for_an_img_tag(headers) {
        return Err(no_image(id));
    }
    Ok((
        StatusCode::NOT_FOUND,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("image/svg+xml"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            // The id can get no image later, but a browser must not keep
            // the picture in the place of an answer of another server.
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        REMOVED_SVG,
    )
        .into_response())
}

/// Read the body, and stop when it is larger than the limit.
async fn read_body(headers: &HeaderMap, body: Body) -> Result<Bytes, ApiError> {
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if declared.is_some_and(|length| length > MAX_IMAGE_BYTES as u64) {
        return Err(too_large());
    }
    // One byte more than the limit: a body of that length is too large,
    // and the read stops there.
    match axum::body::to_bytes(body, MAX_IMAGE_BYTES + 1).await {
        Ok(bytes) if bytes.len() > MAX_IMAGE_BYTES => Err(too_large()),
        Ok(bytes) => Ok(bytes),
        // The read stops with an error when the body has more bytes than
        // the limit of the read.
        Err(error) if is_length_limit(&error) => Err(too_large()),
        // Each other failure: the client stopped, or the connection broke.
        Err(error) => {
            tracing::debug!(%error, "the body of an image upload did not arrive");
            Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION",
                "The server did not get the full body. Send the image again.",
            )
            .with_details(json!({ "field": "body" })))
        }
    }
}

/// Did the read of a body stop at its length limit?
fn is_length_limit(error: &axum::Error) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = cause {
        if e.to_string().contains("length limit exceeded") {
            return true;
        }
        cause = e.source();
    }
    false
}

/// Send one image. The body is the bytes of a png, jpeg, gif or webp file
/// of 512 KB at most. Kairos finds the type from the first bytes of the
/// file and ignores the `Content-Type` of the request. The answer has the
/// markdown that shows the image: write it into the content of a task, a
/// document or an ADR. `GET /images/{id}` then gives the bytes to each
/// signed-in member of the organization.
#[utoipa::path(
    post,
    path = "/api/images",
    tag = "images",
    params(UploadImageQuery),
    request_body(content = ImageFile, content_type = "application/octet-stream", description = "The bytes of a png, jpeg, gif or webp file"),
    responses(
        (status = 201, description = "Stored", body = UploadedImage),
        (status = 413, description = "The image is larger than 512 KB (IMAGE_TOO_LARGE)", body = kairos_client::types::ErrorEnvelope),
        (status = 415, description = "The body is not a png, jpeg, gif or webp image (IMAGE_TYPE)", body = kairos_client::types::ErrorEnvelope),
        (status = 422, description = "The body is empty", body = kairos_client::types::ErrorEnvelope),
        (status = 429, description = "The uploader is at the limit of one hour; nothing is stored (IMAGE_RATE_LIMITED)", body = kairos_client::types::ErrorEnvelope),
        (status = 503, description = "The store of the images did not answer; nothing is stored (IMAGE_STORE_UNAVAILABLE)", body = kairos_client::types::ErrorEnvelope),
    ),
)]
pub(crate) async fn upload_image(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Extension(tenant): Extension<TenantContext>,
    ApiQuery(query): ApiQuery<UploadImageQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let bytes = read_body(&headers, body).await?;
    if bytes.is_empty() {
        return Err(ApiError::validation(
            "The body is empty. Send the bytes of the image as the body.",
        )
        .with_details(json!({ "field": "body" })));
    }
    let Some(kind) = ImageType::of(&bytes) else {
        return Err(not_an_image());
    };
    let name = image_type::alt_text(query.name.as_deref().unwrap_or_default());
    let id = Uuid::new_v4();
    let size = bytes.len();
    let store = store(&state);
    let backend = store.for_new();

    let (user, agent_key) = (auth.user_id, auth.agent_key);
    let limit = state.config.image_upload_limit_per_hour;
    let backend_name = backend.name();
    let row_name = name.clone();
    state
        .blocking
        .run(&tenant.slug, move |conn| {
            // KAIROS-A-0063 rules 6 and 7: a write that needs no board
            // capability needs `member` in the scope of an agent key.
            if let Some(refusal) = ApiError::outside_key_scope(kairos_core::abac::MEMBER, None) {
                return Err(refusal);
            }
            // KAIROS-T-0843: the rate limit, for the agent key of the
            // request and the keys that it replaced, or for the person.
            let key_chain = crate::api::notifications::reader_for(conn, user, agent_key)?
                .from_key()
                .map(|key| key.chain)
                .unwrap_or_default();
            kairos_db::images::insert_limited(
                conn,
                &NewImage {
                    id,
                    content_type: kind.media_type(),
                    size_bytes: size as i32,
                    name: &row_name,
                    uploaded_by: user,
                    agent_key_id: agent_key,
                    backend: backend_name,
                },
                &key_chain,
                limit,
            )
            .map_err(|e| match e {
                kairos_db::images::InsertError::RateLimited { limit, retry_after } => {
                    rate_limited(limit, retry_after)
                }
                kairos_db::images::InsertError::Database(e) => ApiError::internal(e),
            })
        })
        .await?;
    // KAIROS-T-0825: an object store that does not answer must not hold the
    // request until the request timeout: the handler would stop there, and
    // the row would stay with no bytes.
    let put = match tokio::time::timeout(PUT_TIMEOUT, backend.put(&tenant.slug, id, bytes)).await {
        Ok(result) => result,
        Err(_) => Err(crate::image_store::unavailable(format!(
            "the put of the image {id} had no answer after {} s",
            PUT_TIMEOUT.as_secs()
        ))),
    };
    if let Err(error) = put {
        // No row without its bytes: a later read would find nothing. A put
        // that failed late can still arrive in an object store, so the
        // sweep gets a record of it.
        let removed = state
            .blocking
            .run(&tenant.slug, move |conn| {
                conn.transaction::<_, diesel::result::Error, _>(|conn| {
                    kairos_db::images::delete(conn, id)?;
                    kairos_db::images::record_removal(conn, id, backend_name)
                })
                .map_err(ApiError::internal)
            })
            .await;
        if let Err(e) = removed {
            tracing::warn!(image = %id, error = ?e, "the row of an image with no bytes stays");
        }
        return Err(error);
    }

    let id = id.to_string();
    Ok((
        StatusCode::CREATED,
        Json(UploadedImage {
            url: image_type::image_path(&id),
            markdown: image_type::image_markdown(&name, &id),
            id,
            content_type: kind.media_type().to_string(),
            size: size as i64,
        }),
    )
        .into_response())
}

/// The bytes of one image, with the media type that Kairos found at the
/// upload. Each signed-in member of the organization can read it. An id
/// that no image has gets 404: the picture "image removed" for an `<img>`
/// of a page, the error envelope for each other client ([`missing`]).
pub(crate) async fn get_image(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // The form with hyphens only: the form of the answer of the upload, and
    // the form that the use of an image is found by (the migration
    // `2026-12-25-000200_image_uses`). Another form of the same id is not
    // an image, so that no URL shows an image that Kairos sees as not in
    // use.
    let image_id = match Uuid::parse_str(&id) {
        Ok(image_id) if id.len() == 36 => image_id,
        _ => return Err(no_image(&id)),
    };
    let row = state
        .blocking
        .run(&tenant.slug, move |conn| {
            kairos_db::images::find(conn, image_id).map_err(ApiError::internal)
        })
        .await?;
    let Some(row) = row else {
        return missing(&headers, &id);
    };
    // The stored type is one of the list (the CHECK of the table). A row
    // with another type is not served.
    let Some(kind) = ImageType::from_media_type(&row.content_type) else {
        return Err(ApiError::internal(format!(
            "the image {image_id} has the type {:?}",
            row.content_type
        )));
    };
    let store = store(&state);
    // KAIROS-T-0825: the image is in a store that this server does not
    // have (KAIROS_IMAGES_STORE was set, and is not set here).
    let Some(backend) = store.named(&row.backend) else {
        return Err(crate::image_store::unavailable(format!(
            "the image {image_id} is in the backend {:?}, which this server does not have: \
             set KAIROS_IMAGES_STORE as it was",
            row.backend
        )));
    };
    let Some(bytes) = backend.get(&tenant.slug, image_id).await? else {
        tracing::warn!(image = %image_id, backend = %row.backend, "an image has a row and no bytes");
        return missing(&headers, &id);
    };
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(kind.media_type()),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static(CACHE_CONTROL),
            ),
        ],
        bytes,
    )
        .into_response())
}
