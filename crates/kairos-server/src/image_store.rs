//! The store of the bytes of the images (KAIROS-T-0822, COLLIERY-I-0730;
//! KAIROS-A-0091 rule 6).
//!
//! One interface, [`ImageBackend`], with put, get and delete. The row of an
//! image (`kairos_db::images`) names the backend that holds its bytes, so a
//! deployment can have images in more than one backend, and a read finds
//! each of them.
//!
//! The backend of this module is Postgres ([`PostgresImages`]): the bytes
//! are in the table `image_bytes` of the tenant. It always exists, so a
//! deployment with no object store works, and the `pg_dump` of the
//! deployment has the images.

use std::sync::Arc;

use axum::body::Bytes;
use futures_util::future::BoxFuture;
use uuid::Uuid;

use crate::blocking::BlockingTenantPool;
use crate::error::ApiError;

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

    /// The store of this server.
    pub fn of(state: &crate::app::AppState) -> Self {
        ImageStore::postgres(state.blocking.clone())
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
        for image in removed {
            let deleted = match self.named(&image.backend) {
                Some(backend) => backend
                    .delete(tenant, image.id)
                    .await
                    .map_err(|e| e.message),
                None => Err("this server does not have the backend".to_string()),
            };
            match deleted {
                Ok(()) => done.push(image.id),
                Err(reason) => tracing::warn!(
                    image = %image.id,
                    tenant,
                    backend = %image.backend,
                    reason,
                    "the bytes of a removed image are still in its backend"
                ),
            }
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
