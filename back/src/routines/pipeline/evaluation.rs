//! Per-user tag service evaluation + reconciliation, plus the announcement step.

use crate::domain::pipeline::PipelineInput;
use crate::domain::pipeline::prune::{GateHistory, Origin, PruneOptions, PrunePlan};
use crate::domain::tag::{TagPath, TagSource};
use crate::domain::tag_metadata::LevelName;
use crate::domain::tagging::{ServiceConfig, ServiceType};
use crate::services::grouping::{BatchModels, RunModels};
use crate::services::tag_metadata::name_levels;
use crate::routines::pipeline::{PipelineRun, announcement, dedup};
use crate::infra::settings::keys;
use crate::repository::pipeline::{PipelineRepository, PipelineTagAssignment};
use crate::repository::tag::TagRepository;
use crate::repository::tagging::TaggingServiceRepository;
use archypix_common::error::{AppError, map_sqlx_error};
use chrono::NaiveDateTime;
use sqlx::PgPool;
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;
use uuid::Uuid;

#[tracing::instrument(skip(run))]
pub async fn run_for_user(run: &PipelineRun<'_>, user_id: Uuid) -> Result<(), AppError> {
    let db = run.db;
    let run_at = PipelineRepository::now(db).await?;

    // ── Content dedup reconcile (feature 11 §5) ─────────────────────────────────
    // Serial-per-user (this loop guarantees it): keep one live survivor per content-hash group,
    // hiding the rest as `content_dedupe`, and rescue-promote when a survivor disappears. Runs first
    // so any visibility change re-dirties the affected rows (set `last_pipeline_run_at = NULL`) and
    // they flow through the tagging + announcement steps below in the same pass.
    dedup::reconcile_for_user(run, user_id).await?;

    // ── Initial / recovery announcements ────────────────────────────────────────
    // Reconcile any `pending_first_announcement` / `errored` share's full coverage (deliver inline,
    // flip to `active` on success). Runs regardless of tagging services / dirty pictures (the share
    // may be empty, or recovering from a failed delivery with no tagging changes).
    announcement::reconcile_pending_and_errored(run, user_id).await?;

    // ── Load services ─────────────────────────────────────────────────────────
    // May be empty: a user with no tagging services but an active future share still needs the
    // announcement diff for new/invalidated pictures, so we do not early-return here.
    let services = TaggingServiceRepository::list_enabled_by_owner(db, user_id).await?;

    // ── Parse each service's config once (§12.1) ──────────────────────────────
    // A service whose stored config fails to parse is skipped (logged) — it never matched anyway.
    let mut configs: HashMap<Uuid, ServiceConfig> = HashMap::new();
    for svc in &services {
        match ServiceConfig::parse(svc.service_type, &svc.config) {
            Ok(cfg) => {
                configs.insert(svc.id, cfg);
            }
            Err(e) => tracing::warn!(
                service_id = %svc.id,
                error = %e,
                "pipeline: service config failed to parse — skipping service"
            ),
        }
    }

    let prune_opts: Vec<PruneOptions> = services.iter().map(PruneOptions::from).collect();
    // Dirty pictures before the models: an invalidation after this load (a rename cascade) is caught
    // by `mark_run`'s `seen` check, one before it already sees the renamed groups.
    let dirty = PipelineRepository::find_dirty_for_user(db, user_id).await?;
    // Grouping models projected by an enabled tree (feature 40 §9).
    let models = RunModels::load(db, run.text, user_id, &services, &configs).await?;
    for svc in services
        .iter()
        .filter(|s| {
            configs
                .get(&s.id)
                .is_some_and(|c| c.reads_embeddings() || c.reads_places())
        })
    {
        let error = models.blocked(svc.id).then_some(
            "ML inputs unavailable (a concept_score prompt, a similar_to reference or the place \
             gazetteer): tags kept as they were",
        );
        if error.is_some() || svc.last_error_at.is_some() {
            TaggingServiceRepository::set_error(db, svc.id, error).await?;
        }
    }

    if dirty.is_empty() {
        return Ok(());
    }

    tracing::debug!(
        user_id = %user_id,
        picture_count = dirty.len(),
        "pipeline: evaluating dirty pictures"
    );

    // Owner identity for resolving owner-default creators on owned rows (feature 26 §5) — the
    // `creator` rule field reads the displayed value. Fetched once; every dirty row is this user's.
    let local_username = crate::repository::user::UserRepository::find_by_id(db, user_id)
        .await?
        .map(|u| u.username)
        .unwrap_or_default();
    let global_domain = run.settings.get(keys::GLOBAL_DOMAIN);

    // The calendars' generation, and the level names this run already settled (feature 34 §5.1).
    let calendars_at = services
        .iter()
        .filter(|s| s.service_type == ServiceType::Segmentation)
        .map(|s| s.last_invalidated_at)
        .max();
    let mut named: BTreeSet<LevelName> = BTreeSet::new();

    // ── Process in batches of 100 ─────────────────────────────────────────────
    for chunk in dirty.chunks(100) {
        let picture_ids: Vec<Uuid> = chunk.iter().map(|p| p.id).collect();

        // Load tags and incoming share IDs for the whole batch at once.
        let all_tags = TagRepository::list_for_pictures(db, &picture_ids).await?;
        let share_ids_by_pic =
            PipelineRepository::find_incoming_share_ids(db, &picture_ids).await?;
        let mut batch_models = BatchModels::load(db, &models, &picture_ids).await?;

        // Only manual and incoming_share tags form the gating base — pipeline tags are
        // re-derived from scratch each run, so prior-run pipeline tags must not influence
        // `requires`/`excludes` (a stale tag could otherwise keep a service firing).
        let mut base_by_pic: HashMap<Uuid, Vec<(TagPath, Origin)>> = HashMap::new();
        // A blocked rule service keeps its stored rows (feature 40 §11).
        let mut kept: HashMap<(Uuid, Uuid), Vec<TagPath>> = HashMap::new();
        for tag in all_tags {
            let origin = match tag.source {
                TagSource::Manual => Origin::Manual,
                TagSource::IncomingShare => Origin::IncomingShare,
                _ => {
                    if let Some(sid) = tag.source_id.filter(|s| models.blocked(*s)) {
                        kept.entry((tag.picture_id, sid))
                            .or_default()
                            .push(TagPath::from_ltree(tag.tag_path));
                    }
                    continue;
                }
            };
            base_by_pic
                .entry(tag.picture_id)
                .or_default()
                .push((TagPath::from_ltree(tag.tag_path), origin));
        }

        let mut success_ids: Vec<Uuid> = Vec::with_capacity(chunk.len());
        let mut seen = Vec::with_capacity(chunk.len());
        let mut level_names: BTreeSet<LevelName> = BTreeSet::new();

        for picture in chunk {
            // Gating tags accumulate this run's pipeline output (in service order) on top of
            // the base, so a downstream service can `require` an upstream service's tag. The
            // history also records each gate decision for the shadow prune (feature 39 §4.3).
            let base = base_by_pic.remove(&picture.id).unwrap_or_default();
            let manual: Vec<TagPath> = base
                .iter()
                .filter(|(_, o)| *o == Origin::Manual)
                .map(|(t, _)| t.clone())
                .collect();
            let mut history = GateHistory::new(base);
            let incoming_share_ids: &[Uuid] = share_ids_by_pic
                .get(&picture.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);

            // Complete desired pipeline output for this picture; the reconcile removes any
            // stored pipeline tag absent from it.
            let mut produced: Vec<PipelineTagAssignment> = Vec::new();

            // Camera/lens fields + the derived exposure time, shared across all services.
            let cam = &picture.exif_data.0;
            let exposure_time = match (cam.exposure_time_num, cam.exposure_time_den) {
                (Some(num), Some(den)) if den != 0 => Some(num as f64 / den as f64),
                _ => None,
            };
            // Resolved owner identity for the (non-nullable) `owner` rule field; unresolvable ⇒
            // "Unknown" so it's never empty.
            let owner = crate::domain::picture::owner_default_identity(
                picture.is_owned,
                picture.owner_username.as_deref(),
                picture.owner_instance_domain.as_deref(),
                &local_username,
                &global_domain,
            )
            .unwrap_or_else(|| "Unknown".to_string());
            // Displayed creator (feature 26) for the `creator` rule field; unresolvable ⇒ absent.
            let creator = crate::domain::picture::display_creator_opt(
                picture.creator.as_deref(),
                picture.creator_override.as_deref(),
                picture.is_owned,
                picture.owner_username.as_deref(),
                picture.owner_instance_domain.as_deref(),
                &local_username,
                &global_domain,
            );

            let input = PipelineInput {
                picture_id: picture.id,
                captured_at: picture.captured_at,
                ingested_at: Some(picture.ingested_at),
                updated_at: Some(picture.updated_at),
                gps_lat: picture.gps_lat,
                gps_lng: picture.gps_lng,
                gps_alt: picture.gps_alt,
                filename: picture.filename.clone(),
                camera_brand: cam.camera_brand.clone(),
                camera_model: cam.camera_model.clone(),
                focal_length_mm: cam.focal_length_mm,
                f_number: cam.f_number,
                iso_speed: cam.iso_speed,
                exposure_time,
                orientation: picture.orientation,
                mime_type: picture.mime_type.clone(),
                file_size: picture.file_size,
                width: picture.width,
                height: picture.height,
                is_owned: picture.is_owned,
                owner,
                creator,
                concept_scores: batch_models.concept_scores(picture.id),
                similarities: batch_models.similarities(picture.id),
                people: batch_models.people_facts(
                    picture.id,
                    picture.trashed,
                    &manual,
                    history.tags(),
                ),
                place: models.place(picture.gps_lat.zip(picture.gps_lng)),
            };

            for (idx, service) in services.iter().enumerate() {
                if !history.gate(idx, service) {
                    continue;
                }

                let Some(config) = configs.get(&service.id) else {
                    continue; // config failed to parse (already logged)
                };
                let emitted = match config {
                    ServiceConfig::Grouping(cfg) => batch_models.project(
                        cfg,
                        picture.id,
                        picture.trashed,
                        &manual,
                        history.tags(),
                    ),
                    _ if models.blocked(service.id) => {
                        kept.remove(&(picture.id, service.id)).unwrap_or_default()
                    }
                    _ => {
                        let result = config.evaluate(&input, incoming_share_ids);
                        level_names.extend(result.level_names);
                        result.tags_to_add
                    }
                };
                let source = config.source().as_str();

                // Keep only the deepest tags this service emits (its own minimal form); a
                // shallower tag from a *different* source is kept independently by the reconcile.
                let tags = TagPath::fold_deepest(emitted);
                produced.extend(tags.iter().map(|tag| PipelineTagAssignment {
                    tag_path: tag.as_ltree().to_string(),
                    source: source.to_string(),
                    source_id: service.id,
                }));
                history.produce(idx, tags);
            }
            batch_models.settle(picture.id, picture.trashed, &manual, history.tags());
            let prune = history.plan(&prune_opts);

            let marked = match apply_picture_tags(db, picture.id, &produced, &prune, picture.pipeline_dirty_at).await {
                Ok(marked) => marked,
                Err(e) => {
                    tracing::error!(
                        picture_id = %picture.id,
                        error = ?e,
                        "pipeline: failed to reconcile tags — picture will be retried"
                    );
                    continue; // do not mark this picture as run
                }
            };

            success_ids.push(picture.id);
            seen.push(marked);
        }

        // Handshake (feature 40 §3 inv. 8): models whose cache disagreed recompute it.
        for (model_id, pictures) in batch_models.into_wakes() {
            run.models.wake_pictures(model_id, &pictures);
        }

        // Decorative: a failure is logged, the next picture in the tag tries again.
        level_names.retain(|l| !named.contains(l));
        if let Some(at) = calendars_at.filter(|_| !level_names.is_empty()) {
            match name_levels(db, user_id, &level_names, at).await {
                Ok(()) => named.append(&mut level_names),
                Err(e) => tracing::error!(error = ?e, "pipeline: failed to name calendar tags"),
            }
        }

        // Mark successfully processed pictures so they aren't re-evaluated unnecessarily.
        if let Err(e) = PipelineRepository::mark_run(db, &success_ids, &seen, run_at).await {
            tracing::error!(error = ?e, "pipeline: failed to mark pictures as run");
        }

        // Diff share coverage against the tracking table and deliver (un)announce inline.
        if let Err(e) = announcement::reconcile_active_batch(run, user_id, &success_ids).await {
            tracing::error!(error = ?e, "pipeline: announcement step failed for batch");
        }

        // Optional backpressure between batches.
        if run.settings.get(keys::PIPELINE_BATCH_SLEEP_MS) > 0 {
            tokio::time::sleep(Duration::from_millis(
                run.settings.get(keys::PIPELINE_BATCH_SLEEP_MS),
            ))
            .await;
        }
    }

    // A trashed picture may have been the last one waiting for analysis (40 §7.1).
    if dirty.iter().any(|p| p.trashed) {
        crate::services::ml::wake_grow_if_drained(db, run.models, user_id).await;
    }

    tracing::debug!(user_id = %user_id, "pipeline: sweep complete for user");
    Ok(())
}

/// Reconcile one picture's pipeline tags and apply its prune plan in one transaction (39 §4.6).
async fn apply_picture_tags(
    db: &PgPool,
    picture_id: Uuid,
    produced: &[PipelineTagAssignment],
    prune: &PrunePlan,
    seen: Option<NaiveDateTime>,
) -> Result<Option<NaiveDateTime>, AppError> {
    if prune.is_empty() {
        PipelineRepository::reconcile_pipeline_tags(db, picture_id, produced).await?;
        return Ok(seen);
    }
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    PipelineRepository::reconcile_pipeline_tags(&mut *tx, picture_id, produced).await?;
    let (before, after) =
        TagRepository::replace_manual_tags(&mut *tx, picture_id, &prune.remove, &prune.assign).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    // The swap's own re-dirty needs no second run; an invalidation before it still does.
    Ok(if before == seen { after } else { seen })
}
