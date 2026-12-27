//! Tells a JPEG that was cut short from a complete one by its structure, without decoding it
//! (06_webdav.md §7).

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Result};
use std::path::Path;

const SOI: u8 = 0xD8;
const EOI: u8 = 0xD9;
const SOS: u8 = 0xDA;

/// Where a walk over marker segments stopped.
#[derive(Debug, PartialEq)]
enum Stop {
    /// At the first byte of a scan's entropy-coded data.
    Scan,
    Eoi,
    /// The file ended first.
    Cut,
    /// Not a structure this module knows.
    Odd,
}

/// Whether the main image of the JPEG at `path` ends before its end marker. `None` when the file is
/// not a JPEG, or is one this cannot judge. What follows the main image is not looked at.
///
/// Reads the file up to that marker in constant memory. Blocking.
pub fn is_incomplete(path: &Path) -> Result<Option<bool>> {
    check(BufReader::with_capacity(64 * 1024, File::open(path)?))
}

/// Whether two ranges of a JPEG prove its main image complete: `head` is its first bytes and `tail`
/// the ones from offset `tail_start`. `false` proves nothing: [`is_incomplete`] decides.
///
/// Entropy-coded data never contains an end marker, so any one past the first scan's start is
/// enough, even if it belongs to a second image or a trailer. Only a comment or quantization table
/// between two scans could imitate one, which no camera writes.
pub fn ends_prove_complete(head: &[u8], tail: &[u8], tail_start: u64) -> bool {
    let mut rest = head;
    if !matches!(open(&mut rest), Ok(Stop::Scan)) {
        return false;
    }
    let scan_start = (head.len() - rest.len()) as u64;
    let skipped = usize::try_from(scan_start.saturating_sub(tail_start)).unwrap_or(usize::MAX);
    tail.get(skipped..)
        .is_some_and(|t| t.windows(2).any(|w| w == [0xFF, EOI]))
}

fn check(mut r: impl BufRead) -> Result<Option<bool>> {
    let mut stop = open(&mut r)?;
    if stop == Stop::Eoi {
        return Ok(None); // tables without an image
    }
    while stop == Stop::Scan {
        let marker = scan_end(&mut r)?;
        stop = segments(&mut r, marker)?;
    }
    Ok(match stop {
        Stop::Eoi => Some(false),
        Stop::Cut => Some(true),
        Stop::Scan | Stop::Odd => None,
    })
}

/// From the start of the file to its first scan.
fn open(r: &mut impl BufRead) -> Result<Stop> {
    for expected in [0xFF, SOI, 0xFF] {
        if byte(r)? != Some(expected) {
            return Ok(Stop::Odd);
        }
    }
    let marker = after_ff(r)?;
    segments(r, marker)
}

/// Skip segments, from the one whose `marker` was just read (`None`: end of file).
fn segments(r: &mut impl BufRead, mut marker: Option<u8>) -> Result<Stop> {
    loop {
        match marker {
            None => return Ok(Stop::Cut),
            Some(EOI) => return Ok(Stop::Eoi),
            // SOFn/DHT/DAC, SOS/DQT/DNL/DRI, APPn, COM. Not JPEG-LS or hierarchical files, which
            // follow other rules.
            Some(0xC0..=0xCF | 0xDA..=0xDD | 0xE0..=0xEF | 0xFE) => {}
            Some(_) => return Ok(Stop::Odd),
        }
        let (Some(hi), Some(lo)) = (byte(r)?, byte(r)?) else {
            return Ok(Stop::Cut);
        };
        let Some(len) = u64::from(u16::from_be_bytes([hi, lo])).checked_sub(2) else {
            return Ok(Stop::Odd);
        };
        if std::io::copy(&mut r.by_ref().take(len), &mut std::io::sink())? < len {
            return Ok(Stop::Cut);
        }
        if marker == Some(SOS) {
            return Ok(Stop::Scan);
        }
        marker = match byte(r)? {
            None => None,
            Some(0xFF) => after_ff(r)?,
            Some(_) => return Ok(Stop::Odd),
        };
    }
}

/// Skip entropy-coded data to the marker that ends it.
fn scan_end(r: &mut impl BufRead) -> Result<Option<u8>> {
    loop {
        r.skip_until(0xFF)?;
        match after_ff(r)? {
            Some(0x00 | 0xD0..=0xD7) => {} // stuffed 0xFF, restart
            marker => return Ok(marker),
        }
    }
}

/// The code after a `0xFF`, past any fill bytes.
fn after_ff(r: &mut impl BufRead) -> Result<Option<u8>> {
    loop {
        match byte(r)? {
            Some(0xFF) => {}
            code => return Ok(code),
        }
    }
}

fn byte(r: &mut impl BufRead) -> Result<Option<u8>> {
    r.bytes().next().transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn seg(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend(((payload.len() + 2) as u16).to_be_bytes());
        v.extend(payload);
        v
    }

    /// Entropy-coded bytes with stuffed `0xFF`s, restart markers and doubled `0xFF`s.
    fn scan(len: usize) -> Vec<u8> {
        let mut v = seg(SOS, &[1, 1, 0, 0, 63, 0]);
        for i in 0..len {
            match i % 97 {
                0 => v.extend([0xFF, 0x00]),
                50 => v.extend([0xFF, 0xD0 + (i / 97 % 8) as u8]),
                70 => v.extend([0xFF, 0xFF, 0xD3]),
                _ => v.push((i * 31 % 251) as u8),
            }
        }
        v
    }

    fn exif_with_thumbnail() -> Vec<u8> {
        let thumbnail = [&[0xFF, SOI][..], &scan(300), &[0xFF, EOI]].concat();
        seg(0xE1, &[b"Exif\0\0".as_slice(), &thumbnail].concat())
    }

    fn image(progressive: bool) -> Vec<u8> {
        let mut v = [
            &[0xFF, SOI][..],
            &exif_with_thumbnail(),
            &seg(0xDB, &[7; 65]),
        ]
        .concat();
        v.extend([0xFF, 0xFF, 0xFF]); // fill bytes before a marker
        v.extend(seg(
            if progressive { 0xC2 } else { 0xC0 },
            &[8, 0, 9, 0, 9, 1, 1, 0x11, 0],
        ));
        v.extend(seg(0xC4, &[0; 17]));
        v.extend(scan(2000));
        if progressive {
            // A table may hold the bytes of an end marker.
            v.extend(seg(0xC4, &[0xFF, EOI, 3]));
            v.extend(scan(700));
            v.extend(seg(0xFE, b"note"));
            v.extend(scan(900));
        }
        v.extend([0xFF, EOI]);
        v
    }

    fn verdict(bytes: &[u8]) -> Option<bool> {
        check(bytes).unwrap()
    }

    #[test]
    fn a_complete_image_is_never_flagged() {
        for img in [image(false), image(true)] {
            let trailers: [Vec<u8>; 6] = [
                vec![],
                vec![0; 512],
                vec![0xFF; 40],
                b"Image_UTC_Data1700000000000SEFHSEFT".to_vec(),
                [b"\0\0\0\x18ftypmp42".as_slice(), &[9; 5000]].concat(),
                // A second image, itself cut.
                image(false)[..1500].to_vec(),
            ];
            for t in trailers {
                assert_eq!(verdict(&[&img[..], &t].concat()), Some(false));
            }
        }
    }

    #[test]
    fn every_cut_is_seen() {
        for img in [image(false), image(true)] {
            for n in 3..img.len() {
                assert_eq!(verdict(&img[..n]), Some(true), "cut at {n}");
            }
            // A client that sized the file first leaves zeroes at its end.
            assert_eq!(verdict(&[&img[..1500], &[0; 900]].concat()), Some(true));
        }
        let img = image(false);
        assert!((3..img.len()).all(|n| !ends_prove_complete(&img[..n], &img[..n], 0)));
    }

    #[test]
    fn anything_else_is_undecided() {
        let odd: [Vec<u8>; 9] = [
            vec![],
            vec![0xFF, SOI],
            b"\x89PNG\r\n\x1a\n".to_vec(),
            [&[0xFF, SOI][..], &seg(0xDB, &[1; 64]), &[0xFF, EOI]].concat(),
            [&[0xFF, SOI, 0xFF, 0xDB, 0, 1][..], &[0; 64]].concat(),
            [&[0xFF, SOI][..], &seg(0xDB, &[1; 64]), b"junk"].concat(),
            [&[0xFF, SOI][..], &seg(0xF7, &[1; 9]), &scan(50)].concat(),
            [&[0xFF, SOI][..], &seg(0xDE, &[1; 9]), &scan(50)].concat(),
            [&[0xFF, SOI][..], &scan(50), &[0xFF, 0x42, 1]].concat(),
        ];
        for (i, bytes) in odd.iter().enumerate() {
            assert_eq!(verdict(bytes), None, "case {i}");
        }
    }

    #[test]
    fn hostile_bytes_do_not_panic() {
        let mut img = image(true);
        let mut x = 1u32;
        for _ in 0..20_000 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = (x >> 8) as usize % img.len();
            img[at] = x as u8;
            let _ = verdict(&img);
            let _ = ends_prove_complete(&img, &img[at..], at as u64);
        }
        assert!(!ends_prove_complete(&img, &[], u64::MAX));
        assert!(!ends_prove_complete(&[], &img, 0));
    }

    #[test]
    fn two_ranges_prove_a_complete_image() {
        for img in [image(false), image(true)] {
            let start = img.len() - 200;
            assert!(ends_prove_complete(
                &img[..1200],
                &img[start..],
                start as u64
            ));
            // Too short a head to reach the scan, or only the thumbnail's end marker in the tail.
            assert!(!ends_prove_complete(
                &img[..100],
                &img[start..],
                start as u64
            ));
            assert!(!ends_prove_complete(&img[..1200], &img[..1200], 0));
        }
    }

    #[test]
    fn reads_a_file() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(&image(false)).unwrap();
        assert_eq!(is_incomplete(f.path()).unwrap(), Some(false));
        f.as_file().set_len(1000).unwrap();
        assert_eq!(is_incomplete(f.path()).unwrap(), Some(true));
        assert!(is_incomplete(Path::new("/nonexistent")).is_err());
    }
}
