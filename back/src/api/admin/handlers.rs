use crate::api::admin::models::{
    AdminJobResponse, AdminUserResponse, ConsistencyResponse, CreateUserRequest,
    ErroredShareResponse, FederationInstanceResponse, InstanceHealthResponse,
    InstanceStatsResponse, ListJobsQuery, PageQuery, UpdateUserRequest, UserStatsResponse,
};
use crate::api::middleware::auth_admin::AuthAdmin;
use crate::infra::redis::{cache_get_json, cache_set_json_ex, RedisKey};
use crate::infra::s3::{self, Kind};
use crate::infra::settings::keys;
use crate::repository::admin::AdminRepository;
use crate::repository::incomplete_scan::IncompleteScanRepository;
use crate::repository::share::{IncomingShareRepository, OutgoingShareRepository};
use crate::repository::user::UserRepository;
use crate::services::{self, users::NewUser};
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::extract::{Path, Query, State};
use axum::Json;
use uuid::Uuid;

const INSTANCE_STATS_TTL: u64 = 60;
const USER_STATS_TTL: u64 = 120;

// ── User management ───────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn list_users(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<Vec<AdminUserResponse>>, AppError> {
    let users = AdminRepository::list_users_with_storage(&state.db).await?;
    Ok(Json(
        users.into_iter().map(AdminUserResponse::from).collect(),
    ))
}

#[tracing::instrument(skip(_auth, state, payload), fields(user = %_auth.claims.sub, created_user = %payload.username))]
pub async fn create_user(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Json(payload): Json<CreateUserRequest>,
) -> Result<Json<AdminUserResponse>, AppError> {
    let user = services::users::create_user(
        &state.db,
        NewUser {
            username: &payload.username,
            email: &payload.email,
            display_name: &payload.display_name,
            password: &payload.password,
            is_admin: payload.is_admin.unwrap_or(false),
            quota_bytes: Some(state.settings.get(keys::DEFAULT_STORAGE_QUOTA_BYTES)),
            ..Default::default()
        },
    )
    .await?;
    services::users::welcome(&state, user.id).await;
    Ok(Json(AdminUserResponse {
        id: user.id,
        username: user.username,
        email: user.email,
        display_name: user.display_name,
        is_admin: user.is_admin,
        storage_bytes: 0,
        quota_bytes: (state.settings.get(keys::DEFAULT_STORAGE_QUOTA_BYTES) > 0)
            .then_some(state.settings.get(keys::DEFAULT_STORAGE_QUOTA_BYTES)),
        breakdown: Default::default(),
        usage_ratio: None,
    }))
}

#[tracing::instrument(skip(_auth, state, payload), fields(user = %_auth.claims.sub, target_user_id = %user_id))]
pub async fn update_user(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Json(payload): Json<UpdateUserRequest>,
) -> Result<Json<AdminUserResponse>, AppError> {
    // First, so a policy violation leaves the rest unchanged.
    if let Some(password) = payload.password.as_deref() {
        crate::services::users::set_password(&state.db, user_id, password).await?;
    }
    let user = UserRepository::update(
        &state.db,
        user_id,
        payload.display_name.as_deref(),
        payload.is_admin,
    )
    .await?;
    // Quota update (feature 22 §8.3): `Some(v)` sets/clears the cap. Lowering below current usage
    // leaves stored bytes intact and blocks new writes until the user frees space.
    if let Some(quota) = payload.storage_quota_bytes {
        crate::repository::user_storage::UserStorageRepository::set_quota(
            &state.db, user_id, quota,
        )
        .await?;
    }
    let storage =
        crate::repository::user_storage::UserStorageRepository::get(&state.db, user_id).await?;
    let quota_bytes =
        crate::repository::user_storage::UserStorageRepository::get_quota(&state.db, user_id)
            .await?;
    let storage_bytes = storage.billed_total();
    let usage_ratio = quota_bytes
        .filter(|q| *q > 0)
        .map(|q| storage_bytes as f64 / q as f64);
    Ok(Json(AdminUserResponse {
        id: user.id,
        username: user.username,
        email: user.email,
        display_name: user.display_name,
        is_admin: user.is_admin,
        storage_bytes,
        quota_bytes,
        breakdown: storage,
        usage_ratio,
    }))
}

const STORAGE_AUDIT_TTL: u64 = 300;

/// `GET /api/admin/users/{id}/storage-audit` — the S3 truth check (feature 22 §8.3). Walks the
/// user's objects of each kind and returns measured `(object_count, bytes)` per kind
/// alongside the DB breakdown and a drift figure. Redis-cached (listing cost scales with objects).
#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, target_user_id = %user_id))]
pub async fn storage_audit(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AppError> {
    if let Some(cached) =
        cache_get_json::<serde_json::Value>(state.cache.as_ref(), RedisKey::StorageAudit(user_id))
            .await?
    {
        return Ok(Json(cached));
    }

    let measure = |at: s3::Location| {
        let storage = state.storage.clone();
        async move { storage.prefix_usage(&at.bucket, &at.key).await }
    };
    let owned = |kind: Kind| measure(kind.of_user(&state.settings, user_id));

    let pictures = owned(Kind::Original).await?;
    let versions = owned(Kind::Version).await?;
    let small = owned(Kind::Small).await?;
    let medium = owned(Kind::Medium).await?;
    let large = owned(Kind::Large).await?;
    let staging = measure(s3::uploads_of_user(&state.settings, user_id)).await?;

    let breakdown =
        crate::repository::user_storage::UserStorageRepository::get(&state.db, user_id).await?;
    let db_billed = breakdown.billed_total();
    let s3_billed = pictures.total_bytes + versions.total_bytes;
    let thumbnails_bytes = small.total_bytes + medium.total_bytes + large.total_bytes;

    let body = serde_json::json!({
        "buckets": {
            "pictures": pictures,
            "versions": versions,
            "thumbnails_small": small,
            "thumbnails_medium": medium,
            "thumbnails_large": large,
            "staging": staging,
        },
        "thumbnails_bytes": thumbnails_bytes,
        "db_breakdown": breakdown,
        "db_billed_bytes": db_billed,
        "s3_billed_bytes": s3_billed,
        // DB counter minus S3-measured originals+versions; nonzero → drift to reconcile.
        "drift_bytes": db_billed - s3_billed,
    });

    let _ = cache_set_json_ex(
        state.cache.as_ref(),
        RedisKey::StorageAudit(user_id),
        &body,
        STORAGE_AUDIT_TTL,
    )
    .await;
    Ok(Json(body))
}

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, target_user_id = %user_id))]
pub async fn delete_user(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AppError> {
    crate::services::users::delete_user(
        &state.db,
        state.cache.as_ref(),
        state.storage.as_ref(),
        &state.settings,
        user_id,
    )
    .await?;
    Ok(Json(serde_json::json!({ "deleted": true })))
}

// ── Instance health ───────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn get_instance(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<InstanceHealthResponse>, AppError> {
    let db_connected = sqlx::query_scalar!("SELECT 1 AS ping")
        .fetch_one(&state.db)
        .await
        .is_ok();

    let redis_connected = state
        .cache
        .get_str(RedisKey::UploadSession(Uuid::nil()))
        .await
        .is_ok();

    let last_worker_activity_at = AdminRepository::instance_stats(&state.db)
        .await
        .ok()
        .and_then(|s| {
            s.last_worker_activity_at
                .map(|dt| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        });

    Ok(Json(InstanceHealthResponse {
        global_domain: state.settings.get(keys::GLOBAL_DOMAIN).clone(),
        back_domain: state.settings.get(keys::BACK_DOMAIN).clone(),
        db_connected,
        redis_connected,
        last_worker_activity_at,
    }))
}

// ── Instance-wide analytics (cached) ─────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn get_instance_stats(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<InstanceStatsResponse>, AppError> {
    if let Some(cached) =
        cache_get_json::<InstanceStatsResponse>(state.cache.as_ref(), RedisKey::AdminStats).await?
    {
        return Ok(Json(cached));
    }

    let stats = AdminRepository::instance_stats(&state.db).await?;
    let _ = cache_set_json_ex(
        state.cache.as_ref(),
        RedisKey::AdminStats,
        &stats,
        INSTANCE_STATS_TTL,
    )
    .await;
    Ok(Json(stats))
}

// ── Per-user analytics (cached) ───────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, target_user_id = %user_id))]
pub async fn get_user_stats(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<UserStatsResponse>, AppError> {
    UserRepository::find_by_id(&state.db, user_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let key = RedisKey::AdminUserStats(user_id);
    if let Some(cached) = cache_get_json::<UserStatsResponse>(state.cache.as_ref(), key).await? {
        return Ok(Json(cached));
    }

    let stats = AdminRepository::user_stats(&state.db, user_id).await?;
    let _ = cache_set_json_ex(state.cache.as_ref(), key, &stats, USER_STATS_TTL).await;
    Ok(Json(stats))
}

// ── User shares ───────────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, target_user_id = %user_id))]
pub async fn get_user_shares(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AppError> {
    UserRepository::find_by_id(&state.db, user_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let outgoing = OutgoingShareRepository::list_by_owner(&state.db, user_id).await?;
    let incoming = IncomingShareRepository::list_by_recipient(&state.db, user_id).await?;

    Ok(Json(serde_json::json!({
        "outgoing": outgoing,
        "incoming": incoming,
    })))
}

// ── Pipeline wake ─────────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, target_user_id = %user_id))]
pub async fn wake_user_pipeline(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AppError> {
    UserRepository::find_by_id(&state.db, user_id)
        .await?
        .ok_or(AppError::NotFound)?;

    state.routines.pipeline.trigger(user_id);
    Ok(Json(serde_json::json!({ "woken": true })))
}

// ── Bulk thumbnail / content-hash regeneration ─────────────────────────────────

/// Request body for `POST /api/admin/pictures/regenerate-thumbnails`.
#[derive(Debug, serde::Deserialize)]
pub struct RegenerateThumbnailsRequest {
    /// `"missing"` (default) — only owned pictures with a thumbnailable MIME, no thumbnail, older
    /// than 30 minutes (failed/never-run jobs). `"all"` — every owned picture (e.g. to recompute
    /// `content_hash` library-wide).
    #[serde(default)]
    pub scope: RegenScope,
    /// When `true`, the job also re-extracts EXIF from the file (`is_initial`); default `false` —
    /// recompute thumbnails/hashes/`content_hash` only, leaving stored EXIF untouched.
    #[serde(default)]
    pub reextract_exif: bool,
    /// Safety cap on how many jobs to enqueue in one call (1–100000, default 10000).
    pub limit: Option<i64>,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegenScope {
    #[default]
    Missing,
    All,
}

#[tracing::instrument(skip(_auth, state, body), fields(user = %_auth.claims.sub))]
pub async fn regenerate_thumbnails(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Json(body): Json<RegenerateThumbnailsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let only_missing = matches!(body.scope, RegenScope::Missing);
    let limit = body.limit.unwrap_or(10_000).clamp(1, 100_000);
    let enqueued =
        services::jobs::regenerate_thumbnails(&state.db, only_missing, body.reextract_exif, limit)
            .await?;
    // The jobs are owned per-picture; workers will pick them up by polling. No pipeline wake needed
    // (gen_thumbnail completion wakes the owner's pipeline for dedup/announce on its own).
    Ok(Json(serde_json::json!({ "enqueued": enqueued })))
}

// ── EXIF recheck sweep (feature 33 §8) ────────────────────────────────────────

/// Request body for `POST /api/admin/pictures/recheck-exif`.
#[derive(Debug, Default, serde::Deserialize)]
pub struct RecheckExifRequest {
    /// Which worklist to drain. `mime` (default) after an allowlist bump, `file` after an engine
    /// upgrade, `failed` after a tool outage, `synced` after the extractor learns a new field.
    #[serde(default)]
    pub scope: crate::domain::routine::RecheckScope,
    /// Optional narrowing of the `mime` scope to the MIME types that just became supported.
    #[serde(default)]
    pub mime_types: Vec<String>,
}

/// Hands the work to the recheck routine: a matching sweep can be the whole library, so the bounded
/// batch per tick is what keeps an allowlist bump from being an incident.
#[tracing::instrument(skip(_auth, state, body), fields(user = %_auth.claims.sub))]
pub async fn recheck_exif(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Json(body): Json<RecheckExifRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let mime_types = body
        .mime_types
        .iter()
        .filter_map(|m| archypix_common::mime::normalize_mime_type(m))
        .collect();
    state
        .routines
        .exif_recheck
        .trigger(crate::domain::routine::ExifRecheckInput {
            scope: body.scope,
            mime_types,
        });
    Ok(Json(serde_json::json!({ "started": true })))
}

// ── Scan for incomplete originals (feature 45 §3) ─────────────────────────────

/// `GET /api/admin/pictures/incomplete-scan`
#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn get_incomplete_scan(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<services::incomplete::ScanReport>, AppError> {
    Ok(Json(services::incomplete::report(&state.db).await?))
}

/// `POST /api/admin/pictures/incomplete-scan/start` — resumes a stopped scan.
#[tracing::instrument(skip(auth, state), fields(user = %auth.claims.sub))]
pub async fn start_incomplete_scan(
    auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<services::incomplete::ScanReport>, AppError> {
    IncompleteScanRepository::start(&state.db).await?;
    state.routines.incomplete_scan.trigger(());
    get_incomplete_scan(auth, State(state)).await
}

/// `POST /api/admin/pictures/incomplete-scan/stop`
#[tracing::instrument(skip(auth, state), fields(user = %auth.claims.sub))]
pub async fn stop_incomplete_scan(
    auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<services::incomplete::ScanReport>, AppError> {
    IncompleteScanRepository::stop(&state.db).await?;
    get_incomplete_scan(auth, State(state)).await
}

// ── Edits taken for written (feature 31 §3.5) ─────────────────────────────────

/// `GET /api/admin/pictures/unwritten-edits` — names the fields, never their values.
#[tracing::instrument(skip(_auth, state, page), fields(user = %_auth.claims.sub))]
pub async fn list_unwritten_edits(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Query(page): Query<PageQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (total, pictures) =
        services::jobs::list_unwritten_edits(&state.db, page.limit.clamp(1, 200), page.offset)
            .await?;
    Ok(Json(serde_json::json!({ "total": total, "pictures": pictures })))
}

/// `POST /api/admin/pictures/unwritten-edits/write`
#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn write_unwritten_edits(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let queued =
        services::jobs::write_unwritten_edits(&state.db, &state.routines.exif_drain).await?;
    Ok(Json(serde_json::json!({ "queued": queued })))
}

// ── ML analysis retry / re-analysis (feature 40 §5.3) ─────────────────────────

/// `POST /api/admin/pictures/retry-ml` — `failed` rows back to `pending`, then a
/// drain pass enqueues them.
#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn retry_ml(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let reset = services::ml::retry_failed(&state.db, &state.settings).await?;
    state.routines.ml_drain.trigger(());
    Ok(Json(serde_json::json!({ "reset": reset })))
}

/// `POST /api/admin/pictures/reanalyze-ml` — flag every analysis for re-analysis; each stays live
/// until its replacement lands, face corrections carried over.
#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn reanalyze_ml(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let flagged = services::ml::request_reanalysis(&state.db).await?;
    state.routines.ml_drain.trigger(());
    Ok(Json(serde_json::json!({ "flagged": flagged })))
}

// ── Job list ──────────────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state, query), fields(user = %_auth.claims.sub))]
pub async fn list_jobs(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Query(query): Query<ListJobsQuery>,
) -> Result<Json<Vec<AdminJobResponse>>, AppError> {
    let limit = query.limit.clamp(1, 200);
    let jobs = AdminRepository::list_jobs(
        &state.db,
        query.status,
        query.job_type,
        query.user_id,
        limit,
        query.offset,
    )
    .await?;
    Ok(Json(jobs))
}

// ── Stale jobs ────────────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn list_stale_jobs(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<Vec<AdminJobResponse>>, AppError> {
    let jobs = AdminRepository::list_stale_jobs(
        &state.db,
        state.settings.get(keys::JOB_PROCESSING_TIMEOUT_SECS),
    )
        .await?;
    Ok(Json(jobs))
}

// ── Job reset ─────────────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, job_id = %job_id))]
pub async fn reset_job(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(job_id): Path<Uuid>,
) -> Result<Json<AdminJobResponse>, AppError> {
    AdminRepository::reset_job(&state.db, job_id)
        .await?
        .ok_or(AppError::NotFound)
        .map(Json)
}

// ── Job cancel ────────────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, job_id = %job_id))]
pub async fn cancel_job(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(job_id): Path<Uuid>,
) -> Result<Json<AdminJobResponse>, AppError> {
    AdminRepository::cancel_job(&state.db, job_id)
        .await?
        .ok_or(AppError::NotFound)
        .map(Json)
}

// ── Errored shares (global) ───────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn list_errored_shares(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<Vec<ErroredShareResponse>>, AppError> {
    let shares = AdminRepository::list_errored_shares(&state.db).await?;
    Ok(Json(shares))
}

// ── Force-reconcile a share ───────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub, share_id = %share_id))]
pub async fn force_reconcile_share(
    _auth: AuthAdmin,
    State(state): State<AppState>,
    Path(share_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AppError> {
    let owner_id = AdminRepository::clear_share_backoff(&state.db, share_id)
        .await?
        .ok_or(AppError::NotFound)?;

    state.routines.pipeline.trigger(owner_id);
    Ok(Json(serde_json::json!({ "reconcile_triggered": true })))
}

// ── Active federation connections (Redis token cache) ─────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn list_active_federation_connections(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<Vec<String>>, AppError> {
    let keys = state.cache.scan_keys("federation:token:*").await?;
    const PREFIX: &str = "federation:token:";
    let mut domains: Vec<String> = keys
        .into_iter()
        .filter_map(|k| k.strip_prefix(PREFIX).map(str::to_string))
        .collect();
    domains.sort();
    Ok(Json(domains))
}

// ── Rate limiting observability (feature 28 §9.3) ─────────────────────────────

/// One per-minute rejection bucket for a category.
#[derive(serde::Serialize)]
pub struct RateLimitEventBucket {
    pub category: String,
    pub minute_epoch: i64,
    pub count: u64,
}

#[derive(serde::Serialize)]
pub struct RateLimitsResponse {
    /// Recent per-minute rejection counts across the retention window, newest first.
    pub buckets: Vec<RateLimitEventBucket>,
    /// `true` when a category exceeded [`ATTACK_THRESHOLD`] rejections in the last few minutes.
    pub attack_suspected: bool,
}

/// Rejections/minute above which a category's recent activity is flagged as a suspected attack.
const ATTACK_THRESHOLD: u64 = 100;
/// How many recent minutes the attack flag inspects.
const ATTACK_WINDOW_MINUTES: i64 = 5;

/// `GET /api/admin/rate-limits` — recent rate-limit-rejection buckets per category, plus an
/// `attack_suspected` flag. Backs the admin dashboard "Rate limiting" tab (§9.3).
#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn get_rate_limits(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<RateLimitsResponse>, AppError> {
    let now_minute = chrono::Utc::now().timestamp() / 60;
    let keys = state.cache.scan_keys("ratelimit:event:*").await?;
    const PREFIX: &str = "ratelimit:event:";

    let mut buckets: Vec<RateLimitEventBucket> = Vec::new();
    let mut attack_suspected = false;
    for key in keys {
        let Some(rest) = key.strip_prefix(PREFIX) else {
            continue;
        };
        // `{category}:{minute}` — split on the last ':' so a category can't contain a colon issue.
        let Some((category, minute)) = rest.rsplit_once(':') else {
            continue;
        };
        let (Ok(minute_epoch), Some(count)) = (
            minute.parse::<i64>(),
            state
                .cache
                .get_str(RedisKey::RateLimitEvent(category, minute.parse().unwrap_or(0)))
                .await?
                .and_then(|v| v.parse::<u64>().ok()),
        ) else {
            continue;
        };
        if now_minute - minute_epoch <= ATTACK_WINDOW_MINUTES && count >= ATTACK_THRESHOLD {
            attack_suspected = true;
        }
        buckets.push(RateLimitEventBucket {
            category: category.to_string(),
            minute_epoch,
            count,
        });
    }
    buckets.sort_by(|a, b| b.minute_epoch.cmp(&a.minute_epoch));

    Ok(Json(RateLimitsResponse {
        buckets,
        attack_suspected,
    }))
}

// ── Federation instances ──────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn list_federation_instances(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<Vec<FederationInstanceResponse>>, AppError> {
    let instances = AdminRepository::list_federation_instances(&state.db).await?;
    Ok(Json(instances))
}

// ── Consistency check ─────────────────────────────────────────────────────────

#[tracing::instrument(skip(_auth, state), fields(user = %_auth.claims.sub))]
pub async fn get_consistency(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<ConsistencyResponse>, AppError> {
    let stats = AdminRepository::consistency_stats(&state.db).await?;
    Ok(Json(stats))
}

/// `GET /api/admin/ml` — analysis backlog, counts and storage (feature 40 §15).
#[tracing::instrument(skip(_auth, state))]
pub async fn get_ml(
    _auth: AuthAdmin,
    State(state): State<AppState>,
) -> Result<Json<services::ml::MlAdminStatus>, AppError> {
    Ok(Json(
        services::ml::admin_status(&state.db, &state.settings).await?,
    ))
}
