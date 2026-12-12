use crate::api::middleware::auth_user::AuthUser;
use crate::domain::segmentation::SegmentationConfig;
use crate::domain::tagging::{
    NewService, RuleItem, ServicePatch, ServiceType, SharedMappingConfig,
    TaggingService,
};
use crate::repository::share::IncomingShareRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::services;
use crate::state::AppState;
use archypix_common::error::{AppError, map_sqlx_error};
use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

// ─── Response types ────────────────────────────────────────────────────────────

/// Flat service response (no config payload) — used by create and update.
#[derive(Debug, Serialize)]
pub struct ServiceResponse {
    pub id: Uuid,
    pub name: String,
    pub service_type: ServiceType,
    pub requires: Vec<String>,
    pub excludes: Vec<String>,
    pub enabled: bool,
    pub position: i32,
    pub prune_shadowed_manual_tags: bool,
    pub keep_manual_tags: Vec<String>,
    /// The last pipeline failure on this service, cleared once it runs again.
    pub last_error_at: Option<NaiveDateTime>,
    pub last_error_msg: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Debug, Serialize, Clone)]
pub struct RuleResponse {
    pub id: Uuid,
    /// Structured JSONB predicate tree (feature 13).
    pub predicate: serde_json::Value,
    pub assign_tag: String,
}

/// Tagged-enum response for a service with its type-specific config.
#[derive(Debug, Serialize)]
#[serde(tag = "service_type", rename_all = "snake_case")]
pub enum ServiceDetailResponse {
    SharedTagMapping {
        #[serde(flatten)]
        base: ServiceResponse,
        incoming_share_id: Uuid,
        assign_tags: Vec<String>,
        /// Derived (not stored): the referenced incoming share is absent or not active (§10.1).
        is_broken: bool,
    },
    Rule {
        #[serde(flatten)]
        base: ServiceResponse,
        rules: Vec<RuleResponse>,
    },
    Segmentation {
        #[serde(flatten)]
        base: ServiceResponse,
        config: SegmentationConfig,
    },
    Grouping {
        #[serde(flatten)]
        base: ServiceResponse,
        config: serde_json::Value,
    },
}

fn service_to_response(s: &TaggingService) -> ServiceResponse {
    ServiceResponse {
        id: s.id,
        name: s.name.clone(),
        service_type: s.service_type,
        requires: s.requires.clone(),
        excludes: s.excludes.clone(),
        enabled: s.enabled,
        position: s.position,
        prune_shadowed_manual_tags: s.prune_shadowed_manual_tags,
        keep_manual_tags: s.keep_manual_tags.clone(),
        last_error_at: s.last_error_at,
        last_error_msg: s.last_error_msg.clone(),
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

/// Build the type-specific detail response. `active_shares` is the set of the user's active
/// incoming-share ids, used to derive `is_broken` for mapping services.
fn service_to_detail(svc: TaggingService, active_shares: &HashSet<Uuid>) -> ServiceDetailResponse {
    let base = service_to_response(&svc);
    match svc.service_type {
        ServiceType::SharedTagMapping => {
            let cfg = svc.mapping_config().unwrap_or(SharedMappingConfig {
                incoming_share_id: Uuid::nil(),
                assign_tags: vec![],
            });
            ServiceDetailResponse::SharedTagMapping {
                base,
                is_broken: !active_shares.contains(&cfg.incoming_share_id),
                incoming_share_id: cfg.incoming_share_id,
                assign_tags: cfg.assign_tags,
            }
        }
        ServiceType::Rule => ServiceDetailResponse::Rule {
            base,
            rules: svc
                .rule_config()
                .unwrap_or_default()
                .rules
                .into_iter()
                .map(|r: RuleItem| RuleResponse {
                    id: r.id,
                    predicate: r.predicate,
                    assign_tag: r.assign_tag,
                })
                .collect(),
        },
        ServiceType::Segmentation => ServiceDetailResponse::Segmentation {
            base,
            config: svc
                .segmentation_config()
                .unwrap_or_else(|_| services::tagging::empty_segmentation()),
        },
        ServiceType::Grouping => ServiceDetailResponse::Grouping {
            base,
            config: svc.config,
        },
    }
}

async fn active_share_set(state: &AppState, user_id: Uuid) -> Result<HashSet<Uuid>, AppError> {
    Ok(
        IncomingShareRepository::active_ids_for_recipient(&state.db, user_id)
            .await?
            .into_iter()
            .collect(),
    )
}

// ─── Service CRUD ──────────────────────────────────────────────────────────────

/// GET /tagging-services — list all services with their config, in pipeline execution order.
#[tracing::instrument(skip(auth, state), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn list_services(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Vec<ServiceDetailResponse>>, AppError> {
    let user_id = auth.user_id()?;
    let services = TaggingServiceRepository::list_by_owner(&state.db, user_id).await?;
    let active_shares = active_share_set(&state, user_id).await?;
    Ok(Json(
        services
            .into_iter()
            .map(|svc| service_to_detail(svc, &active_shares))
            .collect(),
    ))
}

#[derive(Debug, Deserialize)]
pub struct CreateServiceRequest {
    pub service_type: ServiceType,
    #[serde(flatten)]
    pub fields: NewService,
    /// Type-specific config (validated per `service_type`). Defaults to that type's empty config.
    #[serde(default)]
    pub config: Option<serde_json::Value>,
}

/// POST /tagging-services — create a service of any type with its initial config.
#[tracing::instrument(skip(auth, state, payload), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn create_service(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(payload): Json<CreateServiceRequest>,
) -> Result<Json<ServiceDetailResponse>, AppError> {
    let user_id = auth.user_id()?;
    let fields = payload.fields.validated().map_err(AppError::BadRequest)?;
    let service = services::tagging::create_service(
        &state,
        user_id,
        payload.service_type,
        &fields,
        payload.config,
    )
    .await?;
    let active_shares = active_share_set(&state, user_id).await?;
    Ok(Json(service_to_detail(service, &active_shares)))
}

/// GET /tagging-services/{id} — get a service with its config.
#[tracing::instrument(skip(auth, state), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default(), service_id = %service_id))]
pub async fn get_service(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(service_id): Path<Uuid>,
) -> Result<Json<ServiceDetailResponse>, AppError> {
    let user_id = auth.user_id()?;
    let svc = TaggingServiceRepository::get_by_owner_and_id(&state.db, user_id, service_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let active_shares = active_share_set(&state, user_id).await?;
    Ok(Json(service_to_detail(svc, &active_shares)))
}

#[derive(Debug, Deserialize)]
pub struct UpdateServiceRequest {
    #[serde(flatten)]
    pub patch: ServicePatch,
    /// With `enabled: false`: promote the service's tags to `manual` instead of dropping them.
    #[serde(default)]
    pub promote_tags: bool,
}

/// PATCH /tagging-services/{id} — update a service's name / enabled / gates / prune options.
#[tracing::instrument(skip(auth, state, payload), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default(), service_id = %service_id
))]
pub async fn update_service(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(service_id): Path<Uuid>,
    Json(payload): Json<UpdateServiceRequest>,
) -> Result<Json<ServiceResponse>, AppError> {
    let user_id = auth.user_id()?;
    let patch = payload.patch.validated().map_err(AppError::BadRequest)?;
    let current = TaggingServiceRepository::get_by_owner_and_id(&state.db, user_id, service_id)
        .await?
        .ok_or(AppError::NotFound)?;
    services::tagging::check_prune(current.service_type, patch.prune_shadowed_manual_tags)?;
    services::tagging::check_primary_gates(
        current.service_type,
        &current.config,
        patch.requires.as_deref().unwrap_or_default(),
        patch.excludes.as_deref().unwrap_or_default(),
    )?;
    let service = services::tagging::update_service(
        &state.db,
        state.cache.as_ref(),
        user_id,
        service_id,
        &patch,
        payload.promote_tags,
    )
    .await?
    .ok_or(AppError::NotFound)?;
    state.routines.pipeline.trigger(user_id);
    services::tagging::wake_model(&state, service.service_type, &service.config);
    Ok(Json(service_to_response(&service)))
}

#[derive(Debug, Deserialize)]
pub struct ReplaceConfigRequest {
    /// The full type-specific config, validated against the service's stored type.
    pub config: serde_json::Value,
}

/// PUT /tagging-services/{id}/config — replace a service's whole type-specific config.
///
/// One uniform editing path for all three service types (rules / segmentation bands / mapping tags):
/// the array/band order in the submitted config *is* the stored order — there is no separate
/// reorder/add/remove sub-resource.
#[tracing::instrument(skip(auth, state, payload), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default(), service_id = %service_id
))]
pub async fn replace_config(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(service_id): Path<Uuid>,
    Json(payload): Json<ReplaceConfigRequest>,
) -> Result<Json<ServiceDetailResponse>, AppError> {
    let user_id = auth.user_id()?;
    let svc = TaggingServiceRepository::get_by_owner_and_id(&state.db, user_id, service_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let config = services::tagging::validate_config(
        &state,
        user_id,
        Some(service_id),
        svc.service_type,
        &payload.config,
    )
    .await?;
    services::tagging::check_primary_gates(svc.service_type, &config, &svc.requires, &svc.excludes)?;
    let mut tx = state.db.begin().await.map_err(map_sqlx_error)?;
    TaggingServiceRepository::set_config(&mut *tx, user_id, service_id, svc.service_type, &config)
        .await?;
    TaggingServiceRepository::touch_invalidated(&mut *tx, service_id).await?;
    let seeded = services::tagging::seed_tree_view(
        &mut tx,
        user_id,
        svc.service_type,
        Some(&svc.config),
        &config,
    )
    .await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    if seeded {
        services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    }
    state.routines.pipeline.trigger(user_id);
    services::tagging::wake_model(&state, svc.service_type, &svc.config);
    services::tagging::wake_model(&state, svc.service_type, &config);

    let svc = TaggingServiceRepository::get_by_owner_and_id(&state.db, user_id, service_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let active_shares = active_share_set(&state, user_id).await?;
    Ok(Json(service_to_detail(svc, &active_shares)))
}

#[derive(Debug, Deserialize)]
pub struct DeleteServiceQuery {
    pub promote_tags: bool,
}

/// DELETE /tagging-services/{id} — delete a service. Its assigned tags are promoted to `manual`
/// (or removed) per `promote_tags`.
#[tracing::instrument(skip(auth, state, query), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default(), service_id = %service_id
))]
pub async fn delete_service(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(service_id): Path<Uuid>,
    Query(query): Query<DeleteServiceQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let user_id = auth.user_id()?;
    let current = TaggingServiceRepository::get_by_owner_and_id(&state.db, user_id, service_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let deleted = services::tagging::delete_service(
        &state.db,
        state.cache.as_ref(),
        user_id,
        service_id,
        query.promote_tags,
    )
    .await?;
    if !deleted {
        return Err(AppError::NotFound);
    }
    state.routines.pipeline.trigger(user_id);
    services::tagging::wake_model(&state, current.service_type, &current.config);
    Ok(Json(serde_json::json!({ "deleted": true })))
}

#[derive(Debug, Deserialize)]
pub struct ReorderServicesRequest {
    /// Ordered list of Rule and Segmentation service IDs. SharedTagMapping services are
    /// excluded — they always run first and cannot be reordered.
    pub ordered_ids: Vec<Uuid>,
}

/// POST /tagging-services/reorder — set the execution order of Rule and Segmentation services.
#[tracing::instrument(skip(auth, state, payload), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn reorder_services(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(payload): Json<ReorderServicesRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let user_id = auth.user_id()?;
    TaggingServiceRepository::reorder_services(&state.db, user_id, &payload.ordered_ids).await?;
    Ok(Json(serde_json::json!({ "reordered": true })))
}
