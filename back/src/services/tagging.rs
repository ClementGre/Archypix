use crate::domain::grouping::GroupingConfig;
use crate::domain::segmentation::SegmentationConfig;
use crate::domain::tagging::{NewService, ServiceConfig, ServicePatch, ServiceType, TaggingService};
use crate::infra::redis::Cache;
use crate::repository::share::IncomingShareRepository;
use crate::repository::tag::TagRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::services;
use crate::state::AppState;
use archypix_common::error::{AppError, map_sqlx_error};
use sqlx::{Executor, PgPool, Postgres};
use uuid::Uuid;

/// Create a service of any type from validated fields and a raw config (the type's empty config when
/// `None`), then wake the pipeline and its model. Used by the API and the starter pack.
#[tracing::instrument(skip(state, fields, raw), fields(user_id = %user_id))]
pub async fn create_service(
    state: &AppState,
    user_id: Uuid,
    service_type: ServiceType,
    fields: &NewService,
    raw: Option<serde_json::Value>,
) -> Result<TaggingService, AppError> {
    check_prune(service_type, Some(fields.prune_shadowed_manual_tags))?;
    let raw = raw.unwrap_or_else(|| default_config(service_type));
    let config = validate_config(state, user_id, None, service_type, &raw).await?;
    check_primary_gates(service_type, &config, &fields.requires, &fields.excludes)?;

    let mut tx = state.db.begin().await.map_err(map_sqlx_error)?;
    let service =
        TaggingServiceRepository::create(&mut *tx, user_id, service_type, fields, &config).await?;
    let seeded = seed_tree_view(&mut tx, user_id, service.service_type, None, &service.config).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    if seeded {
        services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    }
    // New service: last_invalidated_at = NOW() by default, so all existing pictures are dirty.
    state.routines.pipeline.trigger(user_id);
    wake_model(state, service.service_type, &service.config);
    Ok(service)
}

/// The empty starting config for a type, used when `config` is omitted on create.
fn default_config(service_type: ServiceType) -> serde_json::Value {
    match service_type {
        ServiceType::Rule => serde_json::json!({ "rules": [] }),
        ServiceType::Segmentation => serde_json::to_value(empty_segmentation()).unwrap(),
        // No sensible default — a mapping needs an incoming share, a tree its model and root.
        ServiceType::SharedTagMapping | ServiceType::Grouping => serde_json::json!({}),
    }
}

pub fn empty_segmentation() -> SegmentationConfig {
    SegmentationConfig {
        version: 1,
        root_tag: "Photos".to_string(),
        hemisphere: Default::default(),
        catch_all: None,
        bind_dir_name: false,
        bands: vec![],
    }
}

/// Parse + validate a config for `service_type`: a mapping's incoming share belongs to the caller,
/// a grouping tree passes `services::grouping::validate_tree` (`service_id` is the tree itself).
/// Returns the normalized, storage-ready JSON.
pub async fn validate_config(
    state: &AppState,
    user_id: Uuid,
    service_id: Option<Uuid>,
    service_type: ServiceType,
    raw: &serde_json::Value,
) -> Result<serde_json::Value, AppError> {
    let config = ServiceConfig::parse(service_type, raw).map_err(AppError::BadRequest)?;
    let config = match config {
        ServiceConfig::SharedTagMapping(c) => {
            IncomingShareRepository::get_by_id(&state.db, c.incoming_share_id)
                .await?
                .filter(|s| s.recipient_id == user_id)
                .ok_or(AppError::NotFound)?;
            ServiceConfig::SharedTagMapping(c)
        }
        ServiceConfig::Grouping(c) => ServiceConfig::Grouping(
            services::grouping::validate_tree(&state.db, user_id, service_id, c).await?,
        ),
        ServiceConfig::Rule(c) => {
            services::grouping::validate_person_ids(&state.db, user_id, &c.persons).await?;
            for &id in &c.references {
                services::ml::picture_embedding(&state.db, user_id, id)
                    .await
                    .map_err(|e| match e {
                        AppError::NotFound => {
                            AppError::BadRequest(format!("{id} is not a picture"))
                        }
                        e => e,
                    })?;
            }
            ServiceConfig::Rule(c)
        }
        other => other,
    };
    // Embedded (and cached) now, so the pipeline rarely meets a missing prompt (feature 40 §11).
    state.text.embed_all(&state.db, config.prompts()).await?;
    Ok(config.to_value())
}

/// A grouping tree never prunes manual tags (feature 40 §3 inv. 3).
pub fn check_prune(service_type: ServiceType, prune: Option<bool>) -> Result<(), AppError> {
    if service_type == ServiceType::Grouping && prune == Some(true) {
        return Err(AppError::BadRequest(
            "prune_shadowed_manual_tags is not offered for grouping services".into(),
        ));
    }
    Ok(())
}

/// A primary grouping tree takes no tree gates (feature 40 §8): dropping them would tag pictures
/// they kept out, so they are refused and belong in the model's scope gates.
pub fn check_primary_gates(
    service_type: ServiceType,
    config: &serde_json::Value,
    requires: &[String],
    excludes: &[String],
) -> Result<(), AppError> {
    let primary = service_type == ServiceType::Grouping
        && serde_json::from_value::<GroupingConfig>(config.clone()).is_ok_and(|c| c.is_primary());
    if primary && !(requires.is_empty() && excludes.is_empty()) {
        return Err(AppError::BadRequest(
            "a primary grouping tree takes no gates (every group must be represented): \
             move them to the model's scope gates"
                .into(),
        ));
    }
    Ok(())
}

/// A people tree's new levels take the view defaults (feature 40 §19), in the save's transaction.
pub async fn seed_tree_view(
    conn: &mut sqlx::PgConnection,
    user_id: Uuid,
    svc_type: ServiceType,
    old: Option<&serde_json::Value>,
    new: &serde_json::Value,
) -> Result<bool, AppError> {
    let parse = |v: &serde_json::Value| serde_json::from_value::<GroupingConfig>(v.clone()).ok();
    match (svc_type, parse(new)) {
        (ServiceType::Grouping, Some(cfg)) => {
            let old = old.and_then(parse);
            services::grouping::seed_tree_view(conn, user_id, old.as_ref(), &cfg).await
        }
        _ => Ok(false),
    }
}

/// A grouping tree's changes reach its model's decisions: wake the model routine.
pub fn wake_model(state: &AppState, svc_type: ServiceType, config: &serde_json::Value) {
    if svc_type == ServiceType::Grouping {
        if let Ok(cfg) = serde_json::from_value::<GroupingConfig>(config.clone()) {
            state.routines.models.wake_model(cfg.model_id);
        }
    }
}

/// Take a service's tags off its pictures, or keep them as `manual` ones (disable / delete).
pub async fn retire_tags<'e, E>(ex: E, service_id: Uuid, promote: bool) -> Result<(), AppError>
where
    E: Executor<'e, Database = Postgres>,
{
    if promote {
        TagRepository::promote_service_tags_to_manual(ex, service_id).await
    } else {
        TagRepository::remove_service_tags(ex, service_id).await
    }
}

/// Update a service's service-level fields; disabling retires its tags (feature 39 §4.7). Every
/// change re-derives on the next run via `touch_invalidated`. `None` if not the caller's.
#[tracing::instrument(skip(db, cache, patch), fields(user_id = %owner_id, service_id = %service_id))]
pub async fn update_service(
    db: &PgPool,
    cache: &dyn Cache,
    owner_id: Uuid,
    service_id: Uuid,
    patch: &ServicePatch,
    promote_tags: bool,
) -> Result<Option<TaggingService>, AppError> {
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let updated = TaggingServiceRepository::update(&mut *tx, owner_id, service_id, patch).await?;
    let Some(service) = updated else {
        return Ok(None);
    };
    let disabled = patch.enabled == Some(false);
    if disabled {
        retire_tags(&mut *tx, service_id, promote_tags).await?;
    }
    TaggingServiceRepository::touch_invalidated(&mut *tx, service_id).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    if disabled {
        crate::services::tag_metadata::bust_cache(cache, owner_id).await;
    }
    Ok(Some(service))
}

/// Delete a tagging service, promoting every tag it assigned to `manual` so the user's
/// curation survives the deletion. Promotion and deletion share one transaction.
///
/// Returns `false` if the service does not exist or is not owned by `owner_id` (in which
/// case the transaction is rolled back and no tags are promoted).
#[tracing::instrument(skip(db, cache), fields(user_id = %owner_id, service_id = %service_id))]
pub async fn delete_service(
    db: &PgPool,
    cache: &dyn Cache,
    owner_id: Uuid,
    service_id: Uuid,
    promote_tags: bool,
) -> Result<bool, AppError> {
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    retire_tags(&mut *tx, service_id, promote_tags).await?;
    let deleted = TaggingServiceRepository::delete(&mut *tx, owner_id, service_id).await?;
    if !deleted {
        // Not owned / not found — undo the promotion.
        tx.rollback().await.map_err(map_sqlx_error)?;
        return Ok(false);
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    // The service's tags were promoted or removed synchronously (feature 34 §4).
    crate::services::tag_metadata::bust_cache(cache, owner_id).await;
    Ok(true)
}
