//! The real raster type of a file, from its magic bytes: the declared MIME is never trusted.

use crate::error::{Result, WorkerError};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// HEIF brands, as the major or a compatible brand of the leading `ftyp` box.
const HEIF_BRANDS: &[&[u8; 4]] = &[
    b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"hevm", b"hevs", b"mif1", b"mif2",
    b"msf1",
];
const AVIF_BRANDS: &[&[u8; 4]] = &[b"avif", b"avis"];

/// The ImageMagick read specification (`coder:path`) forcing the coder the content calls for;
/// anything but a supported raster format is refused.
pub fn read_spec(path: &Path) -> Result<String> {
    let mut head = Vec::with_capacity(256);
    File::open(path)?.take(256).read_to_end(&mut head)?;
    let coder = raster_coder(&head)
        .ok_or_else(|| WorkerError::Imaging("not a supported raster image".into()))?;
    let path = path
        .to_str()
        .ok_or_else(|| WorkerError::Imaging("non UTF-8 path".into()))?;
    // An icon holds one image in several sizes; elsewhere only the first frame is wanted.
    let frame = if coder == "ico" { "" } else { "[0]" };
    Ok(format!("{coder}:{path}{frame}"))
}

fn raster_coder(head: &[u8]) -> Option<&'static str> {
    match head {
        [0xFF, 0xD8, 0xFF, ..] => Some("jpeg"),
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => Some("png"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("webp"),
        [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => Some("tiff"),
        [b'B', b'M', ..] => Some("bmp"),
        [0, 0, 1, 0, ..] => Some("ico"),
        [b'P', b'1'..=b'7', c, ..] if c.is_ascii_whitespace() || *c == b'#' => Some("pnm"),
        [a, b, c, d, b'f', b't', b'y', b'p', ..] => {
            let size = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
            heif_coder(&head[8..size.clamp(8, head.len())])
        }
        _ => None,
    }
}

/// `brands`: major brand, minor version, compatible brands. The major one decides when it can.
fn heif_coder(brands: &[u8]) -> Option<&'static str> {
    brands
        .chunks_exact(4)
        .enumerate()
        .filter(|(i, _)| *i != 1)
        .find_map(|(_, brand)| {
            let among = |set: &[&[u8; 4]]| set.iter().any(|b| b.as_slice() == brand);
            if among(AVIF_BRANDS) {
                Some("avif")
            } else {
                among(HEIF_BRANDS).then_some("heic")
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_coder_comes_from_the_content() {
        for (head, coder) in [
            (&b"\xff\xd8\xff\xe0"[..], Some("jpeg")),
            (b"\x89PNG\r\n\x1a\n", Some("png")),
            (b"GIF89a", Some("gif")),
            (b"RIFF\x10\0\0\0WEBPVP8 ", Some("webp")),
            (b"RIFF\x10\0\0\0AVI LIST", None),
            (b"II*\0", Some("tiff")),
            (b"MM\0\x2b", Some("tiff")),
            (b"BM\0\0", Some("bmp")),
            (b"\0\0\x01\0", Some("ico")),
            (b"P6\n1 1", Some("pnm")),
            (b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", Some("heic")),
            (b"\0\0\0\x18ftypMiHE\0\0\0\0mif1heic", Some("heic")),
            (b"\0\0\0\x18ftypavif\0\0\0\0mif1miaf", Some("avif")),
            (b"\0\0\0\x10ftypisom\0\0\0\0mif1", None),
            (b"\0\0\0\x14ftypqt  \0\0\0\0qt  ", None),
            (b"<svg xmlns='http://www.w3.org/2000/svg'/>", None),
            (b"%!PS-Adobe-3.0", None),
            (b"push graphic-context", None),
            (b"P99", None),
            (b"", None),
        ] {
            assert_eq!(raster_coder(head), coder, "{head:?}");
        }
    }
}
