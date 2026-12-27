//! JPEG originals possibly cut short before their upload (feature 45).

use crate::infra::s3::{self, Kind, Location, Storage};
use crate::infra::spool;
use crate::repository::incomplete_scan::{IncompleteScanRepository, ScanState, UserCounts};
use archypix_common::error::AppError;
use archypix_common::jpeg;
use archypix_common::settings::Settings;
use serde::Serialize;
use sqlx::PgPool;
use std::path::Path;
use uuid::Uuid;

/// Enough of a photo to hold its metadata and previews, then its end.
const HEAD: u64 = 256 * 1024;
const TAIL: u64 = 64 * 1024;

/// [`jpeg::is_incomplete`] off the async runtime.
pub async fn check_file(path: &Path) -> Result<Option<bool>, AppError> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || jpeg::is_incomplete(&path))
        .await
        .map_err(|e| AppError::InternalServerError(format!("jpeg check task: {e}")))?
        .map_err(|e| AppError::InternalServerError(format!("jpeg check: {e}")))
}

/// The same for a stored object, read whole only when its two ends prove nothing.
async fn check_object(storage: &dyn Storage, at: &Location) -> Result<Option<bool>, AppError> {
    let size = storage.object_size(&at.bucket, &at.key).await? as u64;
    if size > HEAD + TAIL {
        let start = size - TAIL;
        let head = storage.get_range(&at.bucket, &at.key, 0, HEAD).await?;
        let tail = storage.get_range(&at.bucket, &at.key, start, TAIL).await?;
        if jpeg::ends_prove_complete(&head, &tail, start) {
            return Ok(Some(false));
        }
    }
    let object = storage.get_object(&at.bucket, &at.key).await?;
    let (file, read) =
        spool::to_temp_file(object.body.into_data_stream(), u64::MAX, || AppError::NotFound).await?;
    // A download that stopped would pass for a cut photo.
    if read != object.size {
        return Err(AppError::InternalServerError(format!(
            "read {read} of {} bytes of {}",
            object.size, at.key
        )));
    }
    check_file(file.path()).await
}

/// Whether the file a mark is on ends with a Samsung trailer: older checks marked those panoramas. Anything
/// else would not do, an edit giving a cut file a proper ending (feature 45 §3).
async fn wrongly_marked(storage: &dyn Storage, at: &Location) -> Result<bool, AppError> {
    let size = storage.object_size(&at.bucket, &at.key).await? as u64;
    let start = size.saturating_sub(TAIL);
    let tail = storage.get_range(&at.bucket, &at.key, start, TAIL).await?;
    Ok(jpeg::ends_with_samsung_trailer(&tail))
}

/// Check the original of a picture whose row says nothing, or that it is incomplete (`known`), and store
/// the verdict.
#[tracing::instrument(skip(db, storage, settings, user_id, file_hash))]
pub async fn check_original(
    db: &PgPool,
    storage: &dyn Storage,
    settings: &Settings,
    user_id: Uuid,
    picture_id: Uuid,
    file_hash: Option<&str>,
    known: Option<bool>,
) -> Result<Option<bool>, AppError> {
    let at = s3::picture(settings, Kind::Original, user_id, picture_id);
    let verdict = match known {
        Some(true) => Some(!wrongly_marked(storage, &at).await?),
        _ => check_object(storage, &at).await?,
    };
    if let Some(new) = verdict.filter(|_| verdict != known) {
        IncompleteScanRepository::record(db, picture_id, file_hash, known, new).await?;
    }
    Ok(verdict)
}

/// What the admin sees of the scan: counts only, never which photos.
#[derive(Debug, Serialize)]
pub struct ScanReport {
    /// `None` until a first scan is started.
    pub scan: Option<ScanState>,
    pub users: Vec<UserCounts>,
}

pub async fn report(db: &PgPool) -> Result<ScanReport, AppError> {
    Ok(ScanReport {
        scan: IncompleteScanRepository::state(db).await?,
        users: IncompleteScanRepository::counts(db).await?,
    })
}
