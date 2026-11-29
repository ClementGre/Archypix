use crate::domain::user_settings::{UserSettings, UserSettingsPatch};
use crate::infra::settings::keys;
use crate::repository::grouping::GroupingRepository;
use crate::repository::user_settings::UserSettingsRepository;
use crate::services::grouping::board;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use uuid::Uuid;

#[tracing::instrument(skip(db), fields(user_id = %user_id))]
pub async fn get(db: &PgPool, user_id: Uuid) -> Result<UserSettings, AppError> {
    UserSettingsRepository::get_or_default(db, user_id).await
}

/// Whether faces and the people model are on for the user (feature 40 §17).
pub async fn faces_enabled(
    db: &PgPool,
    settings: &Settings,
    user_id: Uuid,
) -> Result<bool, AppError> {
    Ok(UserSettingsRepository::faces_enabled(db, user_id)
        .await?
        .unwrap_or_else(|| settings.get(keys::ML_FACES_DEFAULT_FOR_NEW_USERS)))
}

/// A `409` unless faces are on for the user.
pub async fn require_faces(
    db: &PgPool,
    settings: &Settings,
    user_id: Uuid,
) -> Result<(), AppError> {
    if faces_enabled(db, settings, user_id).await? {
        Ok(())
    } else {
        Err(AppError::Conflict(
            "faces are disabled for this user".into(),
        ))
    }
}

/// `settings` with `faces_enabled` resolved against the instance default.
pub fn resolved(mut s: UserSettings, settings: &Settings) -> UserSettings {
    s.faces_enabled
        .get_or_insert_with(|| settings.get(keys::ML_FACES_DEFAULT_FOR_NEW_USERS));
    s
}

#[tracing::instrument(skip(db), fields(user_id = %user_id))]
pub async fn update(
    db: &PgPool,
    user_id: Uuid,
    patch: &UserSettingsPatch,
) -> Result<UserSettings, AppError> {
    if let Some(days) = patch.trash_retention_days {
        if !(1..=3650).contains(&days) {
            return Err(AppError::BadRequest(
                "trash_retention_days must be between 1 and 3650".to_string(),
            ));
        }
    }
    let out = UserSettingsRepository::upsert(db, user_id, patch).await?;
    // Faces off deletes the people model and the face flags; manual tags stay (§17).
    if patch.faces_enabled == Some(false) {
        if let Some(m) = board::find_people_model(db, user_id).await? {
            board::delete_model(db, user_id, m.id, false).await?;
        }
        GroupingRepository::delete_flags(db, user_id).await?;
    }
    Ok(out)
}
