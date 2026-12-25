use crate::backend::BackendClient;
use crate::error::{Result, WorkerError};
use crate::peer::ReadUrl;
use archypix_common::job::MlAnalyzeConfig;
use archypix_ml::{Engines, MlAnalysis, MlError};
use std::sync::Arc;
use tracing::info;

/// The `large` thumbnail of a received picture comes from another instance.
const MAX_THUMBNAIL_BYTES: u64 = 32 << 20;

/// `ml_analyze`: download the `large` thumbnail, then decode and analyse it upright (feature 40
/// §5.2). A missing or undecodable thumbnail is permanent; a network or model fault is retried.
pub async fn handle(
    client: &BackendClient,
    engines: Arc<Engines>,
    config: MlAnalyzeConfig,
    read: Option<ReadUrl>,
) -> Result<MlAnalysis> {
    let read = read.ok_or_else(|| WorkerError::MissingPresignedUrl {
        key: "large".into(),
    })?;
    let tmp = tempfile::NamedTempFile::new()?;
    client
        .download_presigned(&read, tmp.path(), Some(MAX_THUMBNAIL_BYTES))
        .await?;

    let analysis = tokio::task::spawn_blocking(move || {
        let img = archypix_ml::preprocess::decode(&std::fs::read(tmp.path())?)?;
        archypix_ml::analyse(&engines, &img, config.orientation, config.faces)
    })
    .await
    .map_err(|e| WorkerError::Model(e.to_string()))?
    .map_err(|e| match e {
        MlError::Decode(msg) => WorkerError::Imaging(msg),
        other => WorkerError::Model(other.to_string()),
    })?;
    info!(faces = analysis.faces.len(), "analysed");
    Ok(analysis)
}
