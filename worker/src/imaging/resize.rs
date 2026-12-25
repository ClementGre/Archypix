//! Thumbnails, BlurHash and dimensions, via ImageMagick. The decoding runs in a child process (the
//! worker's own `render` subcommand): a crash, a hang or a memory limit only costs that picture.

use super::sniff;
use crate::error::{Result, WorkerError};
use crate::tool;
use magick_rust::{MagickError, MagickWand, bindings, magick_wand_genesis};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use tracing::instrument;

/// The worker's hidden subcommand: `archypix-worker render <src> <dir>`.
pub const RENDER_COMMAND: &str = "render";

/// Named thumbnail variants and their target heights in pixels, largest first; the BlurHash is
/// taken from the last.
const THUMBNAIL_VARIANTS: &[(&str, usize)] = &[("large", 1000), ("medium", 500), ("small", 150)];

/// WebP compression quality for generated thumbnails (libwebp default is 75).
const THUMBNAIL_QUALITY: usize = 68;
/// The widest image WebP can hold.
const WEBP_MAX_WIDTH: usize = 16_383;

const POLICY: &str = include_str!("policy.xml");
/// Checked on the header, before any pixel is decoded.
const MAX_PIXELS: usize = 400_000_000;
const RENDER_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize)]
pub struct Rendered {
    /// Stored-raster dimensions (EXIF orientation is applied at display time): the authoritative
    /// source of `pictures.width/height`.
    pub width: i32,
    pub height: i32,
    pub blurhash: Option<String>,
}

/// Where [`render`] leaves a variant.
pub fn variant_path(dir: &Path, variant: &str) -> PathBuf {
    dir.join(format!("{variant}.webp"))
}

/// Render every thumbnail variant of `src` into `dir`, in a child process.
#[instrument(skip_all)]
pub async fn render(src: &Path, dir: &Path) -> Result<Rendered> {
    let mut cmd = tool::command(std::env::current_exe()?);
    // Spilled pixel caches go away with the job's directory, even when the child is killed.
    cmd.arg(RENDER_COMMAND).args([src, dir]).env("TMPDIR", dir);
    Ok(serde_json::from_slice(
        &tool::run(cmd, RENDER_TIMEOUT).await?,
    )?)
}

/// The child's side of [`render`].
pub fn render_main(mut args: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let (Some(src), Some(dir)) = (args.next(), args.next()) else {
        eprintln!("usage: {RENDER_COMMAND} <src> <dir>");
        return ExitCode::FAILURE;
    };
    match render_here(src.as_ref(), dir.as_ref()) {
        Ok(rendered) => {
            println!("{}", serde_json::json!(rendered));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn render_here(src: &Path, dir: &Path) -> Result<Rendered> {
    let spec = sniff::read_spec(src)?;
    init_magick()?;

    let header = new_wand()?;
    header.ping_image(&spec).map_err(magick("read header"))?;
    dimensions(&header)?;

    let image = new_wand()?;
    image.read_image(&spec).map_err(magick("read image"))?;
    let (width, height) = dimensions(&image)?;

    let mut thumb = image.clone();
    for &(name, target) in THUMBNAIL_VARIANTS {
        thumb = image.clone();
        let (w, h) = fit(width, height, target);
        thumb.thumbnail_image(w, h).map_err(magick("thumbnail"))?;
        thumb
            .set_image_format("webp")
            .map_err(magick("set format"))?;
        thumb
            .set_image_compression_quality(THUMBNAIL_QUALITY)
            .map_err(magick("set quality"))?;
        let dest = variant_path(dir, name);
        thumb
            .write_image(&format!("webp:{}", dest.display()))
            .map_err(magick("write"))?;
    }
    Ok(Rendered {
        width: width as i32,
        height: height as i32,
        blurhash: blurhash(&thumb),
    })
}

/// Start ImageMagick under our policy, whatever the host's own says.
fn init_magick() -> Result<()> {
    magick_wand_genesis();
    let wand = unsafe { bindings::NewMagickWand() };
    let policy = CString::new(POLICY).expect("no NUL in the policy");
    let applied = unsafe { bindings::MagickSetSecurityPolicy(wand, policy.as_ptr()) };
    unsafe { bindings::DestroyMagickWand(wand) };
    match applied {
        bindings::MagickBooleanType::MagickTrue => Ok(()),
        _ => Err(WorkerError::Imaging("security policy not applied".into())),
    }
}

fn new_wand() -> Result<MagickWand> {
    let mut wand = MagickWand::new();
    // HEIC-family decoders would otherwise auto-rotate; other formats ignore this define.
    wand.set_option("heic:preserve-orientation", "true")
        .map_err(magick("set heic decode option"))?;
    Ok(wand)
}

fn magick(step: &'static str) -> impl Fn(MagickError) -> WorkerError {
    move |e| WorkerError::Imaging(format!("{step}: {e}"))
}

fn dimensions(wand: &MagickWand) -> Result<(usize, usize)> {
    let (w, h) = (wand.get_image_width(), wand.get_image_height());
    match w.checked_mul(h) {
        Some(1..=MAX_PIXELS) => Ok((w, h)),
        _ => Err(WorkerError::Imaging(format!(
            "unsupported image dimensions {w}x{h}"
        ))),
    }
}

/// `target` high at the same aspect ratio, unless that is too wide for WebP.
fn fit(width: usize, height: usize, target: usize) -> (usize, usize) {
    let scaled = (target * width / height).max(1);
    if scaled <= WEBP_MAX_WIDTH {
        (scaled, target)
    } else {
        (WEBP_MAX_WIDTH, (WEBP_MAX_WIDTH * height / width).max(1))
    }
}

/// `None` on failure: a picture without one is still complete.
fn blurhash(wand: &MagickWand) -> Option<String> {
    let (w, h) = (wand.get_image_width(), wand.get_image_height());
    let (cx, cy) = match w.cmp(&h) {
        std::cmp::Ordering::Greater => (4, 3),
        std::cmp::Ordering::Equal => (3, 3),
        std::cmp::Ordering::Less => (3, 4),
    };
    let raw = wand.export_image_pixels(0, 0, w, h, "RGBA")?;
    blurhash::encode(cx, cy, w as u32, h as u32, &raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_keep_the_ratio_within_webp_limits() {
        assert_eq!(fit(4000, 3000, 1000), (1333, 1000));
        assert_eq!(fit(1, 5000, 150), (1, 150));
        assert_eq!(fit(65_000, 2000, 1000), (16_383, 504));
        assert_eq!(fit(60_000, 1, 1000), (16_383, 1));
    }

    /// The second line of defence: whatever coder is asked for, only the raster ones answer.
    #[test]
    fn the_policy_denies_every_other_coder() {
        init_magick().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("canary");
        std::fs::write(&text, "canary").unwrap();
        let svg = dir.path().join("drawing");
        std::fs::write(
            &svg,
            "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>",
        )
        .unwrap();
        let (text, svg) = (text.display(), svg.display());

        for spec in [
            svg.to_string(),
            format!("svg:{svg}"),
            format!("text:{text}"),
            format!("label:@{text}"),
            format!("ps:{text}"),
            format!("mvg:{text}"),
            format!("msl:{text}"),
            "xc:red".into(),
            "http://localhost/x.png".into(),
        ] {
            let read = MagickWand::new().read_image(&spec);
            assert!(read.is_err(), "{spec} was read");
        }
        let jpeg = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sample.jpg");
        let image = MagickWand::new();
        image.read_image(&format!("jpeg:{jpeg}")).unwrap();
        assert!(image.write_image(&format!("png:{text}.png")).is_err());
    }
}
