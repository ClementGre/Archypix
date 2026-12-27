mod handlers;
mod invites;
mod models;
mod settings;

use crate::state::AppState;
use axum::Router;
use axum::routing::{delete, get, patch, post};

pub fn routes() -> Router<AppState> {
    Router::new()
        // ── Instance ──────────────────────────────────────────────────────────
        .route("/instance", get(handlers::get_instance))
        // ── Instance-wide analytics (cached, 60 s TTL) ────────────────────────
        .route("/stats", get(handlers::get_instance_stats))
        // ── Consistency check ─────────────────────────────────────────────────
        .route("/consistency", get(handlers::get_consistency))
        // ── ML analyses (feature 40) ──────────────────────────────────────────
        .route("/ml", get(handlers::get_ml))
        // ── User management ───────────────────────────────────────────────────
        .route(
            "/users",
            get(handlers::list_users).post(handlers::create_user),
        )
        .route(
            "/users/{id}",
            patch(handlers::update_user).delete(handlers::delete_user),
        )
        // ── Per-user analytics (cached, 120 s TTL) ────────────────────────────
        .route("/users/{id}/stats", get(handlers::get_user_stats))
        // ── Per-user S3 storage audit (cached) ────────────────────────────────
        .route("/users/{id}/storage-audit", get(handlers::storage_audit))
        // ── Per-user shares ───────────────────────────────────────────────────
        .route("/users/{id}/shares", get(handlers::get_user_shares))
        // ── Per-user pipeline wake ────────────────────────────────────────────
        .route(
            "/users/{id}/pipeline/wake",
            post(handlers::wake_user_pipeline),
        )
        // ── Job management ────────────────────────────────────────────────────
        .route("/jobs", get(handlers::list_jobs))
        .route("/jobs/stale", get(handlers::list_stale_jobs))
        .route("/jobs/{id}/reset", post(handlers::reset_job))
        .route("/jobs/{id}/cancel", post(handlers::cancel_job))
        // ── Bulk thumbnail / content-hash regeneration ────────────────────────
        .route(
            "/pictures/regenerate-thumbnails",
            post(handlers::regenerate_thumbnails),
        )
        .route("/pictures/recheck-exif", post(handlers::recheck_exif))
        .route("/pictures/unwritten-edits", get(handlers::list_unwritten_edits))
        .route(
            "/pictures/unwritten-edits/write",
            post(handlers::write_unwritten_edits),
        )
        .route("/pictures/incomplete-scan", get(handlers::get_incomplete_scan))
        .route("/pictures/incomplete-scan/start", post(handlers::start_incomplete_scan))
        .route("/pictures/incomplete-scan/stop", post(handlers::stop_incomplete_scan))
        .route("/pictures/retry-ml", post(handlers::retry_ml))
        .route("/pictures/reanalyze-ml", post(handlers::reanalyze_ml))
        // ── Share management ──────────────────────────────────────────────────
        .route("/shares/errored", get(handlers::list_errored_shares))
        .route(
            "/shares/outgoing/{id}/force-reconcile",
            post(handlers::force_reconcile_share),
        )
        // ── Federation ────────────────────────────────────────────────────────
        .route(
            "/federation/instances",
            get(handlers::list_federation_instances),
        )
        .route(
            "/federation/connections",
            get(handlers::list_active_federation_connections),
        )
        // ── Rate limiting observability (feature 28 §9.3) ─────────────────────
        .route("/rate-limits", get(handlers::get_rate_limits))
        // ── Runtime settings (feature 23 §4.5) ──────────────────────────────────
        .route(
            "/settings",
            get(settings::get_settings).patch(settings::patch_setting),
        )
        .route("/settings/{key}", delete(settings::reset_setting))
        // ── Routines (feature 23 §5.2) ────────────────────────────────────────
        .route("/routines", get(settings::get_routines))
        .route("/routines/{name}/trigger", post(settings::trigger_routine))
        // ── Invites (feature 24) — all local invites, grouped by creator in the UI ────────────
        .route("/invites", get(invites::list_invites))
        .route("/invites/{code}", delete(invites::revoke_invite))
}
