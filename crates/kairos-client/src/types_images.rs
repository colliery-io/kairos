//! Image DTOs (KAIROS-T-0822, COLLIERY-I-0730): an image that the content
//! of an item shows.
//!
//! The image itself goes over the wire as bytes, not as JSON: the body of
//! `POST /api/images`, and the answer of `GET /images/{id}`.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The largest image that the server takes: 512 KB. The same value as
/// `kairos_core::image_type::MAX_IMAGE_BYTES` (a test of the server keeps
/// the two equal): a client refuses a larger file before it sends it.
pub const MAX_IMAGE_BYTES: usize = 512 * 1024;

/// Query of `POST /api/images`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct UploadImageQuery {
    /// The name of the image, for the alt text of the markdown: the name of
    /// the file, for example. Default `image`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The answer to `POST /api/images`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UploadedImage {
    /// The id of the image.
    pub id: String,
    /// The path of the image on the Kairos host: `/images/<id>`.
    pub url: String,
    /// The markdown that shows the image: `![name](/images/<id>)`. Write it
    /// into the content of a task, a document or an ADR.
    pub markdown: String,
    /// The media type that Kairos found from the bytes: `image/png`,
    /// `image/jpeg`, `image/gif` or `image/webp`.
    pub content_type: String,
    /// The size of the image, in bytes.
    pub size: i64,
}
