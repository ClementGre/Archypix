//! Backend settings — the **single source of truth** for every knob, core and runtime alike
//! (feature 23 §4).
//!
//! Read a field by its typed key: `settings.get(keys::JWT_SECRET)` (the value type is fixed by
//! the key). Composed/derived values (URLs, masked strings) are the free functions at the bottom.
//! Core fields (`.core()`/`.secret()`) are env-only; the rest are DB-editable from the dashboard and
//! read live from the snapshot each request/tick.

use crate::repository::app_settings::AppSettingsRepository;
use archypix_common::client_ip::TrustedProxies;
use archypix_common::registration::RegistrationMode;
use archypix_common::secrets::check_secret;
use archypix_common::settings::{SettingSpec, Settings, Source};
use archypix_ml::thresholds as th;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// UI section labels for the settings dashboard.
pub mod group {
    pub const SERVER: &str = "Server";
    pub const DATABASE: &str = "Database";
    pub const REDIS: &str = "Redis";
    pub const IDENTITY: &str = "Identity & Topology";
    pub const RESOLVER: &str = "Resolver";
    pub const AUTH: &str = "Authentication";
    pub const FEDERATION: &str = "Federation";
    pub const WORKERS: &str = "Workers & Jobs";
    pub const PIPELINE: &str = "Pipeline & Routines";
    pub const STORAGE: &str = "Storage & Quotas";
    pub const S3: &str = "Object Storage (S3)";
    pub const WEBDAV: &str = "WebDAV";
    pub const OBSERVABILITY: &str = "Observability";
    pub const RATE_LIMITS: &str = "Rate Limits & Caps";
    pub const REGISTRATION: &str = "Registration";
    pub const ML: &str = "ML";
    pub const DEMO: &str = "Demo";
}

/// When the setup link is offered (feature 43 §5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, strum::VariantNames, strum::EnumString)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AdminSetup {
    Auto,
    Force,
    Off,
}
archypix_common::wire_enum!(AdminSetup);

/// Typed field handles. The `name` is the snapshot key; the env var is its UPPER_SNAKE.
pub mod keys {
    use super::{AdminSetup, RegistrationMode};
    use archypix_common::settings::SettingKey;

    // ── Server ──
    pub const LISTEN_ADDR: SettingKey<String> = SettingKey::new("listen_addr");
    pub const CORS_ORIGINS: SettingKey<Vec<String>> = SettingKey::new("cors_origins");

    // ── Database ──
    pub const DB_HOST: SettingKey<String> = SettingKey::new("db_host");
    pub const DB_PORT: SettingKey<u16> = SettingKey::new("db_port");
    pub const DB_USER: SettingKey<String> = SettingKey::new("db_user");
    pub const DB_PASSWORD: SettingKey<Option<String>> = SettingKey::new("db_password");
    pub const DB_NAME: SettingKey<String> = SettingKey::new("db_name");

    // ── Redis ──
    pub const REDIS_HOST: SettingKey<String> = SettingKey::new("redis_host");
    pub const REDIS_PORT: SettingKey<u16> = SettingKey::new("redis_port");
    pub const REDIS_USER: SettingKey<Option<String>> = SettingKey::new("redis_user");
    pub const REDIS_PASSWORD: SettingKey<Option<String>> = SettingKey::new("redis_password");
    pub const REDIS_DB: SettingKey<u16> = SettingKey::new("redis_db");

    // ── Identity & topology ──
    pub const BACK_DOMAIN: SettingKey<String> = SettingKey::new("back_domain");
    pub const BACK_USE_HTTPS: SettingKey<bool> = SettingKey::new("back_use_https");
    pub const GLOBAL_DOMAIN: SettingKey<String> = SettingKey::new("global_domain");
    pub const USE_RESOLVER: SettingKey<bool> = SettingKey::new("use_resolver");
    pub const TRUSTED_PROXIES: SettingKey<Vec<String>> = SettingKey::new("trusted_proxies");

    pub const FRONT_URL: SettingKey<Option<String>> = SettingKey::new("front_url");

    // ── Resolver ──
    pub const RESOLVER_INTERNAL_URL: SettingKey<String> = SettingKey::new("resolver_internal_url");
    pub const RESOLVER_JWT_SECRET: SettingKey<Option<String>> =
        SettingKey::new("resolver_jwt_secret");
    pub const BACK_INTERNAL_URL: SettingKey<String> = SettingKey::new("back_internal_url");
    pub const RESOLVER_HEARTBEAT_INTERVAL_SECS: SettingKey<u64> =
        SettingKey::new("resolver_heartbeat_interval_secs");
    pub const RESOLVER_DELEGATION_TTL_SECS: SettingKey<i64> =
        SettingKey::new("resolver_delegation_ttl_secs");

    // ── Auth ──
    pub const JWT_SECRET: SettingKey<String> = SettingKey::new("jwt_secret");
    pub const ACCESS_TOKEN_TTL_SECS: SettingKey<i64> = SettingKey::new("access_token_ttl_secs");
    pub const REFRESH_TOKEN_TTL_SECS: SettingKey<i64> = SettingKey::new("refresh_token_ttl_secs");

    // ── Federation ──
    pub const FEDERATION_USE_HTTPS: SettingKey<bool> = SettingKey::new("federation_use_https");
    pub const FEDERATION_ALLOWED_PRIVATE_NETWORKS: SettingKey<Vec<String>> =
        SettingKey::new("federation_allowed_private_networks");
    pub const FEDERATION_JWT_TTL_SECS: SettingKey<i64> = SettingKey::new("federation_jwt_ttl_secs");
    pub const FEDERATION_BACKEND_CACHE_TTL_SECS: SettingKey<u64> =
        SettingKey::new("federation_backend_cache_ttl_secs");
    pub const FEDERATION_REQUEST_TIMEOUT_MS: SettingKey<u64> =
        SettingKey::new("federation_request_timeout_ms");
    pub const FEDERATION_CONNECT_TIMEOUT_MS: SettingKey<u64> =
        SettingKey::new("federation_connect_timeout_ms");
    pub const FEDERATION_GRANT_WAIT_MS: SettingKey<u64> =
        SettingKey::new("federation_grant_wait_ms");
    pub const FEDERATION_TOKEN_REFRESH_MARGIN_SECS: SettingKey<i64> =
        SettingKey::new("federation_token_refresh_margin_secs");
    pub const TRACE_PROPAGATION_PEERS: SettingKey<Vec<String>> =
        SettingKey::new("trace_propagation_peers");

    // ── Workers & jobs ──
    pub const WORKER_JWT_SECRET: SettingKey<String> = SettingKey::new("worker_jwt_secret");
    pub const JOB_PROCESSING_TIMEOUT_SECS: SettingKey<i64> =
        SettingKey::new("job_processing_timeout_secs");
    pub const JOB_WATCHDOG_INTERVAL_SECS: SettingKey<u64> =
        SettingKey::new("job_watchdog_interval_secs");
    pub const JOB_RETENTION_SECS: SettingKey<i64> = SettingKey::new("job_retention_secs");
    pub const JOB_CLEANUP_INTERVAL_SECS: SettingKey<u64> =
        SettingKey::new("job_cleanup_interval_secs");

    // ── Pipeline & routines ──
    pub const PIPELINE_POLL_INTERVAL_SECS: SettingKey<u64> =
        SettingKey::new("pipeline_poll_interval_secs");
    pub const PIPELINE_BATCH_SLEEP_MS: SettingKey<u64> = SettingKey::new("pipeline_batch_sleep_ms");
    pub const PIPELINE_CONCURRENCY: SettingKey<usize> = SettingKey::new("pipeline_concurrency");
    pub const PIPELINE_RETRY_BACKOFF_SECS: SettingKey<i64> =
        SettingKey::new("pipeline_retry_backoff_secs");
    pub const PIPELINE_DEBOUNCE_MS: SettingKey<u64> = SettingKey::new("pipeline_debounce_ms");
    pub const EXIF_DRAIN_INTERVAL_SECS: SettingKey<u64> =
        SettingKey::new("exif_drain_interval_secs");
    pub const EXIF_DRAIN_BATCH: SettingKey<i64> = SettingKey::new("exif_drain_batch");
    pub const EXIF_RECHECK_BATCH: SettingKey<i64> = SettingKey::new("exif_recheck_batch");
    pub const INCOMPLETE_SCAN_PAUSE_MS: SettingKey<u64> = SettingKey::new("incomplete_scan_pause_ms");
    pub const PURGE_SWEEP_INTERVAL_SECS: SettingKey<u64> =
        SettingKey::new("purge_sweep_interval_secs");
    pub const PURGE_SWEEP_BATCH: SettingKey<i64> = SettingKey::new("purge_sweep_batch");
    pub const STORAGE_RECONCILE_INTERVAL_SECS: SettingKey<u64> =
        SettingKey::new("storage_reconcile_interval_secs");
    pub const TASK_QUEUE_CONCURRENCY: SettingKey<usize> = SettingKey::new("task_queue_concurrency");

    // ── Storage & quotas ──
    pub const DEFAULT_STORAGE_QUOTA_BYTES: SettingKey<i64> =
        SettingKey::new("default_storage_quota_bytes");
    pub const STORAGE_RESERVATION_TTL_SECS: SettingKey<u64> =
        SettingKey::new("storage_reservation_ttl_secs");
    pub const STORAGE_WARN_RATIO: SettingKey<f64> = SettingKey::new("storage_warn_ratio");
    pub const STORAGE_CRITICAL_RATIO: SettingKey<f64> = SettingKey::new("storage_critical_ratio");

    // ── S3 ──
    pub const S3_ENDPOINT: SettingKey<String> = SettingKey::new("s3_endpoint");
    pub const S3_PUBLIC_ENDPOINT: SettingKey<String> = SettingKey::new("s3_public_endpoint");
    pub const S3_WORKERS_ENDPOINT: SettingKey<String> = SettingKey::new("s3_workers_endpoint");
    pub const S3_ACCESS_KEY: SettingKey<String> = SettingKey::new("s3_access_key");
    pub const S3_SECRET_KEY: SettingKey<String> = SettingKey::new("s3_secret_key");
    pub const S3_REGION: SettingKey<String> = SettingKey::new("s3_region");
    pub const S3_BUCKET: SettingKey<Option<String>> = SettingKey::new("s3_bucket");
    pub const S3_ALLOW_MISSING_PICTURES: SettingKey<bool> = SettingKey::new("s3_allow_missing_pictures");
    pub const S3_BUCKET_STAGING: SettingKey<String> = SettingKey::new("s3_bucket_staging");
    pub const S3_BUCKET_PICTURES: SettingKey<String> = SettingKey::new("s3_bucket_pictures");
    pub const S3_BUCKET_VERSIONS: SettingKey<String> = SettingKey::new("s3_bucket_versions");
    pub const S3_BUCKET_SMALL: SettingKey<String> = SettingKey::new("s3_bucket_small");
    pub const S3_BUCKET_MEDIUM: SettingKey<String> = SettingKey::new("s3_bucket_medium");
    pub const S3_BUCKET_LARGE: SettingKey<String> = SettingKey::new("s3_bucket_large");
    pub const S3_PRESIGN_TTL_SECS: SettingKey<u64> = SettingKey::new("s3_presign_ttl_secs");
    pub const S3_PRESIGN_CACHE_MARGIN_SECS: SettingKey<u64> =
        SettingKey::new("s3_presign_cache_margin_secs");

    // ── WebDAV ──
    pub const WEBDAV_MAX_UPLOAD_BYTES: SettingKey<u64> = SettingKey::new("webdav_max_upload_bytes");
    pub const WEBDAV_DROP_VERIFY_WINDOW_SECS: SettingKey<u64> =
        SettingKey::new("webdav_drop_verify_window_secs");

    // ── Rate limits & caps ──
    pub const RATE_LIMIT_LOGIN_MAX: SettingKey<u64> = SettingKey::new("rate_limit_login_max");
    pub const RATE_LIMIT_LOGIN_USER_MAX: SettingKey<u64> =
        SettingKey::new("rate_limit_login_user_max");
    pub const RATE_LIMIT_UNLOCK_MAX: SettingKey<u64> = SettingKey::new("rate_limit_unlock_max");
    pub const RATE_LIMIT_UNLOCK_SHARE_MAX: SettingKey<u64> =
        SettingKey::new("rate_limit_unlock_share_max");
    pub const RATE_LIMIT_LOGIN_WINDOW_SECS: SettingKey<u64> =
        SettingKey::new("rate_limit_login_window_secs");
    pub const RATE_LIMIT_REGISTER_MAX: SettingKey<u64> = SettingKey::new("rate_limit_register_max");
    pub const RATE_LIMIT_REGISTER_WINDOW_SECS: SettingKey<u64> =
        SettingKey::new("rate_limit_register_window_secs");
    pub const MAX_PENDING_OUTGOING_SHARES: SettingKey<usize> =
        SettingKey::new("max_pending_outgoing_shares");
    pub const MAX_PENDING_INCOMING_SHARES: SettingKey<usize> =
        SettingKey::new("max_pending_incoming_shares");
    // ── Federation rate limits (feature 28 §9) ──
    pub const FEDERATION_RATE_MAX: SettingKey<u64> = SettingKey::new("federation_rate_max");
    pub const FEDERATION_RATE_WINDOW_SECS: SettingKey<u64> =
        SettingKey::new("federation_rate_window_secs");
    pub const FEDERATION_AUTH_RATE_MAX: SettingKey<u64> = SettingKey::new("federation_auth_rate_max");
    pub const FEDERATION_PRESIGN_RATE_MAX: SettingKey<u64> =
        SettingKey::new("federation_presign_rate_max");
    pub const FEDERATION_PRESIGN_RATE_WINDOW_SECS: SettingKey<u64> =
        SettingKey::new("federation_presign_rate_window_secs");
    pub const RATE_LIMIT_EVENT_RETENTION_SECS: SettingKey<u64> =
        SettingKey::new("rate_limit_event_retention_secs");

    // ── Public shares (feature 27 §13) ──
    pub const PUBLIC_UPLOAD_MAX_FILE_BYTES: SettingKey<i64> =
        SettingKey::new("public_upload_max_file_bytes");
    pub const PUBLIC_UPLOAD_MAX_FILES_PER_REQUEST: SettingKey<usize> =
        SettingKey::new("public_upload_max_files_per_request");
    pub const PUBLIC_UPLOAD_RATE_MAX: SettingKey<u64> = SettingKey::new("public_upload_rate_max");
    pub const PUBLIC_UPLOAD_RATE_WINDOW_SECS: SettingKey<u64> =
        SettingKey::new("public_upload_rate_window_secs");
    pub const PUBLIC_SHARE_SESSION_TTL_SECS: SettingKey<i64> =
        SettingKey::new("public_share_session_ttl_secs");

    // ── ML (feature 40 §17) ──
    pub const ML_ENABLED: SettingKey<bool> = SettingKey::new("ml_enabled");
    pub const ML_FACES_ENABLED: SettingKey<bool> = SettingKey::new("ml_faces_enabled");
    pub const ML_FACES_DEFAULT_FOR_NEW_USERS: SettingKey<bool> =
        SettingKey::new("ml_faces_default_for_new_users");
    pub const ML_DRAIN_INTERVAL_SECS: SettingKey<u64> = SettingKey::new("ml_drain_interval_secs");
    pub const ML_DRAIN_BATCH: SettingKey<i64> = SettingKey::new("ml_drain_batch");
    pub const ML_QUEUE_CAP: SettingKey<i64> = SettingKey::new("ml_queue_cap");
    pub const ML_GC_INTERVAL_SECS: SettingKey<u64> = SettingKey::new("ml_gc_interval_secs");
    pub const ML_TEXT_CACHE_TTL_DAYS: SettingKey<i64> = SettingKey::new("ml_text_cache_ttl_days");
    pub const ML_MODELS_DIR: SettingKey<String> = SettingKey::new("ml_models_dir");
    pub const ML_TEXT_IDLE_UNLOAD_SECS: SettingKey<u64> =
        SettingKey::new("ml_text_idle_unload_secs");
    pub const ML_CONCEPTS_DEFAULT_LIST: SettingKey<Vec<String>> =
        SettingKey::new("ml_concepts_default_list");
    pub const ML_SIM_AUTO: SettingKey<f64> = SettingKey::new("ml_sim_auto");
    pub const ML_SIM_PLAUSIBLE: SettingKey<f64> = SettingKey::new("ml_sim_plausible");
    pub const ML_SIM_SAME: SettingKey<f64> = SettingKey::new("ml_sim_same");
    pub const ML_SIM_MERGE: SettingKey<f64> = SettingKey::new("ml_sim_merge");
    pub const ML_CONCEPT_THRESHOLD: SettingKey<f64> = SettingKey::new("ml_concept_threshold");
    pub const ML_PROBE_THRESHOLD: SettingKey<f64> = SettingKey::new("ml_probe_threshold");

    // ── Registration ──
    pub const STARTER_PACK: SettingKey<Vec<String>> = SettingKey::new("starter_pack");

    // ── Demo (feature 42) ──
    pub const DEMO_FIXTURE_DIR: SettingKey<Option<String>> = SettingKey::new("demo_fixture_dir");
    pub const DEMO_NAMING_TIMEOUT_SECS: SettingKey<u64> = SettingKey::new("demo_naming_timeout_secs");
    pub const ADMIN_SETUP: SettingKey<AdminSetup> = SettingKey::new("admin_setup");
    pub const REGISTRATION_MODE: SettingKey<RegistrationMode> =
        SettingKey::new("registration_mode");
}

/// The full backend registry — the one place documenting every field.
pub fn registry() -> Vec<SettingSpec> {
    use keys::*;
    vec![
        // ── Server ──
        SettingSpec::new(LISTEN_ADDR, group::SERVER).core().default("0.0.0.0:80").restart_required()
            .doc("Address the HTTP server binds to.", "0.0.0.0:8000"),
        SettingSpec::new(CORS_ORIGINS, group::SERVER).default("")
            .doc("Allowed CORS origins ('*' = any, dev only). Hot-swapped by the dynamic CORS layer.", "https://app.example.com"),

        // ── Database ──
        SettingSpec::new(DB_HOST, group::DATABASE).core().doc("Postgres host.", "postgres"),
        SettingSpec::new(DB_PORT, group::DATABASE).core().default("5432").doc("Postgres port.", "5432"),
        SettingSpec::new(DB_USER, group::DATABASE).core().default("postgres").doc("Postgres user.", "archypix"),
        SettingSpec::new(DB_PASSWORD, group::DATABASE).secret().nullable().doc("Postgres password.", ""),
        SettingSpec::new(DB_NAME, group::DATABASE).core().default("archypix").doc("Postgres database name.", "archypix_back"),

        // ── Redis ──
        SettingSpec::new(REDIS_HOST, group::REDIS).core().doc("Redis host.", "redis"),
        SettingSpec::new(REDIS_PORT, group::REDIS).core().default("6379").doc("Redis port.", "6379"),
        SettingSpec::new(REDIS_USER, group::REDIS).core().nullable().doc("Redis user (optional).", ""),
        SettingSpec::new(REDIS_PASSWORD, group::REDIS).secret().nullable().doc("Redis password (optional).", ""),
        SettingSpec::new(REDIS_DB, group::REDIS).core().default("0")
            .doc("Redis logical DB index (0–15). Backends sharing one Redis should use different indices to isolate keys.", "0"),

        // ── Identity & topology ──
        SettingSpec::new(BACK_DOMAIN, group::IDENTITY).core().restart_required()
            .doc("This backend's public domain (host[:port]); JWT audience + the URL advertised for federation resolution.", "backend1.example.com"),
        SettingSpec::new(BACK_USE_HTTPS, group::IDENTITY).core().default("true").doc("Serve public URLs over HTTPS.", "true"),
        SettingSpec::new(GLOBAL_DOMAIN, group::IDENTITY).core().restart_required()
            .doc("Shared identity domain — the part after ':' in @user:global_domain. All backends sharing a user namespace must agree. May differ from BACK_DOMAIN (forward /archypix-resolver/ on it to this backend via a reverse proxy).", "example.com"),
        SettingSpec::new(USE_RESOLVER, group::IDENTITY).core().restart_required()
            .doc("Whether multiple backends share GLOBAL_DOMAIN behind a resolver. false = standalone (serves its own /archypix-resolver/resolve + enforces registration locally); true = a resolver owns resolution and routes lookups + new-user registration across the pool.", "true"),
        SettingSpec::new(FRONT_URL, group::IDENTITY).core().nullable()
            .doc("Address of the web app, path prefix included, for the setup link printed at the first start. Unset: the first CORS_ORIGINS entry that is not '*'.", "https://photos.example.com"),
        SettingSpec::new(TRUSTED_PROXIES, group::IDENTITY).core().default("").restart_required()
            .doc(archypix_common::client_ip::TRUSTED_PROXIES_DOC, "172.30.0.10"),

        // ── Resolver ──
        SettingSpec::new(RESOLVER_INTERNAL_URL, group::RESOLVER).core().default_computed(|s| {
            let scheme = if s.get(BACK_USE_HTTPS) { "https" } else { "http" };
            Value::String(format!("{}://{}", scheme, s.get(GLOBAL_DOMAIN)))
        }, "{scheme}://{GLOBAL_DOMAIN}")
            .doc("Internal URL of the resolver reachable from this backend. May differ from the public resolver URL on a shared private network (Docker/VPC). Defaults to {scheme}://{GLOBAL_DOMAIN}.", "http://resolver:8080"),
        SettingSpec::new(RESOLVER_JWT_SECRET, group::RESOLVER).secret().nullable()
            .doc("Shared secret authenticating this backend's PUSHES to the resolver (self-register / mapping update / heartbeat); must match the resolver's. Required when USE_RESOLVER. The resolver→backend direction uses backend-signed delegation tokens instead (feature 23 §3).", ""),
        SettingSpec::new(BACK_INTERNAL_URL, group::RESOLVER).core().default_computed(|s| {
            let scheme = if s.get(BACK_USE_HTTPS) { "https" } else { "http" };
            Value::String(format!("{}://{}", scheme, s.get(BACK_DOMAIN)))
        }, "{scheme}://{BACK_DOMAIN}")
            .doc("Internal URL the resolver uses to reach THIS backend for API calls (e.g. user creation). Defaults to the public URL; override on a shared private network to use the container hostname.", "http://backend1:8000"),
        SettingSpec::new(RESOLVER_HEARTBEAT_INTERVAL_SECS, group::RESOLVER).default("300").routine("resolver_heartbeat")
            .doc("How often this backend pushes a heartbeat (delegation token + metrics) to the resolver.", "300"),
        SettingSpec::new(RESOLVER_DELEGATION_TTL_SECS, group::RESOLVER).default("360")
            .doc("TTL of a minted ResolverDelegation token (must exceed the heartbeat interval).", "360"),

        // ── Auth ──
        SettingSpec::new(JWT_SECRET, group::AUTH).secret().doc("HS256 secret for user/session JWTs.", ""),
        SettingSpec::new(ACCESS_TOKEN_TTL_SECS, group::AUTH).default("900").doc("Access-token lifetime (seconds).", "900"),
        SettingSpec::new(REFRESH_TOKEN_TTL_SECS, group::AUTH).default("15552000").doc("Refresh-token lifetime (seconds).", "15552000"),

        // ── Federation ──
        SettingSpec::new(FEDERATION_USE_HTTPS, group::FEDERATION).core().default("true")
            .doc("Use HTTPS for the initial /archypix-resolver/resolve query when resolving remote backends (subsequent calls use the scheme in the returned backend_url). Set false in local/Docker (HTTP) environments.", "true"),
        SettingSpec::new(FEDERATION_ALLOWED_PRIVATE_NETWORKS, group::FEDERATION).core().default("").restart_required()
            .doc("Private networks (IPs or CIDRs, comma-separated) this backend may contact as federation peers or their storage. Empty = public addresses only. Needed when another instance, its S3 or this instance's own domain resolves to a private address, as on a LAN.", "192.168.1.20,10.0.0.0/24"),
        SettingSpec::new(FEDERATION_JWT_TTL_SECS, group::FEDERATION).default("86400").doc("TTL of pairwise federation JWTs.", "86400"),
        SettingSpec::new(FEDERATION_BACKEND_CACHE_TTL_SECS, group::FEDERATION).default("3600").doc("TTL of the resolved backend-URL cache.", "3600"),
        SettingSpec::new(FEDERATION_REQUEST_TIMEOUT_MS, group::FEDERATION).default("10000").restart_required()
            .doc("Overall per-call HTTP timeout (ms) for outbound federation calls — bounds a slow peer. Rebuilds the client on restart.", "10000"),
        SettingSpec::new(FEDERATION_CONNECT_TIMEOUT_MS, group::FEDERATION).default("2000").restart_required()
            .doc("TCP/TLS connect timeout (ms) for outbound federation calls — a down peer fails fast. Rebuilds the client on restart.", "2000"),
        SettingSpec::new(FEDERATION_GRANT_WAIT_MS, group::FEDERATION).default("12000")
            .doc("How long (ms) a first-contact handshake polls Redis for the async grant callback.", "12000"),
        SettingSpec::new(FEDERATION_TOKEN_REFRESH_MARGIN_SECS, group::FEDERATION).default("300")
            .doc("Lead time (seconds) before a federation token expires at which it is proactively refreshed.", "300"),
        SettingSpec::new(TRACE_PROPAGATION_PEERS, group::OBSERVABILITY).default("")
            .doc("Global domains of federation peers sharing this operator's Jaeger; trace context flows only to these.", "peer.example.com"),

        // ── Workers & jobs ──
        SettingSpec::new(WORKER_JWT_SECRET, group::WORKERS).secret().doc("Shared secret for worker JWTs.", ""),
        SettingSpec::new(JOB_PROCESSING_TIMEOUT_SECS, group::WORKERS).default("600").routine("job_watchdog")
            .doc("How long a job may stay 'processing' before the watchdog resets it.", "600"),
        SettingSpec::new(JOB_WATCHDOG_INTERVAL_SECS, group::WORKERS).default("60").routine("job_watchdog")
            .doc("How often the stale-job watchdog scan runs.", "60"),
        SettingSpec::new(JOB_RETENTION_SECS, group::WORKERS).default("2592000").routine("job_cleanup")
            .doc("Age after a terminal job's completion at which cleanup deletes it.", "2592000"),
        SettingSpec::new(JOB_CLEANUP_INTERVAL_SECS, group::WORKERS).default("86400").routine("job_cleanup")
            .doc("How often terminal-job cleanup runs.", "86400"),

        // ── Pipeline & routines ──
        SettingSpec::new(PIPELINE_POLL_INTERVAL_SECS, group::PIPELINE).default("3600").routine("pipeline")
            .doc("How often the pipeline runs a recovery sweep (event-driven wakes are immediate).", "3600"),
        SettingSpec::new(PIPELINE_DEBOUNCE_MS, group::PIPELINE).default("5000").routine("pipeline")
            .doc("Debounce window (ms) coalescing a burst of pipeline wakes. 0 disables.", "5000"),
        SettingSpec::new(PIPELINE_CONCURRENCY, group::PIPELINE).default("4").routine("pipeline").restart_required()
            .doc("Max users whose pipeline runs concurrently (serial per user).", "4"),
        SettingSpec::new(PIPELINE_RETRY_BACKOFF_SECS, group::PIPELINE).default("60").routine("pipeline")
            .doc("Backoff (seconds) before retrying a failed share announce/unannounce.", "60"),
        SettingSpec::new(PIPELINE_BATCH_SLEEP_MS, group::PIPELINE).default("0").routine("pipeline")
            .doc("Optional sleep (ms) between picture batches for backpressure.", "0"),
        SettingSpec::new(EXIF_DRAIN_INTERVAL_SECS, group::PIPELINE).default("5").routine("exif_drain")
            .doc("Fallback sweep interval for the deferred-EXIF-job drain.", "5"),
        SettingSpec::new(EXIF_DRAIN_BATCH, group::PIPELINE).default("200").routine("exif_drain")
            .doc("Max pictures the EXIF drain turns into reconcile jobs per pass.", "200"),
        SettingSpec::new(EXIF_RECHECK_BATCH, group::PIPELINE).default("200").routine("exif_recheck")
            .doc("Max pictures the admin EXIF recheck sweep re-extracts per pass.", "200"),
        SettingSpec::new(INCOMPLETE_SCAN_PAUSE_MS, group::PIPELINE).default("300").routine("incomplete_scan")
            .doc("Pause (ms) between two photos of the admin's scan for incomplete originals.", "300"),
        SettingSpec::new(PURGE_SWEEP_INTERVAL_SECS, group::PIPELINE).default("3600").routine("purge_sweep")
            .doc("How often the trash purge sweep runs.", "3600"),
        SettingSpec::new(PURGE_SWEEP_BATCH, group::PIPELINE).default("200").routine("purge_sweep")
            .doc("Max pictures physically purged per sweep tick.", "200"),
        SettingSpec::new(STORAGE_RECONCILE_INTERVAL_SECS, group::PIPELINE).default("86400").routine("storage_reconcile")
            .doc("Period of the storage-usage reconcile (drift safety net).", "86400"),
        SettingSpec::new(TASK_QUEUE_CONCURRENCY, group::PIPELINE).default("4").restart_required()
            .doc("Max concurrency for general-purpose routines (tag-rename, unannounce pictures, etc.).", "4"),

        // ── Storage & quotas ──
        SettingSpec::new(DEFAULT_STORAGE_QUOTA_BYTES, group::STORAGE).default("0").doc("Initial quota (bytes) for a new user. 0 = unlimited.", "10737418240"),
        SettingSpec::new(STORAGE_RESERVATION_TTL_SECS, group::STORAGE).default_computed(|s| {
            Value::from(s.get(S3_PRESIGN_TTL_SECS) + 60)
        }, "{S3_PRESIGN_TTL_SECS} + 60").doc("TTL (seconds) of an in-flight upload reservation.", "3660"),
        SettingSpec::new(STORAGE_WARN_RATIO, group::STORAGE).default("0.8").doc("Usage ratio at which GET /me/storage reports 'warn'.", "0.8"),
        SettingSpec::new(STORAGE_CRITICAL_RATIO, group::STORAGE).default("0.9").doc("Usage ratio at which GET /me/storage reports 'critical'.", "0.9"),

        // ── S3 ──
        SettingSpec::new(S3_ENDPOINT, group::S3).core().doc("Server-side S3 endpoint.", "http://minio:9000"),
        SettingSpec::new(S3_PUBLIC_ENDPOINT, group::S3).core().default_computed(|s| Value::String(s.get(S3_ENDPOINT)), "{S3_ENDPOINT}")
            .doc("Public-facing S3 endpoint embedded in presigned URLs handed to browsers. Defaults to S3_ENDPOINT; override when the internal address (e.g. http://minio:9000) differs from what browsers reach (e.g. http://localhost:9000).", "http://localhost:9000"),
        SettingSpec::new(S3_WORKERS_ENDPOINT, group::S3).core().default_computed(|s| Value::String(s.get(S3_ENDPOINT)), "{S3_ENDPOINT}")
            .doc("S3 endpoint embedded in presigned URLs handed to worker processes. Defaults to S3_ENDPOINT; override when workers reach the store via a different address than browsers.", "http://minio:9000"),
        SettingSpec::new(S3_ACCESS_KEY, group::S3).secret().doc("S3 access key.", ""),
        SettingSpec::new(S3_SECRET_KEY, group::S3).secret().doc("S3 secret key.", ""),
        SettingSpec::new(S3_REGION, group::S3).core().default("us-east-1").doc("S3 region.", "us-east-1"),
        SettingSpec::new(S3_BUCKET, group::S3).core().nullable().doc("One bucket for pictures, versions and thumbnails, each under its own key prefix. Unset, each has its bucket (S3_BUCKET_PICTURES…). Choose before the first upload: a server whose pictures are elsewhere does not start.", "archypix"),
        SettingSpec::new(S3_ALLOW_MISSING_PICTURES, group::S3).core().default("false").doc("Start although none of the pictures looked for is in the storage, for a database restored without its files.", "false"),
        SettingSpec::new(S3_BUCKET_STAGING, group::S3).core().default("archypix-staging").doc("Temporary-upload bucket — a 1-day auto-expiration rule is applied at startup, so nothing else may use it.", "archypix-staging"),
        SettingSpec::new(S3_BUCKET_PICTURES, group::S3).core().default("archypix-pictures").doc("Current-picture bucket. This one and the four below are for servers without S3_BUCKET, and must all be distinct.", "archypix-pictures"),
        SettingSpec::new(S3_BUCKET_VERSIONS, group::S3).core().default("archypix-versions").doc("Version-snapshot bucket.", "archypix-versions"),
        SettingSpec::new(S3_BUCKET_SMALL, group::S3).core().default("archypix-small").doc("Small-thumbnail bucket.", "archypix-small"),
        SettingSpec::new(S3_BUCKET_MEDIUM, group::S3).core().default("archypix-medium").doc("Medium-thumbnail bucket.", "archypix-medium"),
        SettingSpec::new(S3_BUCKET_LARGE, group::S3).core().default("archypix-large").doc("Large-thumbnail bucket.", "archypix-large"),
        SettingSpec::new(S3_PRESIGN_TTL_SECS, group::S3).default("3600").doc("Presigned-URL lifetime (seconds).", "3600"),
        SettingSpec::new(S3_PRESIGN_CACHE_MARGIN_SECS, group::S3).default("600").doc("Safety margin (seconds) before a cached presign is considered stale.", "600"),

        // ── WebDAV ──
        SettingSpec::new(WEBDAV_MAX_UPLOAD_BYTES, group::WEBDAV).default("5368709120").doc("Upper bound on a single WebDAV PUT body (bytes).", "5368709120"),
        SettingSpec::new(WEBDAV_DROP_VERIFY_WINDOW_SECS, group::WEBDAV).default("600").doc("How long a drop inbox lists a file it received, so a client can verify its upload (seconds).", "600"),

        // ── Rate limits & caps ──
        SettingSpec::new(RATE_LIMIT_LOGIN_MAX, group::RATE_LIMITS).default("10").doc("Max failed logins per username and client IP per window.", "10"),
        SettingSpec::new(RATE_LIMIT_LOGIN_USER_MAX, group::RATE_LIMITS).default("100").doc("Max failed logins per username per window, from all addresses together.", "100"),
        SettingSpec::new(RATE_LIMIT_LOGIN_WINDOW_SECS, group::RATE_LIMITS).default("300").doc("Window (seconds) for the login and share-password limits.", "300"),
        SettingSpec::new(RATE_LIMIT_UNLOCK_MAX, group::RATE_LIMITS).default("10").doc("Max wrong passwords per public share and client IP per RATE_LIMIT_LOGIN_WINDOW_SECS.", "10"),
        SettingSpec::new(RATE_LIMIT_UNLOCK_SHARE_MAX, group::RATE_LIMITS).default("100").doc("Max wrong passwords per public share per RATE_LIMIT_LOGIN_WINDOW_SECS, from all addresses together.", "100"),
        SettingSpec::new(RATE_LIMIT_REGISTER_MAX, group::RATE_LIMITS).default("5").doc("Max registrations per client IP per window.", "5"),
        SettingSpec::new(RATE_LIMIT_REGISTER_WINDOW_SECS, group::RATE_LIMITS).default("3600").doc("Registration rate-limit window (seconds).", "3600"),
        SettingSpec::new(MAX_PENDING_OUTGOING_SHARES, group::RATE_LIMITS).default("100").doc("Max pending outgoing shares per user.", "100"),
        SettingSpec::new(MAX_PENDING_INCOMING_SHARES, group::RATE_LIMITS).default("200").doc("Max pending incoming shares per recipient.", "200"),
        SettingSpec::new(FEDERATION_RATE_MAX, group::RATE_LIMITS).default("6000").doc("Max authenticated federation messages per peer domain per window (never trips normal behaviour).", "6000"),
        SettingSpec::new(FEDERATION_RATE_WINDOW_SECS, group::RATE_LIMITS).default("60").doc("Window (seconds) for the per-peer federation-message rate limit.", "60"),
        SettingSpec::new(FEDERATION_AUTH_RATE_MAX, group::RATE_LIMITS).default("60").doc("Max federation token requests per source IP per FEDERATION_RATE_WINDOW_SECS (a peer asks once per token lifetime).", "60"),
        SettingSpec::new(FEDERATION_PRESIGN_RATE_MAX, group::RATE_LIMITS).default("12000").doc("Max federation presign requests per source IP per window (never trips normal behaviour).", "12000"),
        SettingSpec::new(FEDERATION_PRESIGN_RATE_WINDOW_SECS, group::RATE_LIMITS).default("60").doc("Window (seconds) for the per-IP federation presign rate limit.", "60"),
        SettingSpec::new(RATE_LIMIT_EVENT_RETENTION_SECS, group::RATE_LIMITS).default("86400").doc("Retention (seconds) of the per-minute recent-rate-limit-rejection buckets surfaced in the admin dashboard.", "86400"),
        SettingSpec::new(PUBLIC_UPLOAD_MAX_FILE_BYTES, group::RATE_LIMITS).default("104857600").doc("Max byte size of a single anonymous public-share contribution file.", "104857600"),
        SettingSpec::new(PUBLIC_UPLOAD_MAX_FILES_PER_REQUEST, group::RATE_LIMITS).default("50").doc("Max files in one anonymous public-share upload request.", "50"),
        SettingSpec::new(PUBLIC_UPLOAD_RATE_MAX, group::RATE_LIMITS).default("60").doc("Max anonymous public-share upload requests per IP+share per window.", "60"),
        SettingSpec::new(PUBLIC_UPLOAD_RATE_WINDOW_SECS, group::RATE_LIMITS).default("3600").doc("Window (seconds) for the anonymous public-share upload rate limit.", "3600"),
        SettingSpec::new(PUBLIC_SHARE_SESSION_TTL_SECS, group::RATE_LIMITS).default("3600").doc("Lifetime (seconds) of the JWT minted when a viewer unlocks a password-gated public share.", "3600"),

        // ── ML (feature 40 §17) ──
        SettingSpec::new(ML_ENABLED, group::ML).default("true").routine("ml_drain")
            .doc("Analyse pictures (image embedding + faces). Off: the drain enqueues nothing.", "true"),
        SettingSpec::new(ML_FACES_ENABLED, group::ML).default("true")
            .doc("Detect faces. Off: analyses carry no faces, instance-wide (bound when a job is claimed).", "true"),
        SettingSpec::new(ML_FACES_DEFAULT_FOR_NEW_USERS, group::ML).default("true")
            .doc("faces_enabled of a newly created user (faces and the people model).", "true"),
        SettingSpec::new(ML_DRAIN_INTERVAL_SECS, group::ML).default("60").routine("ml_drain")
            .doc("Backstop period of the ML drain (reuse, unsupported, stale, enqueue).", "60"),
        SettingSpec::new(ML_DRAIN_BATCH, group::ML).default("500").routine("ml_drain")
            .doc("Rows per ML drain step (reuse, unsupported, stale).", "500"),
        SettingSpec::new(ML_QUEUE_CAP, group::ML).default("500").routine("ml_drain")
            .doc("Live ml_analyze jobs the drain tops up to, once fewer than half remain.", "500"),
        SettingSpec::new(ML_GC_INTERVAL_SECS, group::ML).default("86400").routine("ml_gc")
            .doc("Period of the sweep deleting analyses no picture carries.", "86400"),
        SettingSpec::new(ML_TEXT_CACHE_TTL_DAYS, group::ML).default("30").routine("ml_gc")
            .doc("Days an unused search text embedding stays cached (prompts in use are kept).", "30"),
        SettingSpec::new(ML_MODELS_DIR, group::ML).core().default("/models")
            .doc("Where the backend keeps the text tower (downloaded on first use).", "/models"),
        SettingSpec::new(ML_TEXT_IDLE_UNLOAD_SECS, group::ML).default("300")
            .doc("Unload the text encoder after this long unused (seconds).", "300"),
        SettingSpec::new(ML_CONCEPTS_DEFAULT_LIST, group::ML)
            .default("screenshot,document,receipt,whiteboard,meme,food,landscape,selfie")
            .doc("Starter concepts offered when creating a concepts model (comma-separated, any language).", "screenshot,document,receipt"),
        // Defaults are the model set's constants (archypix_ml::thresholds); a change re-solves every model.
        SettingSpec::new(ML_SIM_AUTO, group::ML).default_computed(|_| threshold(th::SIM_AUTO), "SIM_AUTO").routine(MODELS)
            .doc("Face cosine to a person's prototype for automatic placement.", "0.4"),
        SettingSpec::new(ML_SIM_PLAUSIBLE, group::ML).default_computed(|_| threshold(th::SIM_PLAUSIBLE), "SIM_PLAUSIBLE").routine(MODELS)
            .doc("Looser face cosine for placing a manually tagged (or identity-hinted) person.", "0.25"),
        SettingSpec::new(ML_SIM_SAME, group::ML).default_computed(|_| threshold(th::SIM_SAME), "SIM_SAME").routine(MODELS)
            .doc("Bootstrap: face cosine every kept face must reach to the others.", "0.4"),
        SettingSpec::new(ML_SIM_MERGE, group::ML).default_computed(|_| threshold(th::SIM_MERGE), "SIM_MERGE").routine(MODELS)
            .doc("Prototype cosine merging an unnamed person into a named one (named pairs: a suggestion).", "0.5"),
        SettingSpec::new(ML_CONCEPT_THRESHOLD, group::ML).default_computed(|_| threshold(th::CONCEPT_DEFAULT_THRESHOLD), "CONCEPT_DEFAULT_THRESHOLD").routine(MODELS)
            .doc("Default zero-shot probability for a concept (and a concept_score rule without min).", "0.003"),
        SettingSpec::new(ML_PROBE_THRESHOLD, group::ML).default_computed(|_| threshold(th::PROBE_DEFAULT_THRESHOLD), "PROBE_DEFAULT_THRESHOLD").routine(MODELS)
            .doc("Default probability of a learned concept probe.", "0.5"),

        // ── Registration ──
        SettingSpec::new(ADMIN_SETUP, group::REGISTRATION).core().default("auto")
            .doc("The setup link printed at start-up, which creates an administrator (feature 43 §5): auto (while this backend has no user), force (always, to recover from a lost administrator), off.", "auto"),
        SettingSpec::new(REGISTRATION_MODE, group::REGISTRATION).default("admin_invite")
            .doc("Who may register — **standalone mode only** (behind a resolver the resolver's own registration_mode is authoritative): open (anyone), invite (any user mints invites), admin_invite (only admins mint).", "open"),
        SettingSpec::new(STARTER_PACK, group::REGISTRATION).default("years,timeline,people,kinds,videos,portraits,library")
            .doc("Starter pieces seeded into a new account (feature 41 §2): years, timeline, people, kinds, videos, portraits, library. Empty seeds nothing.", "years,library"),

        // ── Demo (feature 42) ──
        SettingSpec::new(DEMO_FIXTURE_DIR, group::DEMO).core().nullable().restart_required()
            .doc("Demo mode: the fixture folder (manifest.toml + pictures). Set ⇒ the instance is read-only over HTTP and the demo_seed routine rebuilds the demo accounts from it (feature 42).", "/demo/fixture"),
        SettingSpec::new(DEMO_NAMING_TIMEOUT_SECS, group::DEMO).default("1800")
            .doc("How long the demo seed waits for each people anchor to be placed in a group before leaving that person unnamed.", "1800"),
    ]
}

// ── Composed / derived values (multi-field; free functions over the settings) ────

pub fn back_scheme(s: &Settings) -> &'static str {
    if s.get(keys::BACK_USE_HTTPS) {
        "https"
    } else {
        "http"
    }
}
pub fn federation_scheme(s: &Settings) -> &'static str {
    if s.get(keys::FEDERATION_USE_HTTPS) {
        "https"
    } else {
        "http"
    }
}
/// Demo mode (feature 42): a fixture folder is configured.
pub fn demo_mode(s: &Settings) -> bool {
    s.get(keys::DEMO_FIXTURE_DIR).is_some_and(|d| !d.trim().is_empty())
}

/// Where the setup page is, when known: `FRONT_URL`, else the first explicit CORS origin.
pub fn front_url(s: &Settings) -> Option<String> {
    let origin = || s.get(keys::CORS_ORIGINS).into_iter().find(|o| o != "*");
    let url = s.get(keys::FRONT_URL).or_else(origin)?;
    Some(url.trim_end_matches('/').to_string())
}

pub fn public_base_url(s: &Settings) -> String {
    format!("{}://{}", back_scheme(s), s.get(keys::BACK_DOMAIN))
}
pub fn database_url(s: &Settings) -> String {
    build_pg_url(
        &s.get(keys::DB_HOST),
        s.get(keys::DB_PORT),
        &s.get(keys::DB_USER),
        s.get(keys::DB_PASSWORD).as_deref(),
        &s.get(keys::DB_NAME),
    )
}
pub fn database_url_masked(s: &Settings) -> String {
    let pw = if s.get(keys::DB_PASSWORD).is_some() {
        Some("***")
    } else {
        None
    };
    build_pg_url(
        &s.get(keys::DB_HOST),
        s.get(keys::DB_PORT),
        &s.get(keys::DB_USER),
        pw,
        &s.get(keys::DB_NAME),
    )
}
pub fn redis_url(s: &Settings) -> String {
    build_redis_url(
        &s.get(keys::REDIS_HOST),
        s.get(keys::REDIS_PORT),
        s.get(keys::REDIS_USER).as_deref(),
        s.get(keys::REDIS_PASSWORD).as_deref(),
        s.get(keys::REDIS_DB) as u8,
    )
}
pub fn redis_url_masked(s: &Settings) -> String {
    let pw = if s.get(keys::REDIS_PASSWORD).is_some() {
        Some("***")
    } else {
        None
    };
    build_redis_url(
        &s.get(keys::REDIS_HOST),
        s.get(keys::REDIS_PORT),
        s.get(keys::REDIS_USER).as_deref(),
        pw,
        s.get(keys::REDIS_DB) as u8,
    )
}

fn build_pg_url(host: &str, port: u16, user: &str, password: Option<&str>, db: &str) -> String {
    match password {
        Some(pw) => format!("postgres://{user}:{pw}@{host}:{port}/{db}"),
        None => format!("postgres://{user}@{host}:{port}/{db}"),
    }
}
fn build_redis_url(
    host: &str,
    port: u16,
    user: Option<&str>,
    password: Option<&str>,
    db: u8,
) -> String {
    match (user, password) {
        (Some(u), Some(pw)) => format!("redis://{u}:{pw}@{host}:{port}/{db}"),
        (None, Some(pw)) => format!("redis://:{pw}@{host}:{port}/{db}"),
        (Some(u), None) => format!("redis://{u}@{host}:{port}/{db}"),
        (None, None) => format!("redis://{host}:{port}/{db}"),
    }
}

// ── Loading ──────────────────────────────────────────────────────────────────────

/// Load from `default → env` only (no DB yet) — the first boot step, before the DB is reachable
/// (connection settings themselves live here). Reload with DB overrides once connected.
pub fn load_env_only() -> anyhow::Result<Arc<Settings>> {
    dotenvy::dotenv().ok();
    let settings = Settings::load(&registry(), &HashMap::new())?;
    validate(&settings)?;
    Ok(Arc::new(settings))
}

/// At start-up, drop the registration-mode override the environment shadows: it must not come back the day
/// the variable goes (feature 43 §5.8).
pub async fn drop_shadowed_registration_mode(settings: &Settings, db: &sqlx::PgPool) -> anyhow::Result<()> {
    if settings.is_locked(keys::REGISTRATION_MODE) {
        AppSettingsRepository::delete(db, keys::REGISTRATION_MODE.as_str()).await?;
    }
    Ok(())
}

/// Merge in the DB runtime overrides and publish (after the DB is connected).
pub async fn reload_from_db(settings: &Settings, db: &sqlx::PgPool) -> anyhow::Result<()> {
    let overrides = AppSettingsRepository::load_all(db).await?;
    settings.reload(&overrides)?;
    validate(settings)?;
    th::set(ml_thresholds(settings));
    Ok(())
}

/// The model routine, which a threshold change wakes in full.
pub const MODELS: &str = "grouping_models";

/// An `f32` constant as its shortest decimal (`0.3`, not `0.30000001`).
fn threshold(x: f32) -> Value {
    x.to_string()
        .parse::<f64>()
        .map_or(Value::Null, Value::from)
}

/// The tunable ML thresholds in `s` (feature 40 §17).
fn ml_thresholds(s: &Settings) -> th::Tuned {
    use keys::*;
    let f = |k| s.get(k) as f32;
    th::Tuned {
        sim_auto: f(ML_SIM_AUTO),
        sim_plausible: f(ML_SIM_PLAUSIBLE),
        sim_same: f(ML_SIM_SAME),
        sim_merge: f(ML_SIM_MERGE),
        concept: f(ML_CONCEPT_THRESHOLD),
        probe: f(ML_PROBE_THRESHOLD),
    }
}

/// Whether writing `value` to `key` (`None`: reset to the default) keeps the thresholds valid.
pub fn check_ml_threshold(s: &Settings, key: &str, value: Option<&Value>) -> Result<(), String> {
    use keys::*;
    let mut t = ml_thresholds(s);
    let slots = [
        (ML_SIM_AUTO, &mut t.sim_auto, th::SIM_AUTO),
        (ML_SIM_PLAUSIBLE, &mut t.sim_plausible, th::SIM_PLAUSIBLE),
        (ML_SIM_SAME, &mut t.sim_same, th::SIM_SAME),
        (ML_SIM_MERGE, &mut t.sim_merge, th::SIM_MERGE),
        (
            ML_CONCEPT_THRESHOLD,
            &mut t.concept,
            th::CONCEPT_DEFAULT_THRESHOLD,
        ),
        (
            ML_PROBE_THRESHOLD,
            &mut t.probe,
            th::PROBE_DEFAULT_THRESHOLD,
        ),
    ];
    let Some((_, field, default)) = slots.into_iter().find(|(k, _, _)| k.as_str() == key) else {
        return Ok(());
    };
    *field = value.and_then(Value::as_f64).map_or(default, |x| x as f32);
    t.validate()
}

/// Settings re-read at most this often by [`sync_from_db`].
const SYNC_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// Re-read the DB overrides and republish the ML thresholds, at most every [`SYNC_EVERY`]: the
/// pipeline and the model routine call it per run, so every replica solves with the same values.
pub async fn sync_from_db(settings: &Settings, db: &sqlx::PgPool) {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_some_and(|t| t.elapsed() < SYNC_EVERY) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let synced = async {
        let overrides = AppSettingsRepository::load_all(db).await?;
        settings.reload(&overrides)?;
        anyhow::Ok(())
    };
    if let Err(e) = synced.await {
        tracing::warn!(error = %e, "settings sync failed; keeping the current snapshot");
    }
    publish_ml_thresholds(settings);
}

/// Publish the thresholds to `archypix_ml`; an invalid set (refused on write) keeps the previous.
pub fn publish_ml_thresholds(s: &Settings) {
    let t = ml_thresholds(s);
    match t.validate() {
        Ok(()) => th::set(t),
        Err(e) => tracing::warn!(error = %e, "invalid ML thresholds ignored"),
    }
}

/// Cross-field invariants not expressible per-field.
fn validate(s: &Settings) -> anyhow::Result<()> {
    use keys::*;
    let own_buckets = [
        S3_BUCKET_PICTURES,
        S3_BUCKET_VERSIONS,
        S3_BUCKET_SMALL,
        S3_BUCKET_MEDIUM,
        S3_BUCKET_LARGE,
    ];
    let mut buckets = vec![S3_BUCKET_STAGING];
    if let Some(bucket) = s.get(S3_BUCKET) {
        if bucket == s.get(S3_BUCKET_STAGING) {
            anyhow::bail!("S3_BUCKET and S3_BUCKET_STAGING both name {bucket:?}: what is in staging expires.");
        }
        if let Some(own) = own_buckets.iter().find(|b| s.snapshot().source(**b) != Source::Default) {
            anyhow::bail!(
                "S3_BUCKET and {} are both set. Keep S3_BUCKET on a new server, and the separate \
                 buckets on one that has pictures in them.",
                own.env_name()
            );
        }
    } else {
        // Pictures and thumbnails share their keys: a shared bucket overwrites originals.
        buckets.extend(own_buckets);
    }
    for (i, a) in buckets.iter().enumerate() {
        if let Some(b) = buckets[i + 1..].iter().find(|b| s.get(**b) == s.get(*a)) {
            anyhow::bail!(
                "{} and {} both name the bucket {:?}: they must be distinct (or set S3_BUCKET alone, on \
                 a new server).",
                a.env_name(),
                b.env_name(),
                s.get(*a)
            );
        }
    }
    if s.get(USE_RESOLVER) && s.get(RESOLVER_JWT_SECRET).is_none() {
        anyhow::bail!("RESOLVER_JWT_SECRET must be set when USE_RESOLVER=true.");
    }
    let resolver_secret = s.get(USE_RESOLVER).then(|| s.get(RESOLVER_JWT_SECRET)).flatten();
    for (name, secret) in [
        (JWT_SECRET.env_name(), Some(s.get(JWT_SECRET))),
        (WORKER_JWT_SECRET.env_name(), Some(s.get(WORKER_JWT_SECRET))),
        (RESOLVER_JWT_SECRET.env_name(), resolver_secret),
    ] {
        if let Some(secret) = secret {
            check_secret(&name, &secret).map_err(anyhow::Error::msg)?;
        }
    }
    TrustedProxies::parse(&s.get(TRUSTED_PROXIES)).map_err(anyhow::Error::msg)?;
    crate::clients::outbound::allowed_private_networks(s).map_err(anyhow::Error::msg)?;
    ml_thresholds(s).validate().map_err(anyhow::Error::msg)?;
    Ok(())
}

// ── Test helpers ─────────────────────────────────────────────────────────────────

/// Build settings for tests (no process-env dependency). `overrides` are `(ENV_NAME, value)` pairs,
/// so even core fields can be customised.
pub fn test_settings_with(overrides: &[(&str, &str)]) -> Arc<Settings> {
    let mut env: HashMap<String, String> = [
        ("DB_HOST", "localhost"),
        ("DB_NAME", "test"),
        ("REDIS_HOST", "localhost"),
        ("BACK_DOMAIN", "backend.test.com"),
        ("BACK_USE_HTTPS", "false"),
        ("GLOBAL_DOMAIN", "test.com"),
        ("USE_RESOLVER", "false"),
        ("FEDERATION_USE_HTTPS", "false"),
        // The test servers listen on 127.0.0.1.
        ("FEDERATION_ALLOWED_PRIVATE_NETWORKS", "127.0.0.0/8"),
        (
            "JWT_SECRET",
            "test_jwt_secret_must_be_long_enough_for_hmac_sha256",
        ),
        (
            "WORKER_JWT_SECRET",
            "test_worker_secret_must_be_long_enough_also",
        ),
        ("S3_ENDPOINT", "http://localhost:9000"),
        ("S3_ACCESS_KEY", "minioadmin"),
        ("S3_SECRET_KEY", "minioadmin"),
        ("REGISTRATION_MODE", "open"),
        ("PIPELINE_DEBOUNCE_MS", "0"),
        ("TASK_QUEUE_CONCURRENCY", "1"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    for (k, v) in overrides {
        env.insert(k.to_string(), v.to_string());
    }
    let lookup = move |k: &str| env.get(k).cloned();
    Arc::new(
        Settings::load_with_env(&registry(), &HashMap::new(), &lookup)
            .expect("test settings must load"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_a_shared_bucket() {
        assert!(validate(&test_settings_with(&[])).is_ok());
        let shared = test_settings_with(&[("S3_BUCKET_PICTURES", "media"), ("S3_BUCKET_LARGE", "media")]);
        let err = validate(&shared).unwrap_err().to_string();
        assert!(err.contains("S3_BUCKET_PICTURES and S3_BUCKET_LARGE"), "{err}");
        let staging = test_settings_with(&[("S3_BUCKET_STAGING", "archypix-versions")]);
        assert!(validate(&staging).is_err());

        let single = |more: &[(&str, &str)]| {
            validate(&test_settings_with(&[&[("S3_BUCKET", "photos")], more].concat()))
        };
        assert!(single(&[]).is_ok());
        assert!(single(&[("S3_BUCKET_STAGING", "photos")]).is_err());
        assert!(single(&[("S3_BUCKET_SMALL", "thumbs")]).is_err());
    }

    #[test]
    fn validate_rejects_weak_secrets() {
        for (name, value) in [("JWT_SECRET", "short"), ("WORKER_JWT_SECRET", "change-me-in-production")] {
            let err = validate(&test_settings_with(&[(name, value)])).unwrap_err().to_string();
            assert!(err.starts_with(name), "{err}");
        }
        let fleet = |on| test_settings_with(&[("USE_RESOLVER", on), ("RESOLVER_JWT_SECRET", "short")]);
        assert!(validate(&fleet("true")).is_err());
        assert!(validate(&fleet("false")).is_ok(), "unused");
    }

    #[test]
    fn validate_rejects_unparsable_networks() {
        assert!(validate(&test_settings_with(&[("TRUSTED_PROXIES", "172.30.0.10, fd00::/8")])).is_ok());
        assert!(validate(&test_settings_with(&[("TRUSTED_PROXIES", "traefik")])).is_err());
        let nets = test_settings_with(&[("FEDERATION_ALLOWED_PRIVATE_NETWORKS", "lan")]);
        assert!(validate(&nets).unwrap_err().to_string().contains("FEDERATION_ALLOWED"));
    }
}
