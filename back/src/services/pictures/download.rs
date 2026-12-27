use super::listing::presign_for_picture_list;
use super::*;
use crate::clients::federation::FederationClient;
use crate::infra::redis::Cache;
use crate::infra::s3::Storage;
use crate::repository::picture::PictureRepository;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

/// Ids per [`original_urls`] call: a client asks as it goes, the URLs being short-lived.
const MAX_DOWNLOAD_URLS: usize = 200;

/// Presigned originals of those of `ids` that `user_id` holds (feature 46 §3). One that cannot be
/// fetched (not held, grant withdrawn, owner's backend unreachable) is absent.
#[tracing::instrument(skip(db, cache, storage, settings, federation, ids), fields(user_id = %user_id, count = ids.len()))]
pub async fn original_urls(
    db: &PgPool,
    cache: &dyn Cache,
    storage: &dyn Storage,
    settings: &Settings,
    federation: &FederationClient,
    user_id: Uuid,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, String>, AppError> {
    if ids.len() > MAX_DOWNLOAD_URLS {
        return Err(AppError::BadRequest(format!(
            "at most {MAX_DOWNLOAD_URLS} pictures per request"
        )));
    }
    let mut pictures = PictureRepository::list_by_ids(db, ids).await?;
    pictures.retain(|p| p.local_user_id == user_id);
    let presigned = presign_for_picture_list(
        db, cache, storage, settings, federation, user_id, &pictures, PictureVariant::Original,
    )
    .await?;
    Ok(presigned.urls)
}
