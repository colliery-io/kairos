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
    /// The agent key of the upload; `None`: a person with no key.
    pub agent_key_id: Option<Uuid>,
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
        "INSERT INTO images (id, content_type, size_bytes, name, uploaded_by, backend, \
                             agent_key_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING {COLUMNS}"
    ))
    .bind::<SqlUuid, _>(image.id)
    .bind::<Text, _>(image.content_type)
    .bind::<Integer, _>(image.size_bytes)
    .bind::<Text, _>(image.name)
    .bind::<SqlUuid, _>(image.uploaded_by)
    .bind::<Text, _>(image.backend)
    .bind::<Nullable<SqlUuid>, _>(image.agent_key_id)
    .get_result(conn)
}

/// The window of the rate limit of uploads.
pub const UPLOAD_WINDOW: chrono::Duration = chrono::Duration::hours(1);

/// Why [`insert_limited`] wrote no row.
#[derive(Debug)]
pub enum InsertError {
    /// The uploader sent `limit` images in the last hour. The next one can
    /// go after `retry_after` seconds.
    RateLimited {
        limit: u32,
        retry_after: i64,
    },
    Database(DieselError),
}

impl From<DieselError> for InsertError {
    fn from(e: DieselError) -> Self {
        InsertError::Database(e)
    }
}

#[derive(QueryableByName)]
struct UploadWindow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    total: i64,
    /// The seconds until the oldest image of the window leaves it.
    #[diesel(sql_type = Nullable<diesel::sql_types::Double>)]
    retry_after: Option<f64>,
}

/// [`insert`] under the rate limit of uploads (KAIROS-T-0843, KAIROS-A-0091):
/// `limit` is the most images of one uploader in one hour, and 0 is no
/// limit. The uploader is an agent key with the keys that it replaced
/// (`key_chain`, as for a notice), or the person with no key when
/// `key_chain` is empty.
///
/// The count is of the rows of `images`: an upload that Kairos refused
/// wrote no row and does not count, and an image that the sweep deleted in
/// the hour no longer counts.
///
/// One transaction: a lock for the uploader, the count, the insert. So two
/// uploads of one uploader at the same time cannot both pass the last
/// place of the hour. The count has no upper time and uses the clock of
/// the database, as `uploaded_at` does: an upload that waited for the lock
/// counts the row of the upload that had it, also when that row is newer
/// than the start of this request, and a server clock that differs from
/// the database clock changes nothing.
///
/// Not covered: during the grace of a key rotation, the old key counts its
/// own images only, and the new key counts the images of the two. The
/// notice limit has the same rule.
pub fn insert_limited(
    conn: &mut PgConnection,
    image: &NewImage<'_>,
    key_chain: &[Uuid],
    limit: u32,
) -> Result<Image, InsertError> {
    conn.transaction(|conn| {
        if limit > 0 {
            let lock = match key_chain.iter().min() {
                Some(key) => format!("image-upload:key:{key}"),
                None => format!("image-upload:user:{}", image.uploaded_by),
            };
            sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind::<Text, _>(&lock)
                .execute(conn)?;
            let seen: UploadWindow = sql_query(
                "SELECT count(*) AS total, \
                        extract(epoch FROM min(uploaded_at) + make_interval(secs => $3) \
                                           - clock_timestamp())::float8 AS retry_after \
                   FROM images \
                  WHERE uploaded_at > clock_timestamp() - make_interval(secs => $3) \
                    AND (CASE WHEN cardinality($2) > 0 THEN agent_key_id = ANY($2) \
                              ELSE uploaded_by = $1 AND agent_key_id IS NULL END)",
            )
            .bind::<SqlUuid, _>(image.uploaded_by)
            .bind::<diesel::sql_types::Array<SqlUuid>, _>(key_chain)
            .bind::<diesel::sql_types::Double, _>(UPLOAD_WINDOW.num_seconds() as f64)
            .get_result(conn)?;
            if seen.total >= i64::from(limit) {
                return Err(InsertError::RateLimited {
                    limit,
                    retry_after: seen.retry_after.map_or(1, |secs| secs.ceil() as i64).max(1),
                });
            }
        }
        Ok(insert(conn, image)?)
    })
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

// ---------------------------------------------------------------------------
// The delete of the images that are not in use (KAIROS-T-0824)
// ---------------------------------------------------------------------------

/// An image that a sweep or a purge removed: its row is gone, and its bytes
/// in `image_bytes` with it. The bytes of another backend are still there,
/// and a row of `image_removals` says so ([`pending_removals`]).
#[derive(Debug, Clone, PartialEq, Eq, QueryableByName)]
pub struct RemovedImage {
    #[diesel(sql_type = SqlUuid)]
    pub id: Uuid,
    /// [`POSTGRES`] or [`OBJECT_STORE`].
    #[diesel(sql_type = Text)]
    pub backend: String,
}

#[derive(QueryableByName)]
struct Locked {
    #[diesel(sql_type = Text)]
    backend: String,
    #[diesel(sql_type = Timestamptz)]
    idle_since: DateTime<Utc>,
}

#[derive(QueryableByName)]
struct InUse {
    #[diesel(sql_type = diesel::sql_types::Bool)]
    used: bool,
}

#[derive(QueryableByName)]
struct ImageId {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

/// Delete the image `id` when it is not in use (KAIROS-A-0091 rules 7 and
/// 8). With `idle_before`, also only when its last use (or its upload, for
/// an image that no content named) is before that time. `None`: the image
/// stays, or there is no such image.
///
/// A write of content can put the image back at the same time. So the
/// order is: lock the row of the image (`FOR UPDATE`), then read its uses
/// in a NEW statement, then delete. The trigger of a write reads the image
/// `FOR KEY SHARE` before it adds a use, so one of the two waits for the
/// other: a write that came first has its use committed before the read
/// here, and a write that comes second finds no image. A single
/// `DELETE … WHERE NOT EXISTS` does not do this: it reads the uses before
/// it waits for the lock.
///
/// The row goes first, and the bytes of a backend other than Postgres go
/// later: the same transaction writes a row of `image_removals`, and the
/// pass `image-sweep` deletes the bytes and then that row. With the bytes
/// first, a write that puts the image back between the two steps would
/// leave an image with no bytes.
pub fn delete_if_unused(
    conn: &mut PgConnection,
    id: Uuid,
    idle_before: Option<DateTime<Utc>>,
) -> Result<Option<RemovedImage>, DieselError> {
    conn.transaction(|conn| {
        let locked: Option<Locked> = sql_query(
            "SELECT backend, coalesce(last_used_at, uploaded_at) AS idle_since \
               FROM images WHERE id = $1 FOR UPDATE",
        )
        .bind::<SqlUuid, _>(id)
        .get_result(conn)
        .optional()?;
        let Some(locked) = locked else {
            return Ok(None);
        };
        if idle_before.is_some_and(|before| locked.idle_since >= before) {
            return Ok(None);
        }
        let in_use: InUse =
            sql_query("SELECT EXISTS (SELECT 1 FROM image_uses WHERE image_id = $1) AS used")
                .bind::<SqlUuid, _>(id)
                .get_result(conn)?;
        if in_use.used {
            return Ok(None);
        }
        // `image_bytes` goes with the row (ON DELETE CASCADE).
        delete(conn, id)?;
        record_removal(conn, id, &locked.backend)?;
        Ok(Some(RemovedImage {
            id,
            backend: locked.backend,
        }))
    })
}

/// The images that the current content of the item names.
pub fn used_by_item(conn: &mut PgConnection, item_id: Uuid) -> Result<Vec<Uuid>, DieselError> {
    let rows: Vec<ImageId> =
        sql_query("SELECT image_id AS id FROM image_uses WHERE item_id = $1 ORDER BY image_id")
            .bind::<SqlUuid, _>(item_id)
            .load(conn)?;
    Ok(rows.into_iter().map(|row| row.id).collect())
}

/// Delete each image of the tenant of the connection that is not in use and
/// whose last use (or upload) is before `idle_before`. Each image is a
/// transaction of its own ([`delete_if_unused`]), so a failure keeps the
/// images that the run removed before it. `progress` runs for each image.
/// Returns the number of images that it removed.
pub fn sweep_unused(
    conn: &mut PgConnection,
    idle_before: DateTime<Utc>,
    progress: &mut dyn FnMut(),
) -> Result<u64, DieselError> {
    let candidates: Vec<ImageId> = sql_query(
        "SELECT i.id FROM images i \
          WHERE coalesce(i.last_used_at, i.uploaded_at) < $1 \
            AND NOT EXISTS (SELECT 1 FROM image_uses u WHERE u.image_id = i.id) \
          ORDER BY i.id",
    )
    .bind::<Timestamptz, _>(idle_before)
    .load(conn)?;
    let mut removed = 0;
    for candidate in candidates {
        progress();
        if delete_if_unused(conn, candidate.id, Some(idle_before))?.is_some() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Record that the backend `backend` can hold bytes of the image `id`,
/// whose row is gone: the pass `image-sweep` deletes them. For a put that
/// failed after the row was written (KAIROS-T-0825): a put that timed out
/// can still arrive in the store.
pub fn record_removal(conn: &mut PgConnection, id: Uuid, backend: &str) -> Result<(), DieselError> {
    if backend == POSTGRES {
        return Ok(());
    }
    sql_query(
        "INSERT INTO image_removals (image_id, backend) VALUES ($1, $2) \
         ON CONFLICT (image_id) DO NOTHING",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<Text, _>(backend)
    .execute(conn)?;
    Ok(())
}

/// The removed images of the tenant of the connection whose bytes a
/// backend other than Postgres still holds, oldest first.
pub fn pending_removals(conn: &mut PgConnection) -> Result<Vec<RemovedImage>, DieselError> {
    sql_query("SELECT image_id AS id, backend FROM image_removals ORDER BY removed_at, image_id")
        .load(conn)
}

/// The bytes of the removed image `id` are gone from its backend: forget
/// it.
pub fn clear_removal(conn: &mut PgConnection, id: Uuid) -> Result<(), DieselError> {
    sql_query("DELETE FROM image_removals WHERE image_id = $1")
        .bind::<SqlUuid, _>(id)
        .execute(conn)?;
    Ok(())
}

/// What one run of [`sweep_pass`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SweepOutcome {
    /// The images that the run removed, in each tenant.
    pub removed: u64,
    /// For each tenant with some: the removed images whose bytes a backend
    /// other than Postgres still holds. From this run, from a purge, and
    /// from an earlier run whose backend failed.
    pub pending: Vec<(String, Vec<RemovedImage>)>,
    /// The tenants whose sweep failed, each with the error. The other
    /// tenants are done.
    pub failed: Vec<(String, String)>,
}

/// The sweep of each tenant (KAIROS-T-0824): [`sweep_unused`] with
/// `idle_before` = `now` minus `days` days, in the schema of each tenant,
/// then [`pending_removals`]. A tenant that fails (a schema that did not
/// migrate) does not stop the tenants after it: [`SweepOutcome::failed`]
/// names it.
pub fn sweep_pass(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    days: i64,
    progress: &mut dyn FnMut(),
) -> Result<SweepOutcome, crate::tenant::TenantError> {
    let idle_before = now - chrono::Duration::days(days);
    let mut outcome = SweepOutcome::default();
    for tenant_info in crate::tenant::list_tenants(conn)? {
        progress();
        if !tenant_info.schema_exists {
            continue;
        }
        let schema = crate::tenant::tenant_schema_name(&tenant_info.slug);
        sql_query(format!("SET search_path TO \"{schema}\"")).execute(conn)?;
        let result = sweep_unused(conn, idle_before, progress)
            .and_then(|removed| Ok((removed, pending_removals(conn)?)));
        let reset = sql_query("SET search_path TO DEFAULT").execute(conn);
        match result {
            Ok((removed, pending)) => {
                outcome.removed += removed;
                if !pending.is_empty() {
                    outcome.pending.push((tenant_info.slug.clone(), pending));
                }
            }
            Err(e) => outcome
                .failed
                .push((tenant_info.slug.clone(), e.to_string())),
        }
        reset?;
    }
    Ok(outcome)
}

/// Forget the removed images `ids` of the tenant `slug`: their bytes are
/// gone from their backend ([`clear_removal`] for each).
pub fn clear_removals(
    conn: &mut PgConnection,
    slug: &str,
    ids: &[Uuid],
) -> Result<(), DieselError> {
    let schema = crate::tenant::tenant_schema_name(slug);
    sql_query(format!("SET search_path TO \"{schema}\"")).execute(conn)?;
    let result = ids.iter().try_for_each(|id| clear_removal(conn, *id));
    let reset = sql_query("SET search_path TO DEFAULT").execute(conn);
    result?;
    reset?;
    Ok(())
}
