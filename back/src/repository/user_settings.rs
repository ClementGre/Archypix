use crate::domain::user_settings::{
    Hemisphere, SensitiveDisplayMode, UserSettings, UserSettingsPatch, VersioningMode,
};
use archypix_common::error::{AppError, map_sqlx_error};
use sqlx::{Executor, PgPool, Postgres};
use uuid::Uuid;

pub struct UserSettingsRepository;

impl UserSettingsRepository {
    /// The user's `trash_retention_days` (defaulting to 30 when no settings row exists yet) — a
    /// read-only lookup that does **not** create a row. Used by the announcement step (derived
    /// `owner_purge_at`) and the purge sweep.
    #[tracing::instrument(skip(ex), fields(user_id = %user_id))]
    pub async fn trash_retention_days<'e, E>(ex: E, user_id: Uuid) -> Result<i32, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let v = sqlx::query_scalar!(
            "SELECT trash_retention_days FROM user_settings WHERE user_id = $1",
            user_id,
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(v.unwrap_or(30))
    }

    /// The user's `faces_enabled` (the instance default without a row), without creating a row.
    #[tracing::instrument(skip(ex), fields(user_id = %user_id))]
    pub async fn faces_enabled<'e, E>(ex: E, user_id: Uuid) -> Result<bool, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let v = sqlx::query_scalar!(
            r#"SELECT coalesce((SELECT faces_enabled FROM user_settings WHERE user_id = $1),
                               faces_default()) AS "on!""#,
            user_id,
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(v)
    }

    /// Get settings for the given user, inserting a default row if not yet present.
    #[tracing::instrument(skip(db), fields(user_id = %user_id))]
    pub async fn get_or_default(db: &PgPool, user_id: Uuid) -> Result<UserSettings, AppError> {
        // Insert defaults if not present, then select
        sqlx::query!(
            "INSERT INTO user_settings (user_id) VALUES ($1) ON CONFLICT (user_id) DO NOTHING",
            user_id
        )
        .execute(db)
        .await
        .map_err(map_sqlx_error)?;

        sqlx::query_as!(
            UserSettings,
            r#"SELECT user_id, versioning_mode as "versioning_mode: VersioningMode",
                      trash_retention_days, hemisphere as "hemisphere: Hemisphere",
                      sensitive_display_mode as "sensitive_display_mode: SensitiveDisplayMode",
                      faces_enabled, onboarded_at, advanced_ui, created_at, updated_at
               FROM user_settings
               WHERE user_id = $1"#,
            user_id,
        )
        .fetch_one(db)
        .await
        .map_err(map_sqlx_error)
    }

    /// Upsert settings. `None` fields keep the existing value (or the column default on insert).
    #[tracing::instrument(skip(ex), fields(user_id = %user_id))]
    pub async fn upsert<'e, E>(
        ex: E,
        user_id: Uuid,
        patch: &UserSettingsPatch,
    ) -> Result<UserSettings, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            UserSettings,
            r#"INSERT INTO user_settings
                   (user_id, versioning_mode, trash_retention_days, hemisphere, sensitive_display_mode,
                    faces_enabled, onboarded_at, advanced_ui)
               VALUES ($1, COALESCE($2, 'none'::versioning_mode), COALESCE($3, 30),
                       COALESCE($4, 'north'::hemisphere), COALESCE($5, 'blurred'::sensitive_display_mode),
                       COALESCE($6, faces_default()),
                       CASE WHEN $7::bool THEN now() AT TIME ZONE 'utc' END, COALESCE($8, false))
               ON CONFLICT (user_id) DO UPDATE SET
                   versioning_mode = COALESCE($2, user_settings.versioning_mode),
                   trash_retention_days = COALESCE($3, user_settings.trash_retention_days),
                   hemisphere = COALESCE($4, user_settings.hemisphere),
                   sensitive_display_mode = COALESCE($5, user_settings.sensitive_display_mode),
                   faces_enabled = COALESCE($6, user_settings.faces_enabled),
                   onboarded_at = CASE $7::bool
                       WHEN true THEN COALESCE(user_settings.onboarded_at, now() AT TIME ZONE 'utc')
                       WHEN false THEN NULL
                       ELSE user_settings.onboarded_at END,
                   advanced_ui = COALESCE($8, user_settings.advanced_ui)
               RETURNING user_id, versioning_mode as "versioning_mode: VersioningMode",
                         trash_retention_days, hemisphere as "hemisphere: Hemisphere",
                         sensitive_display_mode as "sensitive_display_mode: SensitiveDisplayMode",
                         faces_enabled, onboarded_at, advanced_ui, created_at, updated_at"#,
            user_id,
            patch.versioning_mode as Option<VersioningMode>,
            patch.trash_retention_days,
            patch.hemisphere as Option<Hemisphere>,
            patch.sensitive_display_mode as Option<SensitiveDisplayMode>,
            patch.faces_enabled,
            patch.onboarded,
            patch.advanced_ui,
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }
}
