//! The images that the content of an item shows (KAIROS-T-0822,
//! COLLIERY-I-0730; the rules are KAIROS-A-0091):
//!
//! - `POST /api/images`: the body is the bytes of one image. The answer has
//!   the id of the image and the markdown that shows it.
//! - `GET /images/{id}`: the bytes of the image. The route is outside
//!   `/api`, because the URL is in the content of items and a person reads
//!   it there. It is behind the same auth and tenant checks as `/api`.
//!
//! WHO CAN UPLOAD AND READ. Each principal that passes the auth and the
//! tenant check: a person, an agent key, a service account. An image is on
//! no board until the content of an item names it, so no board capability
//! applies (KAIROS-A-0006 has no global capability; KAIROS-A-0091 rules 4
//! and 5). A read needs no more: each member reads each item.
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
    ImageStore::postgres(state.blocking.clone())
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

fn no_image(id: &str) -> ApiError {
    ApiError::not_found(format!("No image has the id {id:?}."))
        .with_details(json!({ "field": "id" }))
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

    let user = auth.user_id;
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
            kairos_db::images::insert(
                conn,
                &NewImage {
                    id,
                    content_type: kind.media_type(),
                    size_bytes: size as i32,
                    name: &row_name,
                    uploaded_by: user,
                    backend: backend_name,
                },
            )
            .map_err(ApiError::internal)
        })
        .await?;
    if let Err(error) = backend.put(&tenant.slug, id, bytes).await {
        // No row without its bytes: a later read would find nothing.
        let removed = state
            .blocking
            .run(&tenant.slug, move |conn| {
                kairos_db::images::delete(conn, id).map_err(ApiError::internal)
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
/// upload. Each signed-in member of the organization can read it.
pub(crate) async fn get_image(
    State(state): State<AppState>,
    Extension(tenant): Extension<TenantContext>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let Ok(image_id) = Uuid::parse_str(&id) else {
        return Err(no_image(&id));
    };
    let row = state
        .blocking
        .run(&tenant.slug, move |conn| {
            kairos_db::images::find(conn, image_id).map_err(ApiError::internal)
        })
        .await?;
    let Some(row) = row else {
        return Err(no_image(&id));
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
    let Some(backend) = store.named(&row.backend) else {
        return Err(ApiError::internal(format!(
            "the image {image_id} is in the backend {:?}, which this server does not have",
            row.backend
        )));
    };
    let Some(bytes) = backend.get(&tenant.slug, image_id).await? else {
        tracing::warn!(image = %image_id, backend = %row.backend, "an image has a row and no bytes");
        return Err(no_image(&id));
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
