use crate::domain::user_settings::{UserSettings, UserSettingsPatch};
use crate::repository::grouping::GroupingRepository;
use crate::repository::user_settings::UserSettingsRepository;
use crate::services::grouping::board;
use archypix_common::error::{AppError, map_sqlx_error};
use sqlx::PgPool;
use uuid::Uuid;

#[tracing::instrument(skip(db), fields(user_id = %user_id))]
pub async fn get(db: &PgPool, user_id: Uuid) -> Result<UserSettings, AppError> {
    UserSettingsRepository::get_or_default(db, user_id).await
}

/// A `409` unless faces are on for the user (feature 40 §17).
pub async fn require_faces(db: &PgPool, user_id: Uuid) -> Result<(), AppError> {
    if UserSettingsRepository::faces_enabled(db, user_id).await? {
        Ok(())
    } else {
        Err(AppError::Conflict(
            "faces are disabled for this user".into(),
        ))
    }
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
    let people = board::find_people_model(db, user_id).await?;
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let out = UserSettingsRepository::upsert(&mut *tx, user_id, patch).await?;
    // Faces off deletes the people model and the face flags; manual tags stay (§17).
    if patch.faces_enabled == Some(false) {
        if let Some(m) = people {
            board::delete_model_in(&mut tx, user_id, m.id, false).await?;
        }
        GroupingRepository::delete_flags(&mut *tx, user_id).await?;
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(out)
}
