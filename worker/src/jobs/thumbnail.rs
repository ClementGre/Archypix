//! Handler for `gen_thumbnail` jobs.
//!
//! Sequence: download → file_size + metadata extraction (initial only) → file_hash +
//! file_incomplete (initial only) → content_hash → thumbnail generation (only when the MIME supports
//! it) → upload → complete. Images use ExifTool metadata + ImageMagick thumbnails; videos use
//! ffprobe metadata + an ffmpeg frame-grab fed to the same WebP thumbnail pipeline (`imaging::video`).
//!
//! `file_size`/`file_hash` are computed **before** the thumbnail-support decision so that a
//! format we cannot thumbnail (e.g. a RAW/heic without a codec) still reports its size and hash
//! and completes successfully — only the thumbnails are skipped. This is what lets the backend
//! hold a correct ETag/size for every successfully-ingested picture, not just thumbnailable ones.
//!
//! Error policy:
//! - Unsupported MIME for thumbnailing  → complete without thumbnails (size/hash still reported)
//! - Image codec failure, or content that is not a supported raster format
//!                                      → `WorkerError::Imaging` (permanent)
//! - EXIF extraction failure            → a reported outcome, never a silent skip (feature 33 §6.1):
//!   a permanent one completes as `Failed`/`UnsupportedMime`, a retriable one fails the job
//! - BlurHash failure                   → log and continue (nice-to-have)
//! - Network / upload failure           → propagated `WorkerError::Http` (retriable)

use crate::backend::BackendClient;
use crate::error::{Result, WorkerError};
use crate::imaging::{content_hash as content_hash_mod, metadata, thumbnailer, video as video_mod};
use crate::peer::ReadUrl;
use archypix_common::job::GenThumbnailConfig;
use archypix_common::mime::{supports_exif, supports_image_thumbnail, supports_video};
use archypix_common::transfer::{ExifExtraction, PictureWork, PresignedWrites};
use tempfile::TempDir;
use tracing::{Instrument, debug, info, warn};

#[tracing::instrument(
    skip(client, config, read, presigned_writes),
    fields(picture_id = %config.picture_id),
)]
pub async fn handle(
    client: &BackendClient,
    config: GenThumbnailConfig,
    read: Option<ReadUrl>,
    presigned_writes: PresignedWrites,
    mime_type: Option<String>,
    work: &mut PictureWork,
) -> Result<()> {
    let read = read.ok_or_else(|| WorkerError::MissingPresignedUrl {
        key: "original".to_string(),
    })?;

    // ── MIME pre-flight (decides which path to take, not whether to fail) ─────
    // Three disjoint cases: image (ExifTool metadata + ImageMagick thumbnail), video (ffprobe metadata +
    // ffmpeg frame-grab thumbnail), or neither (still download/size/hash, skip thumbnails). An
    // unknown MIME defaults to the image path. A format we cannot thumbnail is not an error.
    let is_video = mime_type.as_deref().map(supports_video).unwrap_or(false);
    let is_image_thumbnailable = mime_type
        .as_deref()
        .map(supports_image_thumbnail)
        .unwrap_or(!is_video);
    let want_thumbnails = presigned_writes.has_thumbnails();
    if want_thumbnails && !is_video && !is_image_thumbnailable {
        warn!(mime_type = ?mime_type, "gen_thumbnail: MIME not thumbnailable; reporting size/hash only");
    }

    // An unknown MIME is attempted anyway (feature 33 §4.3): the read resolves it to a real verdict.
    let extract_image_exif =
        config.is_initial && !is_video && mime_type.as_deref().map(supports_exif).unwrap_or(true);

    // ── Download ──────────────────────────────────────────────────────────────
    let tmp = TempDir::new()?;
    let original_path = tmp.path().join("original");

    info!("Downloading original...");
    client
        .download_presigned(&read, &original_path, None)
        .await?;

    work.file_size = std::fs::metadata(&original_path)
        .map(|m| m.len() as i64)
        .ok();
    debug!(size_bytes = ?work.file_size, "Original downloaded");

    // ── Metadata extraction (initial jobs only) ───────────────────────────────────────────────────
    // Runs before the thumbnails/hashes so a retriable failure costs one download (feature 33 §6.1).
    // Image metadata via ExifTool, or video container metadata via ffprobe; both map onto
    // ExtractedExif. The outcome — not a silent skip — is what settles the picture's state.
    // Written into the caller's product so a failure *after* this point still reports it (33 §6.5).
    work.exif = if extract_image_exif || (config.is_initial && is_video) {
        let span = tracing::info_span!("metadata_extract", video = is_video);
        let result = if is_video {
            video_mod::extract_video_metadata(&original_path)
                .instrument(span)
                .await
        } else {
            let path = original_path.clone();
            tokio::task::spawn_blocking(move || span.in_scope(|| metadata::read(&path)))
                .await
                .map_err(|e| WorkerError::Imaging(format!("spawn_blocking panicked: {e}")))?
        };
        match result {
            Ok(e) => {
                debug!("metadata extracted");
                ExifExtraction::Extracted(e)
            }
            // Retriable (IO, tool outage) → fail the job; the retry budget and watchdog take over.
            Err(e) if e.is_retriable() => return Err(e),
            Err(e) => {
                warn!(error = ?e, "no engine could read this file's metadata");
                ExifExtraction::Failed
            }
        }
    } else if config.is_initial {
        warn!(mime_type = ?mime_type, "MIME type carries no readable metadata");
        ExifExtraction::UnsupportedMime
    } else {
        ExifExtraction::NotAttempted
    };

    // ── File hash (blocking) ─────────────────────────────────────────────────
    let path_for_hash = original_path.clone();
    info!(path = %path_for_hash.display(), "Hashing file...");
    work.file_hash =
        tokio::task::spawn_blocking(move || archypix_common::hash::hash_file(&path_for_hash))
            .await
            .map_err(|e| WorkerError::Imaging(format!("spawn_blocking panicked: {e}")))?;
    if work.file_hash.is_none() {
        warn!("File hash failed; skipping");
    }

    // ── Cut short before it was uploaded? (06_webdav.md §7) ──────────────────
    // Only reported: whatever is left is still the user's picture.
    if config.is_initial {
        let path_for_check = original_path.clone();
        work.file_incomplete = tokio::task::spawn_blocking(move || {
            archypix_common::jpeg::is_incomplete(&path_for_check)
        })
        .await
        .map_err(|e| WorkerError::Imaging(format!("spawn_blocking panicked: {e}")))?
        .unwrap_or_else(|e| {
            warn!(error = %e, "could not check whether the file is complete");
            None
        });
        if work.file_incomplete == Some(true) {
            warn!("the original stops before the end of its image");
        }
    }

    // ── Content hash (metadata-stripped, blocking) ───────────────────────────
    // Drives content dedup (feature 11). `None` for a format we can't strip — the backend then
    // groups by `file_hash` instead. The blocking task enters the current (job) span so its work is
    // attributed to the job trace, like the EXIF/edit spawn_blocking tasks.
    let path_for_content = original_path.clone();
    let content_span = tracing::Span::current();
    work.content_hash = tokio::task::spawn_blocking(move || {
        let _guard = content_span.enter();
        content_hash_mod::content_hash(&path_for_content)
    })
    .await
    .map_err(|e| WorkerError::Imaging(format!("spawn_blocking panicked: {e}")))?;

    // ── Thumbnails + BlurHash + upload (skipped for non-thumbnailable formats) ─
    // Images thumbnail the original directly; videos thumbnail an extracted frame. A failed
    // frame-grab is non-fatal — we complete with thumbnails skipped (like a non-thumbnailable
    // format) so the picture still reports size/hash.
    let thumb_source: Option<std::path::PathBuf> = if want_thumbnails && is_image_thumbnailable {
        Some(original_path.clone())
    } else if want_thumbnails && is_video {
        let frame = tmp.path().join("frame.png");
        let grab = video_mod::extract_frame(&original_path, &frame).await;
        match grab {
            Ok(()) => Some(frame),
            Err(e) => {
                warn!(error = ?e, "video frame extraction failed; skipping thumbnails");
                None
            }
        }
    } else {
        None
    };

    let decoded_dims = if let Some(ref src) = thumb_source {
        let thumb = thumbnailer::run(client, src, &presigned_writes, tmp.path()).await?;
        work.blurhash = thumb.blurhash;
        work.thumbnails_generated = thumb.generated;
        (thumb.width, thumb.height)
    } else {
        (None, None)
    };

    // Dimensions: prefer the decoded image (authoritative, orientation-consistent with the raw
    // thumbnails); fall back to EXIF only when the image was not decoded (non-thumbnailable format).
    // A metadata-only pass decodes nothing, so it reports none and the stored decoded ones stay.
    let exif_dims = work
        .exif
        .extracted()
        .filter(|_| !config.metadata_only)
        .map(|e| (e.width, e.height))
        .unwrap_or((None, None));
    work.width = decoded_dims.0.or(exif_dims.0);
    work.height = decoded_dims.1.or(exif_dims.1);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BackendConfig, Config};
    use axum::{Router, routing::get};

    async fn work_on(body: Vec<u8>, is_initial: bool) -> PictureWork {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/o", listener.local_addr().unwrap());
        let app = Router::new().route("/o", get(move || async move { body }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let backend = BackendConfig {
            back_url: url.clone(),
            back_domain: "b.test".into(),
        };
        let config = Config {
            backends: vec![],
            global_domain: "t.test".into(),
            worker_jwt_secret: "secret".into(),
            worker_id: "w".into(),
            poll_interval_ms: 1,
            max_concurrent_jobs: 1,
            job_types: vec![],
            listen_addr: String::new(),
            ml_enabled: false,
            ml_models_dir: Default::default(),
            max_concurrent_ml_jobs: 1,
        };
        let client = BackendClient::new(&config, &backend);
        let mut work = PictureWork::default();
        handle(
            &client,
            GenThumbnailConfig {
                picture_id: uuid::Uuid::nil(),
                is_initial,
                metadata_only: true,
            },
            Some(ReadUrl { url, peer: None }),
            PresignedWrites::default(),
            // No metadata support: the job needs none of the external tools.
            Some("image/x-unknown".into()),
            &mut work,
        )
        .await
        .unwrap();
        work
    }

    #[tokio::test]
    async fn a_cut_original_is_reported_without_failing_the_job() {
        let jpeg = include_bytes!("../../tests/fixtures/sample.jpg");
        let cut = jpeg[..jpeg.len() - 20].to_vec();

        assert_eq!(work_on(jpeg.to_vec(), true).await.file_incomplete, Some(false));
        let work = work_on(cut.clone(), true).await;
        assert_eq!(work.file_incomplete, Some(true));
        assert_eq!(work.file_size, Some(cut.len() as i64));
        assert!(work.file_hash.is_some());
        assert_eq!(work_on(b"GIF89a".to_vec(), true).await.file_incomplete, None);
        assert_eq!(work_on(cut, false).await.file_incomplete, None);
    }
}
