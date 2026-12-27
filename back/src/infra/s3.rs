use crate::infra::settings::keys;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use async_trait::async_trait;
use aws_config::meta::region::RegionProviderChain;
use aws_config::{BehaviorVersion, Region};
use aws_sdk_s3::Client;
use aws_sdk_s3::config::Credentials;
use aws_sdk_s3::presigning::PresigningConfig;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{
    BucketLifecycleConfiguration, Delete, ExpirationStatus, LifecycleExpiration, LifecycleRule,
    LifecycleRuleFilter, Object, ObjectIdentifier,
};
use axum::body::Body;
use base64::Engine as _;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use uuid::Uuid;
// ── Storage trait ─────────────────────────────────────────────────────────────

/// Measured usage of an S3 key prefix (feature 22 §8.3): a paginated `ListObjectsV2` walk.
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct PrefixUsage {
    pub object_count: i64,
    pub total_bytes: i64,
}

/// An object being read: its size, and its bytes as they arrive.
pub struct StoredObject {
    pub size: u64,
    pub body: Body,
}

/// Abstraction over the object storage layer. Implemented by `StorageClient` in production
/// and `MockStorage` in tests.
#[async_trait]
pub trait Storage: Send + Sync {
    async fn presign_get(&self, bucket: &str, key: &str) -> Result<String, AppError>;
    /// With `size`, the store refuses a body of any other length.
    async fn presign_put(
        &self,
        bucket: &str,
        key: &str,
        size: Option<i64>,
    ) -> Result<String, AppError>;
    async fn presign_get_worker(&self, bucket: &str, key: &str) -> Result<String, AppError>;
    async fn presign_put_worker(&self, bucket: &str, key: &str) -> Result<String, AppError>;
    async fn copy_object(
        &self,
        src_bucket: &str,
        src_key: &str,
        dst_bucket: &str,
        dst_key: &str,
    ) -> Result<(), AppError>;
    async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), AppError>;
    /// Stream an object's bytes (server-side, internal endpoint). Used by the WebDAV proxy reads.
    async fn get_object(&self, bucket: &str, key: &str) -> Result<StoredObject, AppError>;
    /// `len` bytes of an object from `start`, fewer at its end.
    async fn get_range(&self, bucket: &str, key: &str, start: u64, len: u64)
    -> Result<Vec<u8>, AppError>;
    /// Return an object's size in bytes (a `HEAD`). Used to read the authoritative `file_size`
    async fn object_size(&self, bucket: &str, key: &str) -> Result<i64, AppError>;
    /// Upload bytes to a key (server-side, internal endpoint).
    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<(), AppError>;
    /// Stream an on-disk file to a key without buffering it in memory.
    async fn put_object_file(
        &self,
        bucket: &str,
        key: &str,
        path: &std::path::Path,
        content_type: Option<&str>,
    ) -> Result<(), AppError>;
    /// Sum object count + bytes under a key prefix (paginated `ListObjectsV2`). Used by the admin
    /// storage-audit (feature 22 §8.3).
    async fn prefix_usage(&self, bucket: &str, prefix: &str) -> Result<PrefixUsage, AppError>;
    /// Delete every object under a key prefix.
    async fn delete_prefix(&self, bucket: &str, prefix: &str) -> Result<(), AppError>;
}

/// An object, or all those under a prefix.
#[derive(Debug, Clone, PartialEq)]
pub struct Location {
    pub bucket: String,
    pub key: String,
}

/// What is kept outside staging.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Original,
    Version,
    Small,
    Medium,
    Large,
}

impl Kind {
    pub const ALL: [Kind; 5] =
        [Kind::Original, Kind::Version, Kind::Small, Kind::Medium, Kind::Large];

    /// `S3_BUCKET` holds every kind, each under its own prefix; without it, each has its bucket.
    fn locate(self, settings: &Settings, key: String) -> Location {
        let (own_bucket, prefix) = match self {
            Kind::Original => (keys::S3_BUCKET_PICTURES, "originals"),
            Kind::Version => (keys::S3_BUCKET_VERSIONS, "versions"),
            Kind::Small => (keys::S3_BUCKET_SMALL, "small"),
            Kind::Medium => (keys::S3_BUCKET_MEDIUM, "medium"),
            Kind::Large => (keys::S3_BUCKET_LARGE, "large"),
        };
        match settings.get(keys::S3_BUCKET) {
            Some(bucket) => Location { bucket, key: format!("{prefix}/{key}") },
            None => Location { bucket: settings.get(own_bucket), key },
        }
    }

    /// Everything of this kind that a user owns.
    pub fn of_user(self, settings: &Settings, user_id: Uuid) -> Location {
        self.locate(settings, format!("{user_id}/"))
    }
}

/// A picture's file (`Kind::Original`) or one of its thumbnails.
pub fn picture(settings: &Settings, kind: Kind, user_id: Uuid, picture_id: Uuid) -> Location {
    kind.locate(settings, format!("{user_id}/{picture_id}"))
}

pub fn version(settings: &Settings, user_id: Uuid, picture_id: Uuid, version_id: Uuid) -> Location {
    Kind::Version.locate(settings, format!("{user_id}/{picture_id}/{version_id}"))
}

/// `key` in the staging bucket, whose objects expire.
pub fn staging(settings: &Settings, key: String) -> Location {
    Location { bucket: settings.get(keys::S3_BUCKET_STAGING), key }
}

/// A user's uploads in progress.
pub fn uploads_of_user(settings: &Settings, user_id: Uuid) -> Location {
    staging(settings, format!("staging/{user_id}/"))
}

pub fn upload(settings: &Settings, user_id: Uuid, picture_id: Uuid) -> Location {
    staging(settings, format!("staging/{user_id}/{picture_id}"))
}

/// Every bucket in use, staging first.
fn buckets(settings: &Settings) -> Vec<String> {
    let mut buckets = vec![settings.get(keys::S3_BUCKET_STAGING)];
    for kind in Kind::ALL {
        let bucket = kind.locate(settings, String::new()).bucket;
        if !buckets.contains(&bucket) {
            buckets.push(bucket);
        }
    }
    buckets
}

/// Thin wrapper around the S3 client that adds presigned URL helpers.
#[derive(Clone)]
pub struct StorageClient {
    /// Used for internal operations: uploads, copies, deletes, bucket management.
    client: Client,
    /// Configured with `s3_public_endpoint` — presigned URLs reachable by browsers.
    presign_client: Client,
    /// Configured with `s3_workers_endpoint` — presigned URLs reachable by worker processes.
    worker_presign_client: Client,
    presign_ttl: Duration,
}

impl StorageClient {
    pub fn new(
        client: Client,
        presign_client: Client,
        worker_presign_client: Client,
        presign_ttl: Duration,
    ) -> Self {
        Self {
            client,
            presign_client,
            worker_presign_client,
            presign_ttl,
        }
    }

    // ── Browser-facing presigns ───────────────────────────────────────────────

    #[tracing::instrument(skip(self))]
    pub async fn presign_get(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        presign_get_with(&self.presign_client, bucket, key, self.presign_ttl).await
    }

    #[tracing::instrument(skip(self))]
    pub async fn presign_put(
        &self,
        bucket: &str,
        key: &str,
        size: Option<i64>,
    ) -> Result<String, AppError> {
        presign_put_with(&self.presign_client, bucket, key, size, self.presign_ttl).await
    }

    // ── Worker-facing presigns ────────────────────────────────────────────────

    /// Presign a GET URL for worker download — uses `S3_WORKERS_ENDPOINT`.
    #[tracing::instrument(skip(self))]
    pub async fn presign_get_worker(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        presign_get_with(&self.worker_presign_client, bucket, key, self.presign_ttl).await
    }

    /// Presign a PUT URL for worker upload — uses `S3_WORKERS_ENDPOINT`.
    #[tracing::instrument(skip(self))]
    pub async fn presign_put_worker(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        presign_put_with(&self.worker_presign_client, bucket, key, None, self.presign_ttl).await
    }

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn copy_object(
        &self,
        src_bucket: &str,
        src_key: &str,
        dst_bucket: &str,
        dst_key: &str,
    ) -> Result<(), AppError> {
        self.client
            .copy_object()
            .copy_source(format!("{}/{}", src_bucket, src_key))
            .bucket(dst_bucket)
            .key(dst_key)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| AppError::InternalServerError(e.to_string()))
    }

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), AppError> {
        self.client
            .delete_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| AppError::InternalServerError(e.to_string()))
    }

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn get_object(&self, bucket: &str, key: &str) -> Result<StoredObject, AppError> {
        let out = self
            .client
            .get_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        let size = out.content_length().and_then(|n| u64::try_from(n).ok()).ok_or_else(|| {
            AppError::InternalServerError(format!("S3 GET {bucket}/{key} returned no length"))
        })?;
        let chunks = futures_util::stream::try_unfold(out.body, |mut body| async move {
            Ok::<_, std::io::Error>(
                body.try_next().await.map_err(std::io::Error::other)?.map(|chunk| (chunk, body)),
            )
        });
        Ok(StoredObject { size, body: Body::from_stream(chunks) })
    }

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn get_range(
        &self,
        bucket: &str,
        key: &str,
        start: u64,
        len: u64,
    ) -> Result<Vec<u8>, AppError> {
        let out = self
            .client
            .get_object()
            .bucket(bucket)
            .key(key)
            .range(format!("bytes={start}-{}", start + len - 1))
            .send()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        // A store that ignores the range sends the whole object.
        if out.content_range().is_none() {
            return Err(AppError::InternalServerError(format!(
                "S3 GET {bucket}/{key} ignored the requested range"
            )));
        }
        let data = out.body.collect().await.map_err(|e| AppError::InternalServerError(e.to_string()))?;
        Ok(data.to_vec())
    }

    /// `HEAD` an object and return its size in bytes. Errors if the object is missing or the
    /// store does not report a content length.

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn object_size(&self, bucket: &str, key: &str) -> Result<i64, AppError> {
        let out = self
            .client
            .head_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        out.content_length().ok_or_else(|| {
            AppError::InternalServerError(format!(
                "S3 HEAD {bucket}/{key} returned no content length"
            ))
        })
    }

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<(), AppError> {
        let mut req = self
            .client
            .put_object()
            .bucket(bucket)
            .key(key)
            .body(ByteStream::from(body));
        if let Some(ct) = content_type {
            req = req.content_type(ct);
        }
        req.send()
            .await
            .map(|_| ())
            .map_err(|e| AppError::InternalServerError(e.to_string()))
    }

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn put_object_file(
        &self,
        bucket: &str,
        key: &str,
        path: &std::path::Path,
        content_type: Option<&str>,
    ) -> Result<(), AppError> {
        // `ByteStream::from_path` reads the file in chunks rather than loading it into memory.
        let body = ByteStream::from_path(path)
            .await
            .map_err(|e| AppError::InternalServerError(format!("open upload temp file: {e}")))?;
        let mut req = self.client.put_object().bucket(bucket).key(key).body(body);
        if let Some(ct) = content_type {
            req = req.content_type(ct);
        }
        req.send()
            .await
            .map(|_| ())
            .map_err(|e| AppError::InternalServerError(e.to_string()))
    }

    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn prefix_usage(&self, bucket: &str, prefix: &str) -> Result<PrefixUsage, AppError> {
        let mut usage = PrefixUsage::default();
        let mut token = None;
        loop {
            let (page, next) = self.list_page(bucket, prefix, token).await?;
            usage.object_count += page.len() as i64;
            usage.total_bytes += page.iter().map(|o| o.size().unwrap_or(0)).sum::<i64>();
            let Some(next) = next else { return Ok(usage) };
            token = Some(next);
        }
    }

    /// Deletes page by page as the listing goes, never holding more than 1000 keys.
    #[tracing::instrument(skip(self), fields(otel.kind = "client", peer.service = "s3"))]
    pub async fn delete_prefix(&self, bucket: &str, prefix: &str) -> Result<(), AppError> {
        let mut token = None;
        loop {
            let (page, next) = self.list_page(bucket, prefix, token).await?;
            let ids = page
                .iter()
                .filter_map(|o| o.key())
                .map(|k| ObjectIdentifier::builder().key(k).build())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::InternalServerError(e.to_string()))?;
            if !ids.is_empty() {
                let delete = Delete::builder()
                    .set_objects(Some(ids))
                    .quiet(true)
                    .build()
                    .map_err(|e| AppError::InternalServerError(e.to_string()))?;
                let out = self
                    .client
                    .delete_objects()
                    .bucket(bucket)
                    .delete(delete)
                    .customize()
                    .mutate_request(content_md5)
                    .send()
                    .await
                    .map_err(|e| AppError::InternalServerError(aws_sdk_s3::error::DisplayErrorContext(e).to_string()))?;
                // Quiet mode still reports the objects it could not delete.
                for err in out.errors() {
                    warn!(bucket, key = err.key(), code = err.code(), message = err.message(), "delete_prefix: object not deleted");
                }
            }
            let Some(next) = next else { return Ok(()) };
            token = Some(next);
        }
    }

    /// One page (≤ 1000 objects) of the objects under `prefix`, and the token of the next one.
    async fn list_page(
        &self,
        bucket: &str,
        prefix: &str,
        token: Option<String>,
    ) -> Result<(Vec<Object>, Option<String>), AppError> {
        let out = self
            .client
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .max_keys(1000)
            .set_continuation_token(token)
            .send()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        let next = out
            .next_continuation_token()
            .filter(|_| out.is_truncated().unwrap_or(false))
            .map(str::to_string);
        Ok((out.contents().to_vec(), next))
    }
}

#[async_trait]
impl Storage for StorageClient {
    async fn presign_get(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        self.presign_get(bucket, key).await
    }
    async fn presign_put(
        &self,
        bucket: &str,
        key: &str,
        size: Option<i64>,
    ) -> Result<String, AppError> {
        self.presign_put(bucket, key, size).await
    }
    async fn presign_get_worker(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        self.presign_get_worker(bucket, key).await
    }
    async fn presign_put_worker(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        self.presign_put_worker(bucket, key).await
    }
    async fn copy_object(
        &self,
        src_bucket: &str,
        src_key: &str,
        dst_bucket: &str,
        dst_key: &str,
    ) -> Result<(), AppError> {
        self.copy_object(src_bucket, src_key, dst_bucket, dst_key)
            .await
    }
    async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), AppError> {
        self.delete_object(bucket, key).await
    }
    async fn get_object(&self, bucket: &str, key: &str) -> Result<StoredObject, AppError> {
        self.get_object(bucket, key).await
    }
    async fn get_range(
        &self,
        bucket: &str,
        key: &str,
        start: u64,
        len: u64,
    ) -> Result<Vec<u8>, AppError> {
        self.get_range(bucket, key, start, len).await
    }
    async fn object_size(&self, bucket: &str, key: &str) -> Result<i64, AppError> {
        self.object_size(bucket, key).await
    }
    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<(), AppError> {
        self.put_object(bucket, key, body, content_type).await
    }
    async fn put_object_file(
        &self,
        bucket: &str,
        key: &str,
        path: &std::path::Path,
        content_type: Option<&str>,
    ) -> Result<(), AppError> {
        self.put_object_file(bucket, key, path, content_type).await
    }
    async fn prefix_usage(&self, bucket: &str, prefix: &str) -> Result<PrefixUsage, AppError> {
        self.prefix_usage(bucket, prefix).await
    }
    async fn delete_prefix(&self, bucket: &str, prefix: &str) -> Result<(), AppError> {
        self.delete_prefix(bucket, prefix).await
    }
}

pub async fn connect(settings: &Arc<Settings>) -> anyhow::Result<StorageClient> {
    let region = Region::new(settings.get(keys::S3_REGION).clone());
    let region_provider = RegionProviderChain::first_try(region);
    let credentials = Credentials::new(
        settings.get(keys::S3_ACCESS_KEY).clone(),
        settings.get(keys::S3_SECRET_KEY).clone(),
        None,
        None,
        "static",
    );
    // Build shared config without an endpoint — each client sets its own below.
    let shared_config = aws_config::defaults(BehaviorVersion::v2026_01_12())
        .region(region_provider)
        .credentials_provider(credentials)
        .load()
        .await;

    let mk_client = |endpoint: &str| {
        Client::from_conf(
            aws_sdk_s3::config::Builder::from(&shared_config)
                .endpoint_url(endpoint.to_string())
                .force_path_style(true)
                .build(),
        )
    };

    let client = mk_client(&settings.get(keys::S3_ENDPOINT));
    let presign_client = mk_client(&settings.get(keys::S3_PUBLIC_ENDPOINT));
    let worker_presign_client = mk_client(&settings.get(keys::S3_WORKERS_ENDPOINT));

    info!(
        "Connecting to MinIO/S3: {} (public: {}, workers: {})",
        settings.get(keys::S3_ENDPOINT),
        settings.get(keys::S3_PUBLIC_ENDPOINT),
        settings.get(keys::S3_WORKERS_ENDPOINT)
    );
    client
        .list_buckets()
        .send()
        .await
        .map_err(|e| match e.as_service_error() {
            Some(svc) => anyhow::anyhow!(
                "Failed to connect to MinIO/S3 at {}: {} (code: {}, message: {})",
                settings.get(keys::S3_ENDPOINT),
                svc,
                svc.meta().code().unwrap_or("unknown"),
                svc.meta().message().unwrap_or("no message"),
            ),
            None => anyhow::anyhow!(
                "Failed to connect to MinIO/S3 at {}: {}",
                settings.get(keys::S3_ENDPOINT),
                e
            ),
        })?;
    info!("Connected to MinIO/S3");

    let (staging, buckets) = (settings.get(keys::S3_BUCKET_STAGING), buckets(settings));
    ensure_buckets(&client, &buckets).await?;
    for bucket in buckets.iter().filter(|b| **b != staging) {
        refuse_staging_lifecycle(&client, bucket).await?;
    }
    if let Err(e) = ensure_staging_lifecycle(&client, &staging).await {
        warn!("{}", e);
        warn!(
            "Staging bucket '{}' will not auto-expire — orphaned objects must be cleaned manually.",
            staging
        );
    }

    Ok(StorageClient::new(
        client,
        presign_client,
        worker_presign_client,
        Duration::from_secs(settings.get(keys::S3_PRESIGN_TTL_SECS)),
    ))
}

// ── Shared presign helpers ────────────────────────────────────────────────────

async fn presign_get_with(
    client: &Client,
    bucket: &str,
    key: &str,
    ttl: Duration,
) -> Result<String, AppError> {
    let config = PresigningConfig::expires_in(ttl)
        .map_err(|e| AppError::InternalServerError(format!("presign config: {e}")))?;
    client
        .get_object()
        .bucket(bucket)
        .key(key)
        .presigned(config)
        .await
        .map(|p| p.uri().to_string())
        .map_err(|e| AppError::InternalServerError(e.to_string()))
}

async fn presign_put_with(
    client: &Client,
    bucket: &str,
    key: &str,
    size: Option<i64>,
    ttl: Duration,
) -> Result<String, AppError> {
    let config = PresigningConfig::expires_in(ttl)
        .map_err(|e| AppError::InternalServerError(format!("presign config: {e}")))?;
    client
        .put_object()
        .bucket(bucket)
        .key(key)
        .set_content_length(size)
        .presigned(config)
        .await
        .map(|p| p.uri().to_string())
        .map_err(|e| AppError::InternalServerError(e.to_string()))
}

/// MinIO requires a Content-MD5 header on some requests (lifecycle, DeleteObjects); the SDK no
/// longer adds it.
fn content_md5(req: &mut aws_sdk_s3::config::http::HttpRequest) {
    if let Some(body) = req.body().bytes() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(md5::compute(body).as_ref());
        req.headers_mut().insert(
            http::header::HeaderName::from_static("content-md5"),
            http::header::HeaderValue::from_str(&encoded).expect("base64 is a valid header value"),
        );
    }
}

/// The id of the rule put on the staging bucket.
const STAGING_RULE: &str = "expire-staging";

/// A bucket that was once the staging one still has its rule, which would delete the pictures.
async fn refuse_staging_lifecycle(client: &Client, bucket: &str) -> anyhow::Result<()> {
    let rules = match client.get_bucket_lifecycle_configuration().bucket(bucket).send().await {
        Ok(found) => found.rules.unwrap_or_default(),
        Err(e) => {
            let svc = e.into_service_error();
            if svc.meta().code() != Some("NoSuchLifecycleConfiguration") {
                warn!(bucket, "could not check that the bucket's objects do not expire: {svc}");
            }
            return Ok(());
        }
    };
    let expires = |r: &LifecycleRule| {
        r.id() == Some(STAGING_RULE) && *r.status() == ExpirationStatus::Enabled
    };
    if rules.iter().any(expires) {
        anyhow::bail!(
            "The bucket {bucket:?} has the {STAGING_RULE:?} lifecycle rule of a staging bucket: everything in \
             it is deleted after a day. Remove that rule, or configure another bucket."
        );
    }
    Ok(())
}

async fn ensure_staging_lifecycle(client: &Client, bucket: &str) -> anyhow::Result<()> {
    let expiration = LifecycleExpiration::builder().days(1).build();
    let rule = LifecycleRule::builder()
        .id(STAGING_RULE)
        .status(ExpirationStatus::Enabled)
        .filter(LifecycleRuleFilter::builder().prefix("").build())
        .expiration(expiration)
        .build()
        .map_err(|e| anyhow::anyhow!("Failed to build lifecycle rule: {}", e))?;
    let lifecycle_config = BucketLifecycleConfiguration::builder()
        .rules(rule)
        .build()
        .map_err(|e| anyhow::anyhow!("Failed to build lifecycle config: {}", e))?;
    if let Err(e) = client
        .put_bucket_lifecycle_configuration()
        .bucket(bucket)
        .lifecycle_configuration(lifecycle_config)
        .customize()
        .mutate_request(content_md5)
        .send()
        .await
    {
        let svc = e.into_service_error();
        return Err(anyhow::anyhow!(
            "Failed to set lifecycle rule on '{}': {} (code: {}, message: {})",
            bucket,
            svc,
            svc.meta().code().unwrap_or("unknown"),
            svc.meta().message().unwrap_or("no message"),
        ));
    }
    info!(
        "Lifecycle rule set on staging bucket: {} (1-day expiry)",
        bucket
    );
    Ok(())
}

async fn ensure_buckets(client: &Client, buckets: &[String]) -> anyhow::Result<()> {
    for bucket in buckets {
        match client.create_bucket().bucket(bucket).send().await {
            Ok(_) => info!("Created S3 bucket: {}", bucket),
            Err(e) => {
                let svc = e.into_service_error();
                if svc.is_bucket_already_owned_by_you() || svc.is_bucket_already_exists() {
                    // Bucket already exists — nothing to do.
                } else {
                    return Err(anyhow::anyhow!(
                        "Failed to create bucket '{}': {} (code: {}, message: {})",
                        bucket,
                        svc,
                        svc.meta().code().unwrap_or("unknown"),
                        svc.meta().message().unwrap_or("no message"),
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::settings::test_settings_with;

    /// No object of one kind can take the place of another's, and none lands in staging.
    #[test]
    fn each_kind_has_its_own_place() {
        let (user, pic) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let places = |env: &[(&str, &str)]| {
            let s = test_settings_with(env);
            let kinds = [Kind::Original, Kind::Small, Kind::Medium, Kind::Large];
            let mut all = kinds.map(|k| picture(&s, k, user, pic)).to_vec();
            all.extend([version(&s, user, pic, Uuid::from_u128(3)), upload(&s, user, pic)]);
            (all, buckets(&s))
        };
        let own = |kind: &str| Location {
            bucket: format!("archypix-{kind}"),
            key: format!("{user}/{pic}"),
        };
        let (separate, buckets) = places(&[]);
        assert_eq!(separate[..4], [own("pictures"), own("small"), own("medium"), own("large")]);
        assert_eq!(buckets.len(), 6);

        let (single, buckets) = places(&[("S3_BUCKET", "photos")]);
        assert_eq!(buckets, ["archypix-staging", "photos"]);
        assert_eq!(single[0].key, format!("originals/{user}/{pic}"));
        assert!(single[..5].iter().all(|l| l.bucket == "photos"));
        assert_eq!(single[5].bucket, "archypix-staging");
        for (i, a) in single.iter().enumerate() {
            assert!(!single[i + 1..].contains(a), "{a:?}");
        }
        let s = test_settings_with(&[("S3_BUCKET", "photos")]);
        let owned = Kind::ALL.map(|k| k.of_user(&s, user).key);
        assert!(single[..5].iter().all(|l| owned.iter().any(|p| l.key.starts_with(p))));
    }

    #[tokio::test]
    async fn a_known_size_is_part_of_the_signature() {
        let config = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .credentials_provider(Credentials::new("id", "secret", None, None, "test"))
            .endpoint_url("http://s3.test")
            .force_path_style(true)
            .build();
        let client = Client::from_conf(config);
        let url = async |size| {
            presign_put_with(&client, "staging", "key", size, Duration::from_secs(60)).await.unwrap()
        };
        assert!(url(Some(5)).await.contains("SignedHeaders=content-length%3Bhost"));
        assert!(url(None).await.contains("SignedHeaders=host"));
    }
}
