//! Tells a JPEG that was cut short from a complete one by its structure, without decoding it
//! (06_webdav.md §7).

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Result, Seek, SeekFrom, Write};
use std::path::Path;

const SOI: u8 = 0xD8;
const EOI: u8 = 0xD9;
const SOS: u8 = 0xDA;

/// The longest end of a Samsung trailer looked at: directory, its length and end tag. Real ones are far shorter.
const SAMSUNG_MAX: u64 = 0x10000;

/// Where a walk over marker segments stopped.
#[derive(Debug, PartialEq)]
enum Stop {
    /// At the first byte of a scan's entropy-coded data.
    Scan,
    Eoi,
    /// The file ended first, outside a scan.
    Cut,
    /// The file ended in a scan's entropy-coded data.
    ScanCut,
    /// Not a structure this module knows.
    Odd,
}

/// Whether the main image of the JPEG at `path` ends before its end marker. `None` when the file is
/// not a JPEG, or is one this cannot judge. Of what follows the main image, only a Samsung trailer
/// counts ([`ends_with_samsung_trailer`]).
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
        .is_some_and(|t| t.windows(2).any(|w| w == [0xFF, EOI]) || ends_with_samsung_trailer(t))
}

/// Whether a file with this end was written to its last byte by a Samsung camera, whose panoramas
/// have no end marker.
pub fn ends_with_samsung_trailer(tail: &[u8]) -> bool {
    samsung_directory(tail).is_some()
}

/// Give the JPEG at `path` the end marker that Samsung leaves out before its trailer, for tools that
/// need one ([45 §6](../../doc/features/45_incomplete_photos.md)). Returns whether the file changed:
/// not when the main image has its marker, nor unless the trailer accounts for all that follows it.
///
/// The file is replaced whole or not at all, in constant memory. Blocking.
pub fn add_end_marker(path: &Path) -> Result<bool> {
    let file = File::open(path)?;
    let Some(trailer) = samsung_trailer_start(&file)? else {
        return Ok(false);
    };
    (&file).seek(SeekFrom::Start(0))?;
    let (_, stop) = walk(BufReader::with_capacity(64 * 1024, (&file).take(trailer)))?;
    if stop != Stop::ScanCut {
        return Ok(false);
    }
    splice(path, &file, trailer, 0, &[0xFF, EOI])?;
    Ok(true)
}

/// Undo [`add_end_marker`] on a file whose metadata may have been rewritten since.
pub fn remove_end_marker(path: &Path) -> Result<bool> {
    let file = File::open(path)?;
    let Some(at) = samsung_trailer_start(&file)?.and_then(|t| t.checked_sub(2)) else {
        return Ok(false);
    };
    if read_at::<2>(&file, at)? != [0xFF, EOI] {
        return Ok(false);
    }
    splice(path, &file, at, 2, &[])?;
    Ok(true)
}

/// Replace `path` by `file` with the `skip` bytes at `at` exchanged for `insert`.
fn splice(path: &Path, mut file: &File, at: u64, skip: u64, insert: &[u8]) -> Result<()> {
    let mut out = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    file.seek(SeekFrom::Start(0))?;
    std::io::copy(&mut file.take(at), &mut out)?;
    out.write_all(insert)?;
    file.seek(SeekFrom::Start(at + skip))?;
    std::io::copy(&mut file, &mut out)?;
    out.persist(path)?;
    Ok(())
}

/// The directory (`SEFH`, version, number of entries, then 12 bytes for each) closing a Samsung
/// trailer, before its own length and `SEFT`.
fn samsung_directory(tail: &[u8]) -> Option<&[u8]> {
    let (rest, end) = tail.split_last_chunk::<8>()?;
    let len = u32_at(end, 0).filter(|&len| end.ends_with(b"SEFT") && len + 8 <= SAMSUNG_MAX)?;
    let dir = rest.get(rest.len().checked_sub(len as usize)?..)?;
    let whole = dir.starts_with(b"SEFH") && 12 + 12 * u32_at(dir, 8)? <= len;
    whole.then_some(dir)
}

/// Where the first block of a Samsung trailer starts, when all its blocks fit in the file. An entry
/// is the block's first 4 bytes, its distance back from the directory, and its size.
fn samsung_trailer_start(mut file: &File) -> Result<Option<u64>> {
    let tail = read_tail(&mut file)?;
    let Some(dir) = samsung_directory(&tail) else {
        return Ok(None);
    };
    let dir_start = file.metadata()?.len().saturating_sub(8 + dir.len() as u64);
    let count = u32_at(dir, 8).unwrap_or(0) as usize;
    let mut first: Option<(u64, &[u8])> = None;
    for entry in dir[12..].chunks_exact(12).take(count) {
        let (Some(back), Some(size)) = (u32_at(entry, 4), u32_at(entry, 8)) else {
            return Ok(None);
        };
        if size < 8 || size > back || back > dir_start {
            return Ok(None);
        }
        if first.is_none_or(|(furthest, _)| back > furthest) {
            first = Some((back, &entry[..4]));
        }
    }
    let Some((back, head)) = first else {
        return Ok(None);
    };
    let start = dir_start - back;
    Ok((read_at::<4>(file, start)? == head).then_some(start))
}

fn read_tail(r: &mut (impl Read + Seek)) -> Result<Vec<u8>> {
    let size = r.seek(SeekFrom::End(0))?;
    r.seek(SeekFrom::Start(size.saturating_sub(SAMSUNG_MAX)))?;
    let mut tail = Vec::new();
    r.take(SAMSUNG_MAX).read_to_end(&mut tail)?;
    Ok(tail)
}

fn read_at<const N: usize>(mut file: &File, at: u64) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn u32_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?).into())
}

fn check(mut r: impl BufRead + Seek) -> Result<Option<bool>> {
    let (has_image, stop) = walk(&mut r)?;
    if stop == Stop::Eoi {
        return Ok(has_image.then_some(false)); // `None`: tables without an image
    }
    // The walk ends anywhere in a trailer that no end marker precedes.
    if has_image && ends_with_samsung_trailer(&read_tail(&mut r)?) {
        return Ok(Some(false));
    }
    Ok((stop != Stop::Odd).then_some(true))
}

/// To the end of the main image. Returns whether it has a scan, and where the walk stopped.
fn walk(mut r: impl BufRead) -> Result<(bool, Stop)> {
    let mut stop = open(&mut r)?;
    let has_image = stop == Stop::Scan;
    while stop == Stop::Scan {
        stop = match scan_end(&mut r)? {
            None => Stop::ScanCut,
            marker => segments(&mut r, marker)?,
        };
    }
    Ok((has_image, stop))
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
        check(std::io::Cursor::new(bytes)).unwrap()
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
            let _ = ends_with_samsung_trailer(&img[at..]);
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

    /// A Samsung trailer holding `data`.
    fn samsung(data: &[u8]) -> Vec<u8> {
        let mut dir = [&b"SEFH"[..], &101u32.to_le_bytes(), &1u32.to_le_bytes()].concat();
        dir.extend([0, 0, 0x01, 0x0A]);
        dir.extend([data.len() as u32; 2].map(u32::to_le_bytes).as_flattened());
        [data, &dir, &(dir.len() as u32).to_le_bytes(), b"SEFT"].concat()
    }

    #[test]
    fn a_samsung_panorama_has_no_end_marker() {
        let eoi_less = |progressive| {
            image(progressive)
                .strip_suffix(&[0xFF, EOI])
                .unwrap()
                .to_vec()
        };
        // What the walk meets in there: nothing, a marker it does not know, a segment past the end, an image.
        let contents: [&[u8]; 5] = [
            b"Image_UTC_Data1700000000000",
            &[0xFF, 0x42, 1, 2, 3],
            &[0xFF, 0xE1, 0xFF, 0xF0, 1],
            &image(false)[..1500],
            &[0xFF],
        ];
        for progressive in [false, true] {
            let img = eoi_less(progressive);
            for (i, data) in contents.into_iter().enumerate() {
                let file = [&img[..], &samsung(data)].concat();
                assert_eq!(verdict(&file), Some(false), "case {i}");
                let start = file.len() - 60;
                assert!(ends_prove_complete(
                    &file[..1200],
                    &file[start..],
                    start as u64
                ));
                for n in 3..file.len() {
                    // Inside the trailer, the walk may meet something unknown before the cut.
                    let seen = verdict(&file[..n]);
                    assert!(
                        seen == Some(true) || seen.is_none() && n > img.len(),
                        "case {i} cut at {n}"
                    );
                    assert!(!ends_with_samsung_trailer(&file[..n]));
                }
            }
        }
        // Its last bytes prove nothing of a file whose image is not reached, or that is none.
        let trailer = samsung(b"x");
        assert_eq!(verdict(&trailer), None);
        assert!(!ends_prove_complete(&image(false)[..100], &trailer, 5000));
    }

    #[test]
    fn a_samsung_trailer_must_hold_together() {
        let good = samsung(b"data");
        assert!(ends_with_samsung_trailer(&good));
        let n = good.len();
        // Its end tag, length, header and number of entries.
        for at in [n - 1, n - 8, n - 7, n - 5, n - 32, n - 24, n - 21] {
            let mut bad = good.clone();
            bad[at] ^= 0xFF;
            assert!(!ends_with_samsung_trailer(&bad), "byte {at}");
        }
        for tail in [
            &b""[..],
            b"SEFT",
            b"\0\0\0\0SEFT",
            b"SEFH\x04\0\0\0SEFT",
            &[0xFF; 12],
            &good[5..],
        ] {
            assert!(!ends_with_samsung_trailer(tail));
        }
        assert!(!ends_with_samsung_trailer(&[&good[..], b"\0"].concat()));
    }

    /// A Samsung trailer of these blocks, with `gap` bytes no entry covers between them.
    fn blocks(blocks: &[(u16, &[u8])], gap: usize) -> Vec<u8> {
        let mut out = vec![];
        let mut starts = vec![];
        for (kind, value) in blocks {
            starts.push((out.len(), 12 + value.len()));
            out.extend([0, 0]);
            out.extend(kind.to_le_bytes());
            out.extend(4u32.to_le_bytes());
            out.extend(b"Name");
            out.extend(*value);
            out.extend(vec![0xAB; gap]);
        }
        let data = out.clone();
        out.extend(b"SEFH");
        out.extend(101u32.to_le_bytes());
        out.extend((blocks.len() as u32).to_le_bytes());
        for (start, size) in &starts {
            out.extend(&data[*start..start + 4]);
            out.extend(((data.len() - start) as u32).to_le_bytes());
            out.extend((*size as u32).to_le_bytes());
        }
        let len = (out.len() - data.len()) as u32;
        out.extend(len.to_le_bytes());
        out.extend(b"SEFT");
        out
    }

    /// The bytes `edit` leaves of `bytes`, and what it returned.
    fn on_file(bytes: &[u8], edit: impl Fn(&Path) -> Result<bool>) -> (bool, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original");
        std::fs::write(&path, bytes).unwrap();
        let changed = edit(&path).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        (changed, std::fs::read(&path).unwrap())
    }

    #[test]
    fn the_end_marker_goes_right_before_the_samsung_trailer() {
        let embedded = image(false);
        let trailers = [
            blocks(&[(0x0A01, b"1700000000000")], 0),
            blocks(&[(0x0A01, b"\xFF\xD9"), (0x0C61, &embedded)], 0),
            blocks(&[(0x0001, &embedded), (0x0A01, &[0xFF; 9])], 7),
        ];
        for img in [image(false), image(true)] {
            let bare = img.strip_suffix(&[0xFF, EOI]).unwrap();
            for t in &trailers {
                let file = [bare, t].concat();
                let marked = [&img[..], t].concat();
                assert_eq!(on_file(&file, add_end_marker), (true, marked.clone()));
                assert_eq!(on_file(&marked, remove_end_marker), (true, file.clone()));
                assert_eq!(on_file(&marked, add_end_marker), (false, marked));
                assert_eq!(on_file(&file, remove_end_marker), (false, file));
            }
        }
    }

    #[test]
    fn no_end_marker_is_added_to_any_other_file() {
        let img = image(true);
        let bare = img.strip_suffix(&[0xFF, EOI]).unwrap();
        let trailer = blocks(&[(0x0A01, b"1700000000000"), (0x0C61, b"value")], 0);
        let file = [bare, &trailer].concat();
        let same = |bytes: &[u8], what: &str| {
            assert_eq!(
                on_file(bytes, add_end_marker),
                (false, bytes.to_vec()),
                "{what}"
            );
        };
        same(&img, "complete");
        same(&[&img[..], &[0; 300]].concat(), "padded");
        for n in (0..file.len())
            .step_by(37)
            .chain(file.len() - 60..file.len())
        {
            same(&file[..n], "cut");
        }
        same(&trailer, "no image");
        same(&[&img[..100], &trailer].concat(), "cut in a header");
        same(&[bare, &[0xFF, 0x42], &trailer].concat(), "unknown marker");
        same(&[bare, &blocks(&[], 0)].concat(), "no block");
        // Each entry's type, distance and size, as well as the first block's own type.
        let entry = file.len() - 8 - 24;
        for at in [
            entry + 2,
            entry + 5,
            entry + 7,
            entry + 9,
            entry + 19,
            bare.len() + 2,
        ] {
            let mut bad = file.clone();
            bad[at] ^= 0x7F;
            same(&bad, &format!("byte {at}"));
        }
        // An entry reaching back into a header.
        let mut bad = file.clone();
        let back = (file.len() - 8 - 36 - 50) as u32;
        bad[entry + 4..entry + 8].copy_from_slice(&back.to_le_bytes());
        same(&bad, "in a header");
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
