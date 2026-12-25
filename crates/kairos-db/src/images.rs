//! The images that the content of an item shows (KAIROS-T-0822,
//! COLLIERY-I-0730; the decision is KAIROS-A-0091).
//!
//! One row of `images` for each uploaded image. The bytes are not in that
//! row: the row names the backend that holds them ([`POSTGRES`] or
//! [`OBJECT_STORE`]). The bytes of the backend `postgres` are in
//! `image_bytes`, so a read of `images` reads no bytes, and a `pg_dump` of
//! the tenant has them.
//!
//! Each upload is a row of its own, also when its bytes are the bytes of
//! another image: no row shares its bytes, so a delete of one image cannot
//! take the bytes of another.
//!
//! A tenant is a schema, so a row has no tenant column: the connection
//! chooses the tenant.

use chrono::{DateTime, Utc};
use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::result::Error as DieselError;
use diesel::sql_query;
use diesel::sql_types::{Bytea, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use uuid::Uuid;

/// The backend whose bytes are in `image_bytes`.
pub const POSTGRES: &str = "postgres";

/// The backend whose bytes are in the object store of the deployment.
pub const OBJECT_STORE: &str = "object_store";

/// A new image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewImage<'a> {
    /// The id: random, so that no person can guess the URL of an image.
    pub id: Uuid,
    /// The media type that Kairos found from the bytes.
    pub content_type: &'a str,
    pub size_bytes: i32,
    /// The name for the alt text.
    pub name: &'a str,
    pub uploaded_by: Uuid,
    /// [`POSTGRES`] or [`OBJECT_STORE`].
    pub backend: &'a str,
}

/// One image, without its bytes.
#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct Image {
    #[diesel(sql_type = SqlUuid)]
    pub id: Uuid,
    #[diesel(sql_type = Text)]
    pub content_type: String,
    #[diesel(sql_type = Integer)]
    pub size_bytes: i32,
    #[diesel(sql_type = Text)]
    pub name: String,
    #[diesel(sql_type = SqlUuid)]
    pub uploaded_by: Uuid,
    #[diesel(sql_type = Timestamptz)]
    pub uploaded_at: DateTime<Utc>,
    /// When the image last left the content of an item. `None`: it never
    /// left one. The time counts only for an image that is not in use: one
    /// with no row in `image_uses` (KAIROS-T-0823, KAIROS-A-0091 rule 7).
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub last_used_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Text)]
    pub backend: String,
}

const COLUMNS: &str =
    "id, content_type, size_bytes, name, uploaded_by, uploaded_at, last_used_at, backend";

/// Write the row of a new image. The bytes are not written here: the
/// backend of the row takes them ([`put_bytes`] for [`POSTGRES`]).
pub fn insert(conn: &mut PgConnection, image: &NewImage<'_>) -> Result<Image, DieselError> {
    sql_query(format!(
        "INSERT INTO images (id, content_type, size_bytes, name, uploaded_by, backend) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING {COLUMNS}"
    ))
    .bind::<SqlUuid, _>(image.id)
    .bind::<Text, _>(image.content_type)
    .bind::<Integer, _>(image.size_bytes)
    .bind::<Text, _>(image.name)
    .bind::<SqlUuid, _>(image.uploaded_by)
    .bind::<Text, _>(image.backend)
    .get_result(conn)
}

/// The image `id`, when there is one.
pub fn find(conn: &mut PgConnection, id: Uuid) -> Result<Option<Image>, DieselError> {
    sql_query(format!("SELECT {COLUMNS} FROM images WHERE id = $1"))
        .bind::<SqlUuid, _>(id)
        .get_result(conn)
        .optional()
}

/// Delete the row of the image `id`, and its bytes in `image_bytes` with
/// it. The bytes of another backend stay: the caller deletes them there.
/// Returns whether there was a row.
pub fn delete(conn: &mut PgConnection, id: Uuid) -> Result<bool, DieselError> {
    let rows = sql_query("DELETE FROM images WHERE id = $1")
        .bind::<SqlUuid, _>(id)
        .execute(conn)?;
    Ok(rows > 0)
}

/// Keep the bytes of the image `id` in `image_bytes` (the backend
/// [`POSTGRES`]). The row of the image must be there.
pub fn put_bytes(conn: &mut PgConnection, id: Uuid, bytes: &[u8]) -> Result<(), DieselError> {
    sql_query(
        "INSERT INTO image_bytes (image_id, bytes) VALUES ($1, $2) \
         ON CONFLICT (image_id) DO UPDATE SET bytes = EXCLUDED.bytes",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<Bytea, _>(bytes)
    .execute(conn)?;
    Ok(())
}

#[derive(QueryableByName)]
struct BytesRow {
    #[diesel(sql_type = Bytea)]
    bytes: Vec<u8>,
}

/// The bytes of the image `id` in `image_bytes`, when they are there.
pub fn get_bytes(conn: &mut PgConnection, id: Uuid) -> Result<Option<Vec<u8>>, DieselError> {
    let row: Option<BytesRow> = sql_query("SELECT bytes FROM image_bytes WHERE image_id = $1")
        .bind::<SqlUuid, _>(id)
        .get_result(conn)
        .optional()?;
    Ok(row.map(|r| r.bytes))
}

/// Delete the bytes of the image `id` from `image_bytes`. The row of the
/// image stays.
pub fn delete_bytes(conn: &mut PgConnection, id: Uuid) -> Result<(), DieselError> {
    sql_query("DELETE FROM image_bytes WHERE image_id = $1")
        .bind::<SqlUuid, _>(id)
        .execute(conn)?;
    Ok(())
}
