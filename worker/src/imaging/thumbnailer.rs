//! Factorized thumbnail generation + upload step.
//!
//! Used by both `gen_thumbnail` and `edit_picture` handlers so the logic lives
//! in exactly one place.  The caller owns the `TempDir` (for RAII cleanup) and
//! passes the directory path in.

use crate::backend::BackendClient;
use crate::error::Result;
use crate::imaging::resize;
use archypix_common::transfer::PresignedWrites;
use std::path::Path;
use tracing::{debug, instrument, warn};

pub struct ThumbnailOutput {
    /// BlurHash string, if generation succeeded (failure is non-fatal).
    pub blurhash: Option<String>,
    /// `true` when all three variants were generated and uploaded.
    pub generated: bool,
    /// Raw decoded pixel dimensions of the source image (authoritative for `pictures.width/height`).
    pub width: Option<i32>,
    pub height: Option<i32>,
}

/// Generate WebP thumbnails and a BlurHash from the image at `src`, then
/// upload each thumbnail to the corresponding presigned PUT URL in `writes`.
///
/// Returns immediately with `generated = false` when `writes` contains no
/// thumbnail slots (EXIF-only edits, ML jobs, etc.).
///
/// The caller must pass a writable `tmp_dir` for the intermediate WebP files.
/// The directory is NOT cleaned up here — the caller is responsible for that
/// (typically by keeping a `TempDir` alive for the duration of the job).
#[instrument(skip(client, src, writes, tmp_dir), fields(src = %src.display()))]
pub async fn run(
    client: &BackendClient,
    src: &Path,
    writes: &PresignedWrites,
    tmp_dir: &Path,
) -> Result<ThumbnailOutput> {
    if !writes.has_thumbnails() {
        return Ok(ThumbnailOutput {
            blurhash: None,
            generated: false,
            width: None,
            height: None,
        });
    }

    let rendered = resize::render(src, tmp_dir).await?;
    if rendered.blurhash.is_none() {
        warn!("blurhash generation failed; skipping");
    }

    // has_thumbnails() above guarantees all three slots are populated.
    for (variant, url) in writes.thumbnail_pairs() {
        debug!(variant, "uploading thumbnail");
        client
            .upload_presigned(url, &resize::variant_path(tmp_dir, variant))
            .await?;
    }

    Ok(ThumbnailOutput {
        blurhash: rendered.blurhash,
        generated: true,
        width: Some(rendered.width),
        height: Some(rendered.height),
    })
}
