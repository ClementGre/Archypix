//! Streaming a body of untrusted length to a temp file.

use archypix_common::error::AppError;
use axum::body::Bytes;
use futures_util::{Stream, StreamExt};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;

/// Write `body` to a temp file without buffering it, stopping with `too_large` past `max_bytes`.
/// Returns the file and its size.
pub async fn to_temp_file<E: std::fmt::Display>(
    body: impl Stream<Item = Result<Bytes, E>>,
    max_bytes: u64,
    too_large: impl FnOnce() -> AppError,
) -> Result<(NamedTempFile, u64), AppError> {
    let io = |what: &'static str| move |e| AppError::InternalServerError(format!("{what}: {e}"));
    let tmp = tokio::task::spawn_blocking(NamedTempFile::new)
        .await
        .map_err(|e| AppError::InternalServerError(format!("temp file task: {e}")))?
        .map_err(io("create temp file"))?;
    let mut file = tokio::fs::File::create(tmp.path()).await.map_err(io("open temp file"))?;
    let mut body = std::pin::pin!(body);
    let mut size: u64 = 0;
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|e| AppError::BadRequest(format!("failed to read body: {e}")))?;
        size += chunk.len() as u64;
        if size > max_bytes {
            return Err(too_large());
        }
        file.write_all(&chunk).await.map_err(io("write temp file"))?;
    }
    file.flush().await.map_err(io("flush temp file"))?;
    Ok((tmp, size))
}
