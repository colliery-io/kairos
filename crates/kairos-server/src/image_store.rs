//! The store of the bytes of the images (KAIROS-T-0822, COLLIERY-I-0730;
//! KAIROS-A-0091 rule 6).
//!
//! One interface, [`ImageBackend`], with put, get and delete. The row of an
//! image (`kairos_db::images`) names the backend that holds its bytes, so a
//! deployment can have images in more than one backend, and a read finds
//! each of them.
//!
//! Two backends:
//!
//! - Postgres ([`PostgresImages`]): the bytes are in the table `image_bytes`
//!   of the tenant. It always exists, so a deployment with no object store
//!   works, and the `pg_dump` of the deployment has the images.
//! - the object store ([`ObjectImages`], KAIROS-T-0825): an S3 bucket, when
//!   `KAIROS_IMAGES_STORE=s3`. It then takes each NEW image. An image that
//!   was in Postgres before stays there and still reads: no image moves.
//!   The operator backs up the bucket; `pg_dump` has only the rows.
//!
//! The setting is the same on each server that serves the API, and it stays
//! set while the bucket has images. A server with no object store cannot
//! read an image of the bucket ([`unavailable`]), and its sweep keeps the
//! record of the objects that it cannot delete (`image_removals`) for a
//! server that has the store.
//!
//! The key of an image in the bucket is
//!
//! ```text
//! <prefix>/<tenant slug>/<image id>
//! ```
//!
//! The prefix is `KAIROS_IMAGES_S3_PREFIX`, and `images` when it is not
//! set: a bucket that the deployment shares with the docs sites or the
//! archives then keeps the images under a prefix of their own, and a
//! lifecycle rule of one does not remove the other.

use std::sync::Arc;

use axum::body::Bytes;
use futures_util::future::BoxFuture;
use object_store::path::Path as StorePath;
use object_store::{ObjectStore, PutPayload};
use uuid::Uuid;

use crate::blocking::BlockingTenantPool;
use crate::config::ConfigError;
use crate::error::ApiError;
use crate::site_store::{StoreConfig, StoreError};

/// The key prefix of the images in a bucket when `KAIROS_IMAGES_S3_PREFIX`
/// is not set.
pub const DEFAULT_PREFIX: &str = "images";

const IMAGES_S3: crate::site_store::S3Vars = crate::site_store::S3Vars {
    bucket: "KAIROS_IMAGES_S3_BUCKET",
    bucket_hint: "set it to the bucket of the images when KAIROS_IMAGES_STORE=s3",
    prefix: "KAIROS_IMAGES_S3_PREFIX",
    endpoint: "KAIROS_IMAGES_S3_ENDPOINT",
    region: "KAIROS_IMAGES_S3_REGION",
};

/// The settings of the image store (`KAIROS_IMAGES_*`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageSettings {
    /// The object store of the new images. `None`: Postgres keeps each
    /// image.
    pub store: Option<StoreConfig>,
}

/// Read `KAIROS_IMAGES_STORE` and the variables of its backend. Unset, or
/// `postgres`: no object store. `s3`: `KAIROS_IMAGES_S3_BUCKET`, and the
/// optional `KAIROS_IMAGES_S3_PREFIX` (default [`DEFAULT_PREFIX`]),
/// `KAIROS_IMAGES_S3_ENDPOINT` and `KAIROS_IMAGES_S3_REGION`; the
/// credentials come from the standard AWS variables or the instance role.
/// An unknown value or a missing variable stops the server and names the
/// variable.
///
/// There is no `disk` store, as the docs sites have: with no bucket,
/// Postgres keeps the images, and the database dump has them.
pub fn parse_settings(get: &impl Fn(&str) -> Option<String>) -> Result<ImageSettings, ConfigError> {
    let store = match get("KAIROS_IMAGES_STORE").map(|v| v.trim().to_ascii_lowercase()) {
        None => None,
        Some(kind) if kind.is_empty() || kind == "postgres" => None,
        Some(kind) if kind == "s3" => {
            let mut config = crate::site_store::s3_settings(get, &IMAGES_S3)?;
            // A prefix of their own, so that the images are apart from the
            // other users of a shared bucket.
            if let StoreConfig::S3 { prefix, .. } = &mut config {
                prefix.get_or_insert_with(|| DEFAULT_PREFIX.to_string());
            }
            Some(config)
        }
        Some(other) => {
            return Err(ConfigError::Invalid {
                var: "KAIROS_IMAGES_STORE",
                message: format!(
                    "{other:?} is not a store. Set postgres or s3, or leave it unset."
                ),
            });
        }
    };
    Ok(ImageSettings { store })
}

/// A place that keeps the bytes of images.
pub trait ImageBackend: Send + Sync {
    /// The name of the backend in the row of an image
    /// (`kairos_db::images::POSTGRES`, …).
    fn name(&self) -> &'static str;

    /// Keep the bytes of the image `id` of the tenant. The row of the image
    /// is there before the call.
    fn put<'a>(&'a self, tenant: &'a str, id: Uuid, bytes: Bytes)
    -> BoxFuture<'a, StoreResult<()>>;

    /// The bytes of the image `id` of the tenant. `None`: the backend does
    /// not have them.
    fn get<'a>(&'a self, tenant: &'a str, id: Uuid) -> BoxFuture<'a, StoreResult<Option<Bytes>>>;

    /// Delete the bytes of the image `id` of the tenant. Bytes that are not
    /// there are not an error.
    fn delete<'a>(&'a self, tenant: &'a str, id: Uuid) -> BoxFuture<'a, StoreResult<()>>;
}

/// The result of a backend. A failure is an internal error: the client can
/// do nothing about it.
pub type StoreResult<T> = Result<T, ApiError>;

/// The backend `postgres`: the table `image_bytes` of the tenant.
#[derive(Debug, Clone)]
pub struct PostgresImages {
    blocking: BlockingTenantPool,
}

impl PostgresImages {
    pub fn new(blocking: BlockingTenantPool) -> Self {
        PostgresImages { blocking }
    }
}

impl ImageBackend for PostgresImages {
    fn name(&self) -> &'static str {
        kairos_db::images::POSTGRES
    }

    fn put<'a>(
        &'a self,
        tenant: &'a str,
        id: Uuid,
        bytes: Bytes,
    ) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(self.blocking.run(tenant, move |conn| {
            kairos_db::images::put_bytes(conn, id, &bytes).map_err(ApiError::internal)
        }))
    }

    fn get<'a>(&'a self, tenant: &'a str, id: Uuid) -> BoxFuture<'a, StoreResult<Option<Bytes>>> {
        Box::pin(self.blocking.run(tenant, move |conn| {
            kairos_db::images::get_bytes(conn, id)
                .map(|bytes| bytes.map(Bytes::from))
                .map_err(ApiError::internal)
        }))
    }

    fn delete<'a>(&'a self, tenant: &'a str, id: Uuid) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(self.blocking.run(tenant, move |conn| {
            kairos_db::images::delete_bytes(conn, id).map_err(ApiError::internal)
        }))
    }
}

/// The backend `object_store`: an object store (KAIROS-T-0825). See the
/// module docs for the key of an image.
#[derive(Clone)]
pub struct ObjectImages {
    inner: Arc<dyn ObjectStore>,
    prefix: Option<String>,
}

impl ObjectImages {
    /// The backend of `config`.
    pub fn new(config: &StoreConfig) -> Result<Self, StoreError> {
        let (inner, prefix) = crate::site_store::object_store_of(config)?;
        Ok(ObjectImages { inner, prefix })
    }

    /// The key of the image `id` of the tenant.
    pub fn key(&self, tenant: &str, id: Uuid) -> StorePath {
        let base = match &self.prefix {
            Some(prefix) => StorePath::from(prefix.as_str()),
            None => StorePath::default(),
        };
        base.child(tenant).child(id.to_string())
    }
}

impl std::fmt::Debug for ObjectImages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectImages")
            .field("store", &self.inner.to_string())
            .field("prefix", &self.prefix)
            .finish()
    }
}

/// The refusal when the store of the images does not answer, or when this
/// server does not have the store that an image is in: 503
/// `IMAGE_STORE_UNAVAILABLE`. The log has the cause.
pub fn unavailable(cause: impl std::fmt::Display) -> ApiError {
    tracing::error!(error = %cause, "the image store is not available");
    ApiError::new(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "IMAGE_STORE_UNAVAILABLE",
        "The store of the images did not answer. Try again later. If the error stays, tell \
         an admin.",
    )
}

/// A failure of the object store.
fn store_failed(what: &str, id: Uuid, error: object_store::Error) -> ApiError {
    unavailable(format!(
        "the object store cannot {what} the image {id}: {error}"
    ))
}

impl ImageBackend for ObjectImages {
    fn name(&self) -> &'static str {
        kairos_db::images::OBJECT_STORE
    }

    fn put<'a>(
        &'a self,
        tenant: &'a str,
        id: Uuid,
        bytes: Bytes,
    ) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(async move {
            self.inner
                .put(&self.key(tenant, id), PutPayload::from(bytes))
                .await
                .map(|_| ())
                .map_err(|e| store_failed("keep", id, e))
        })
    }

    fn get<'a>(&'a self, tenant: &'a str, id: Uuid) -> BoxFuture<'a, StoreResult<Option<Bytes>>> {
        Box::pin(async move {
            match self.inner.get(&self.key(tenant, id)).await {
                Ok(result) => result
                    .bytes()
                    .await
                    .map(Some)
                    .map_err(|e| store_failed("read", id, e)),
                Err(object_store::Error::NotFound { .. }) => Ok(None),
                Err(e) => Err(store_failed("read", id, e)),
            }
        })
    }

    fn delete<'a>(&'a self, tenant: &'a str, id: Uuid) -> BoxFuture<'a, StoreResult<()>> {
        Box::pin(async move {
            match self.inner.delete(&self.key(tenant, id)).await {
                // Bytes that are not there are not an error.
                Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
                Err(e) => Err(store_failed("delete", id, e)),
            }
        })
    }
}

/// The backends of a deployment.
#[derive(Clone)]
pub struct ImageStore {
    /// Each backend that an image of the deployment can be in. The first
    /// takes the new images.
    backends: Vec<Arc<dyn ImageBackend>>,
}

impl ImageStore {
    /// The store of a deployment with no object store: Postgres only.
    pub fn postgres(blocking: BlockingTenantPool) -> Self {
        ImageStore {
            backends: vec![Arc::new(PostgresImages::new(blocking))],
        }
    }

    /// The store of `settings`: with an object store, it takes the new
    /// images, and Postgres still reads the images that it has. With none,
    /// Postgres only.
    pub fn new(settings: &ImageSettings, blocking: BlockingTenantPool) -> Result<Self, StoreError> {
        let postgres: Arc<dyn ImageBackend> = Arc::new(PostgresImages::new(blocking));
        Ok(match &settings.store {
            Some(config) => {
                ImageStore::with_backends(vec![Arc::new(ObjectImages::new(config)?), postgres])
            }
            None => ImageStore::with_backends(vec![postgres]),
        })
    }

    /// The store of this server.
    pub fn of(state: &crate::app::AppState) -> Self {
        state.image_store.clone()
    }

    /// A store with `backends`. The first takes the new images; a read
    /// looks in each of them, by the name in the row of the image.
    ///
    /// # Panics
    ///
    /// When `backends` is empty.
    pub fn with_backends(backends: Vec<Arc<dyn ImageBackend>>) -> Self {
        assert!(!backends.is_empty(), "an image store has a backend");
        ImageStore { backends }
    }

    /// Delete, in its backend, the bytes of each removed image of the
    /// tenant (`image_removals`: KAIROS-T-0824). Returns the ids whose bytes
    /// are gone now, for [`kairos_db::images::clear_removals`]. An image
    /// whose backend failed, or whose backend this server does not have, is
    /// logged and is not in the result: the next run tries again.
    pub async fn delete_removed(
        &self,
        tenant: &str,
        removed: &[kairos_db::images::RemovedImage],
    ) -> Vec<Uuid> {
        let mut done = Vec::new();
        // The images of a backend that this server does not have: one line
        // for all of them, not one for each image in each run.
        let mut no_backend = 0usize;
        for image in removed {
            let Some(backend) = self.named(&image.backend) else {
                no_backend += 1;
                continue;
            };
            match backend.delete(tenant, image.id).await {
                Ok(()) => done.push(image.id),
                Err(e) => tracing::warn!(
                    image = %image.id,
                    tenant,
                    backend = %image.backend,
                    reason = %e.message,
                    "the bytes of a removed image are still in its backend"
                ),
            }
        }
        if no_backend > 0 {
            tracing::warn!(
                tenant,
                images = no_backend,
                "removed images have bytes in a store that this server does not have: set \
                 KAIROS_IMAGES_STORE as it was, and the next run deletes them"
            );
        }
        done
    }

    /// The backend of a new image.
    pub fn for_new(&self) -> &dyn ImageBackend {
        self.backends[0].as_ref()
    }

    /// The backend with the name `name`, as the row of an image gives it.
    /// `None`: this deployment does not have that backend now.
    pub fn named(&self, name: &str) -> Option<&dyn ImageBackend> {
        self.backends
            .iter()
            .find(|backend| backend.name() == name)
            .map(|backend| backend.as_ref())
    }
}

impl std::fmt::Debug for ImageStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.backends.iter().map(|b| b.name()).collect();
        f.debug_struct("ImageStore")
            .field("backends", &names)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn settings(vars: &[(&str, &str)]) -> Result<ImageSettings, ConfigError> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        parse_settings(&|name: &str| vars.get(name).cloned())
    }

    /// KAIROS-T-0825: with no setting, and with `postgres`, there is no
    /// object store: Postgres keeps each image.
    #[test]
    fn the_default_store_is_postgres() {
        assert_eq!(settings(&[]), Ok(ImageSettings { store: None }));
        for value in ["postgres", " Postgres ", ""] {
            assert_eq!(
                settings(&[("KAIROS_IMAGES_STORE", value)]),
                Ok(ImageSettings { store: None }),
                "{value:?}"
            );
        }
    }

    /// `s3` needs the bucket. The prefix is `images` when it is not set, so
    /// the images have a prefix of their own in a shared bucket.
    #[test]
    fn s3_takes_a_bucket_and_gives_the_images_a_prefix() {
        assert_eq!(
            settings(&[("KAIROS_IMAGES_STORE", "s3")]),
            Err(ConfigError::Missing {
                var: "KAIROS_IMAGES_S3_BUCKET",
                hint: "set it to the bucket of the images when KAIROS_IMAGES_STORE=s3",
            })
        );
        assert_eq!(
            settings(&[
                ("KAIROS_IMAGES_STORE", "s3"),
                ("KAIROS_IMAGES_S3_BUCKET", "kairos"),
            ]),
            Ok(ImageSettings {
                store: Some(StoreConfig::S3 {
                    bucket: "kairos".into(),
                    prefix: Some("images".into()),
                    endpoint: None,
                    region: None,
                }),
            })
        );
        assert_eq!(
            settings(&[
                ("KAIROS_IMAGES_STORE", "S3"),
                ("KAIROS_IMAGES_S3_BUCKET", "kairos"),
                ("KAIROS_IMAGES_S3_PREFIX", "/prod/pictures/"),
                ("KAIROS_IMAGES_S3_ENDPOINT", "http://minio:9000"),
                ("KAIROS_IMAGES_S3_REGION", "eu-west-1"),
            ]),
            Ok(ImageSettings {
                store: Some(StoreConfig::S3 {
                    bucket: "kairos".into(),
                    prefix: Some("prod/pictures".into()),
                    endpoint: Some("http://minio:9000".into()),
                    region: Some("eu-west-1".into()),
                }),
            })
        );
    }

    /// A value that is not a store stops the server and names the variable.
    #[test]
    fn an_unknown_store_is_refused() {
        let error = settings(&[("KAIROS_IMAGES_STORE", "disk")]).expect_err("refused");
        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    var: "KAIROS_IMAGES_STORE",
                    ..
                }
            ),
            "{error:?}"
        );
        assert!(error.to_string().contains("postgres or s3"), "{error}");
    }

    /// The key of an image has the prefix, the tenant and the id.
    #[test]
    fn the_key_has_the_prefix_the_tenant_and_the_id() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (inner, _) = crate::site_store::object_store_of(&StoreConfig::Disk {
            dir: dir.path().to_path_buf(),
        })
        .expect("a disk store");
        let id = Uuid::parse_str("6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f").expect("uuid");
        let with_prefix = ObjectImages {
            inner: Arc::clone(&inner),
            prefix: Some("images".into()),
        };
        assert_eq!(
            with_prefix.key("acme", id).to_string(),
            "images/acme/6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f"
        );
        let no_prefix = ObjectImages {
            inner,
            prefix: None,
        };
        assert_eq!(
            no_prefix.key("acme", id).to_string(),
            "acme/6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f"
        );
    }

    /// The backend keeps, reads and deletes the bytes of an image, and a
    /// read or a delete of bytes that are not there is not an error.
    #[tokio::test]
    async fn the_object_backend_keeps_reads_and_deletes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let backend = ObjectImages::new(&StoreConfig::Disk {
            dir: dir.path().to_path_buf(),
        })
        .expect("a disk store");
        let id = Uuid::new_v4();
        assert_eq!(backend.name(), kairos_db::images::OBJECT_STORE);
        assert_eq!(backend.get("acme", id).await.expect("get"), None);
        backend
            .put("acme", id, Bytes::from_static(b"bytes"))
            .await
            .expect("put");
        assert_eq!(
            backend.get("acme", id).await.expect("get"),
            Some(Bytes::from_static(b"bytes"))
        );
        // Another tenant has no image with that id.
        assert_eq!(backend.get("globex", id).await.expect("get"), None);
        backend.delete("acme", id).await.expect("delete");
        assert_eq!(backend.get("acme", id).await.expect("get"), None);
        backend.delete("acme", id).await.expect("a second delete");
    }
}
