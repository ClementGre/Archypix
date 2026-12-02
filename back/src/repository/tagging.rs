use crate::domain::tagging::{NewService, ServicePatch, ServiceType, TaggingService};
use archypix_common::error::{AppError, map_sqlx_error};
use sqlx::{Executor, Postgres};
use uuid::Uuid;

pub struct TaggingServiceRepository;

impl TaggingServiceRepository {
    #[tracing::instrument(skip(ex), fields(owner_id = %owner_id))]
    pub async fn list_by_owner<'e, E>(
        ex: E,
        owner_id: Uuid,
    ) -> Result<Vec<TaggingService>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            TaggingService,
            r#"SELECT id, owner_id, name,
                      service_type as "service_type: ServiceType",
                      requires::text[] as "requires!", excludes::text[] as "excludes!",
                      enabled, position, config as "config!: serde_json::Value",
                      prune_shadowed_manual_tags, keep_manual_tags::text[] as "keep_manual_tags!",
                      last_invalidated_at, last_error_at, last_error_msg, created_at, updated_at
               FROM tagging_services
               WHERE owner_id = $1
               ORDER BY CASE WHEN service_type = 'shared_tag_mapping' THEN 0 ELSE 1 END,
                        position, created_at"#,
            owner_id,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Like `list_by_owner` but returns only enabled services (used by the pipeline loop).
    ///
    /// Order: SharedTagMapping always first, then Rule and Segmentation interleaved by `position`.
    #[tracing::instrument(skip(ex), fields(owner_id = %owner_id))]
    pub async fn list_enabled_by_owner<'e, E>(
        ex: E,
        owner_id: Uuid,
    ) -> Result<Vec<TaggingService>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            TaggingService,
            r#"SELECT id, owner_id, name,
                      service_type as "service_type: ServiceType",
                      requires::text[] as "requires!", excludes::text[] as "excludes!",
                      enabled, position, config as "config!: serde_json::Value",
                      prune_shadowed_manual_tags, keep_manual_tags::text[] as "keep_manual_tags!",
                      last_invalidated_at, last_error_at, last_error_msg, created_at, updated_at
               FROM tagging_services
               WHERE owner_id = $1 AND enabled = true
               ORDER BY CASE WHEN service_type = 'shared_tag_mapping' THEN 0 ELSE 1 END,
                        position, created_at"#,
            owner_id,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    #[tracing::instrument(skip(ex), fields(owner_id = %owner_id))]
    pub async fn get_by_owner_and_id<'e, E>(
        ex: E,
        owner_id: Uuid,
        service_id: Uuid,
    ) -> Result<Option<TaggingService>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            TaggingService,
            r#"SELECT id, owner_id, name,
                      service_type as "service_type: ServiceType",
                      requires::text[] as "requires!", excludes::text[] as "excludes!",
                      enabled, position, config as "config!: serde_json::Value",
                      prune_shadowed_manual_tags, keep_manual_tags::text[] as "keep_manual_tags!",
                      last_invalidated_at, last_error_at, last_error_msg, created_at, updated_at
               FROM tagging_services
               WHERE id = $1 AND owner_id = $2"#,
            service_id,
            owner_id,
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Create a service with an explicit `config` payload (type-specific, validated by the caller).
    #[tracing::instrument(skip(ex, fields, config), fields(owner_id = %owner_id))]
    pub async fn create<'e, E>(
        ex: E,
        owner_id: Uuid,
        service_type: ServiceType,
        fields: &NewService,
        config: &serde_json::Value,
    ) -> Result<TaggingService, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            TaggingService,
            r#"INSERT INTO tagging_services (owner_id, service_type, name, requires, excludes, config,
                                             prune_shadowed_manual_tags, keep_manual_tags, position)
               VALUES ($1, $2, $5, $3::ltree[], $4::ltree[], $6, $7, $8::ltree[],
                       COALESCE((SELECT MAX(position) FROM tagging_services WHERE owner_id = $1), -1) + 1)
               RETURNING id, owner_id, name,
                         service_type as "service_type: ServiceType",
                         requires::text[] as "requires!", excludes::text[] as "excludes!",
                         enabled, position, config as "config!: serde_json::Value",
                         prune_shadowed_manual_tags, keep_manual_tags::text[] as "keep_manual_tags!",
                         last_invalidated_at, last_error_at, last_error_msg, created_at, updated_at"#,
            owner_id,
            service_type as ServiceType,
            &fields.requires as &[String],
            &fields.excludes as &[String],
            fields.name,
            config,
            fields.prune_shadowed_manual_tags,
            &fields.keep_manual_tags as &[String],
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Update service-level fields (`None` leaves one unchanged). `config` is managed by
    /// [`Self::set_config`], not here.
    #[tracing::instrument(skip(ex, patch), fields(owner_id = %owner_id))]
    pub async fn update<'e, E>(
        ex: E,
        owner_id: Uuid,
        service_id: Uuid,
        patch: &ServicePatch,
    ) -> Result<Option<TaggingService>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            TaggingService,
            r#"UPDATE tagging_services
               SET enabled    = COALESCE($3, enabled),
                   requires   = COALESCE($4::ltree[], requires),
                   excludes   = COALESCE($5::ltree[], excludes),
                   name       = COALESCE($6, name),
                   prune_shadowed_manual_tags = COALESCE($7, prune_shadowed_manual_tags),
                   keep_manual_tags = COALESCE($8::ltree[], keep_manual_tags),
                   updated_at = now() AT TIME ZONE 'utc'
               WHERE id = $1 AND owner_id = $2
               RETURNING id, owner_id, name,
                         service_type as "service_type: ServiceType",
                         requires::text[] as "requires!", excludes::text[] as "excludes!",
                         enabled, position, config as "config!: serde_json::Value",
                         prune_shadowed_manual_tags, keep_manual_tags::text[] as "keep_manual_tags!",
                         last_invalidated_at, last_error_at, last_error_msg, created_at, updated_at"#,
            service_id,
            owner_id,
            patch.enabled as Option<bool>,
            patch.requires.as_deref() as Option<&[String]>,
            patch.excludes.as_deref() as Option<&[String]>,
            patch.name.as_deref() as Option<&str>,
            patch.prune_shadowed_manual_tags as Option<bool>,
            patch.keep_manual_tags.as_deref() as Option<&[String]>,
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Replace the whole `config` of a service of the given type (validated by the caller). Returns
    /// `false` if the service does not exist, is not owned, or is of a different type.
    #[tracing::instrument(skip(ex, config), fields(owner_id = %owner_id))]
    pub async fn set_config<'e, E>(
        ex: E,
        owner_id: Uuid,
        service_id: Uuid,
        service_type: ServiceType,
        config: &serde_json::Value,
    ) -> Result<bool, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let result = sqlx::query!(
            r#"UPDATE tagging_services
               SET config = $4, updated_at = now() AT TIME ZONE 'utc'
               WHERE id = $1 AND owner_id = $2 AND service_type = $3"#,
            service_id,
            owner_id,
            service_type as ServiceType,
            config,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(result.rows_affected() > 0)
    }

    /// Overwrite `requires`, `excludes`, and `config` and bump `last_invalidated_at` in one step —
    /// used by the tag-rename cascade (edge case §7) after rewriting a service's tag references. Any
    /// gating/config change invalidates the service, so the pipeline re-derives its tags.
    #[tracing::instrument(skip(ex, requires, excludes, config))]
    pub async fn replace_gating_and_config<'e, E>(
        ex: E,
        service_id: Uuid,
        requires: &[String],
        excludes: &[String],
        config: &serde_json::Value,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            r#"UPDATE tagging_services
               SET requires = $2::ltree[], excludes = $3::ltree[], config = $4,
                   last_invalidated_at = now() AT TIME ZONE 'utc',
                   updated_at = now() AT TIME ZONE 'utc'
               WHERE id = $1"#,
            service_id,
            requires as &[String],
            excludes as &[String],
            config,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Bump `last_invalidated_at` on the enabled rules whose `similar_to` leaves reference a picture
    /// of their owner carrying `ml_key` (feature 40 §11). Returns those owners.
    #[tracing::instrument(skip(ex))]
    pub async fn invalidate_referencing<'e, E>(ex: E, ml_key: &str) -> Result<Vec<Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar(
            r#"UPDATE tagging_services s SET last_invalidated_at = now() AT TIME ZONE 'utc'
                WHERE s.enabled AND s.service_type = 'rule'
                  AND EXISTS (SELECT 1 FROM pictures p
                               WHERE p.ml_key = $1 AND p.local_user_id = s.owner_id
                                 AND jsonb_path_exists(s.config,
                                     'lax $.**.similar_to.picture_id ? (@ == $id)',
                                     jsonb_build_object('id', p.id::text)))
            RETURNING s.owner_id"#,
        )
        .bind(ml_key)
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Bump `last_invalidated_at` on a specific service to NOW(), marking all pictures dirty.
    /// Called after any configuration change (config replace, enable/disable).
    #[tracing::instrument(skip(ex))]
    pub async fn touch_invalidated<'e, E>(ex: E, service_id: Uuid) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            r#"UPDATE tagging_services
               SET last_invalidated_at = now() AT TIME ZONE 'utc'
               WHERE id = $1"#,
            service_id,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Record a pipeline evaluation error on a service, or clear it (pass `None`).
    #[tracing::instrument(skip(ex))]
    pub async fn set_error<'e, E>(
        ex: E,
        service_id: Uuid,
        error_msg: Option<&str>,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        if let Some(msg) = error_msg {
            sqlx::query!(
                r#"UPDATE tagging_services
                   SET last_error_at  = now() AT TIME ZONE 'utc',
                       last_error_msg = $2
                   WHERE id = $1"#,
                service_id,
                msg,
            )
            .execute(ex)
            .await
            .map_err(map_sqlx_error)?;
        } else {
            sqlx::query!(
                r#"UPDATE tagging_services
                   SET last_error_at  = NULL,
                       last_error_msg = NULL
                   WHERE id = $1"#,
                service_id,
            )
            .execute(ex)
            .await
            .map_err(map_sqlx_error)?;
        }
        Ok(())
    }

    #[tracing::instrument(skip(ex), fields(owner_id = %owner_id))]
    pub async fn delete<'e, E>(ex: E, owner_id: Uuid, service_id: Uuid) -> Result<bool, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let result = sqlx::query!(
            "DELETE FROM tagging_services WHERE id = $1 AND owner_id = $2",
            service_id,
            owner_id,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(result.rows_affected() > 0)
    }

    /// Atomically reassign positions for Rule and Segmentation services.
    ///
    /// `ordered_ids` is the complete desired order — each ID gets `position = its index`.
    /// Returns an error if any ID does not belong to `owner_id` or is a `SharedTagMapping`.
    #[tracing::instrument(skip(ex, ordered_ids), fields(owner_id = %owner_id))]
    pub async fn reorder_services<'e, E>(
        ex: E,
        owner_id: Uuid,
        ordered_ids: &[Uuid],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        if ordered_ids.is_empty() {
            return Ok(());
        }
        let positions: Vec<i32> = (0..ordered_ids.len() as i32).collect();
        let updated = sqlx::query_scalar!(
            r#"UPDATE tagging_services ts
               SET position = ord.pos
               FROM (
                   SELECT unnest($1::uuid[]) AS id,
                          unnest($3::int[])  AS pos
               ) AS ord
               WHERE ts.id = ord.id
                 AND ts.owner_id = $2
                 AND ts.service_type <> 'shared_tag_mapping'::service_type
               RETURNING ts.id"#,
            ordered_ids as &[Uuid],
            owner_id,
            &positions as &[i32],
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;

        if updated.len() != ordered_ids.len() {
            return Err(AppError::BadRequest(
                "one or more service IDs not found, not owned by you, or are SharedTagMapping services".into(),
            ));
        }
        Ok(())
    }
}
