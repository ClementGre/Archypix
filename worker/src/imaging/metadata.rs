//! Picture metadata (feature 37): ExifTool for the tags, the HEIF container for orientation.
//! Blocking — call inside `tokio::task::spawn_blocking`.

mod bmff;
mod exiftool;
mod stay_open;

use crate::error::{Result, WorkerError};
use archypix_common::job::{ExtractedExif, FullExif};
use archypix_common::jpeg;
use bmff::Heif;
use std::path::Path;
use tracing::{debug, instrument};

pub use exiftool::exiftool_available;

/// Read a file's metadata (feature 33 §3.2). A HEIF's orientation comes from its container (37 §2).
#[instrument(skip(path), fields(file = ?path.file_name()))]
pub fn read(path: &Path) -> Result<ExtractedExif> {
    let mut extracted = exiftool::read(path)?;
    let heif = Heif::open(path)?;
    if let Some(heif) = &heif {
        extracted.exif.orientation = heif.orientation();
    }
    debug!(
        captured_at = ?extracted.exif.captured_at,
        has_gps = extracted.exif.gps_lat.is_some(),
        orientation = ?extracted.exif.orientation,
        heif = heif.is_some(),
        "metadata read"
    );
    Ok(extracted)
}

/// Rewrite the file's editable metadata to exactly `target` (feature 31 §3.3) and return what the
/// file then holds. `Ok` means the file was found to hold every value set and none removed.
#[instrument(skip(path, target), fields(file = ?path.file_name()))]
pub fn write_target(path: &Path, target: &FullExif) -> Result<ExtractedExif> {
    // ExifTool wants the end marker that Samsung panoramas lack. The file gets back its own structure,
    // so its content hash stays (feature 45 §6).
    let marked = jpeg::add_end_marker(path)?;
    exiftool::write_target(path, target)?;
    if marked {
        jpeg::remove_end_marker(path)?;
    }
    if let Some(heif) = Heif::open(path)? {
        heif.write_orientation(path, target.orientation)?;
    }
    // The write already succeeded, so an unreadable result is no format verdict (feature 31 §6).
    let written = read(path).map_err(|e| match e {
        WorkerError::UnsupportedFormat(m) => {
            WorkerError::Exif(format!("read-back after write failed: {m}"))
        }
        e => e,
    })?;
    check_written(target, &written.exif)?;
    Ok(written)
}

/// ExifTool reports success when it drops a value or leaves one behind (feature 31 §3.3).
fn check_written(target: &FullExif, written: &FullExif) -> Result<()> {
    for (what, fields) in [
        ("cannot hold the new", target.missing_from(written)),
        ("still holds the removed", written.missing_from(target)),
    ] {
        if !fields.is_empty() {
            let fields = fields.join(", ");
            return Err(WorkerError::Exif(format!("the file {what} {fields}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::content_hash::content_hash;
    use archypix_common::job::CameraExif;
    use chrono::NaiveDateTime;
    use magick_rust::MagickWand;
    use std::path::PathBuf;
    use std::process::Command;

    /// Smallest valid JPEG the fixtures stamp EXIF onto (8x8 grey, no metadata).
    const TINY_JPEG: &[u8] = b"\
    \xff\xd8\xff\xe0\x00\x10\x4a\x46\x49\x46\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xdb\x00\x43\
    \x00\x28\x1c\x1e\x23\x1e\x19\x28\x23\x21\x23\x2d\x2b\x28\x30\x3c\x64\x41\x3c\x37\x37\x3c\x7b\x58\
    \x5d\x49\x64\x91\x80\x99\x96\x8f\x80\x8c\x8a\xa0\xb4\xe6\xc3\xa0\xaa\xda\xad\x8a\x8c\xc8\xff\xcb\
    \xda\xee\xf5\xff\xff\xff\x9b\xc1\xff\xff\xff\xfa\xff\xe6\xfd\xff\xf8\xff\xc0\x00\x0b\x08\x00\x08\
    \x00\x08\x01\x01\x11\x00\xff\xc4\x00\x14\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
    \x00\x00\x00\x00\xff\xc4\x00\x14\x10\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
    \x00\x00\xff\xda\x00\x08\x01\x01\x00\x00\x3f\x00\x3f\xff\xd9";
    const PLAIN_HEIC: &[u8] = include_bytes!("metadata/testdata/plain.heic");
    const APPLE6_HEIC: &[u8] = include_bytes!("metadata/testdata/apple6.heic");

    /// Write `bytes` into `dir` and stamp `tags` onto them with exiftool.
    fn fixture(dir: &Path, name: &str, bytes: &[u8], tags: &[&str]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        if !tags.is_empty() {
            let status = Command::new("exiftool")
                .arg("-q")
                .arg("-overwrite_original")
                .args(tags)
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
        }
        path
    }

    fn at(s: &str) -> Option<NaiveDateTime> {
        Some(NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap())
    }

    /// Equality up to the GPS tolerance of the diff badges (31 §8): degrees are reassembled from the
    /// stored deg/min/sec rationals, so the last ULPs differ.
    fn assert_same(actual: &FullExif, expected: &FullExif, what: &str) {
        let close = |x: Option<f64>, y: Option<f64>| match (x, y) {
            (Some(x), Some(y)) => (x - y).abs() <= 1e-5,
            (x, y) => x == y,
        };
        assert!(
            close(actual.gps_lat, expected.gps_lat),
            "{what}: gps_lat {actual:?}"
        );
        assert!(
            close(actual.gps_lng, expected.gps_lng),
            "{what}: gps_lng {actual:?}"
        );
        let strip = |e: &FullExif| FullExif {
            gps_lat: None,
            gps_lng: None,
            ..e.clone()
        };
        assert_eq!(strip(actual), strip(expected), "{what}");
    }

    /// What rexiv2 read from each file before it was removed (37 §2): the normalization points
    /// (33 §3.3) stay pinned.
    #[test]
    fn the_corpus_reads_as_rexiv2_did() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let corpus: &[(&str, &[&str], FullExif)] = &[
            ("bare.jpg", &[], FullExif::default()),
            (
                "full.jpg",
                &[
                    "-DateTimeOriginal=2024:06:01 12:00:00",
                    "-CreateDate=2024:06:01 12:00:00",
                    "-ModifyDate=2024:06:01 12:00:01",
                    "-Orientation#=6",
                    "-GPSLatitude=48.858222",
                    "-GPSLatitudeRef=N",
                    "-GPSLongitude=2.2945",
                    "-GPSLongitudeRef=E",
                    "-GPSAltitude=35",
                    "-GPSAltitudeRef#=0",
                    "-GPSHPositioningError=4.735",
                    "-Make=Canon",
                    "-Model=EOS R5",
                    "-ISO=400",
                    "-FocalLengthIn35mmFormat=50",
                    "-FNumber=1.8",
                    "-ExposureTime=1/125",
                ],
                FullExif {
                    captured_at: at("2024-06-01 12:00:00"),
                    gps_lat: Some(48.858222),
                    gps_lng: Some(2.2945),
                    gps_alt: Some(35),
                    gps_accuracy_m: Some(4.74),
                    orientation: Some(6),
                    camera: CameraExif {
                        camera_brand: Some("Canon".into()),
                        camera_model: Some("EOS R5".into()),
                        focal_length_mm: Some(50.0),
                        f_number: Some(1.8),
                        iso_speed: Some(400),
                        exposure_time_num: Some(1),
                        exposure_time_den: Some(125),
                        ..Default::default()
                    },
                },
            ),
            (
                // Southern/western hemisphere and below sea level: both signs are applied.
                "below_sea_level.jpg",
                &[
                    "-GPSLatitude=33.8688",
                    "-GPSLatitudeRef=S",
                    "-GPSLongitude=151.2093",
                    "-GPSLongitudeRef=W",
                    "-GPSAltitude=12",
                    "-GPSAltitudeRef#=1",
                    "-ExposureTime=1/4000",
                ],
                FullExif {
                    gps_lat: Some(-33.8688),
                    gps_lng: Some(-151.2093),
                    gps_alt: Some(-12),
                    camera: CameraExif {
                        exposure_time_num: Some(1),
                        exposure_time_den: Some(4000),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ),
            (
                // Coordinates with no altitude at all: the presence gate holds.
                "no_altitude.jpg",
                &[
                    "-GPSLatitude=10.5",
                    "-GPSLatitudeRef=N",
                    "-GPSLongitude=20.25",
                    "-GPSLongitudeRef=E",
                    "-Orientation#=1",
                ],
                FullExif {
                    gps_lat: Some(10.5),
                    gps_lng: Some(20.25),
                    orientation: Some(1),
                    ..Default::default()
                },
            ),
            (
                // The capture-date chain falls through to IFD0:ModifyDate; 9 is no orientation.
                "modify_date_only.jpg",
                &["-ModifyDate=2019:03:04 05:06:07", "-Orientation#=9"],
                FullExif {
                    captured_at: at("2019-03-04 05:06:07"),
                    ..Default::default()
                },
            ),
            (
                // A receiver with no lock stamps a complete (0,0) group: no location (30 §12.11).
                "no_fix.jpg",
                &[
                    "-GPSLatitude=0",
                    "-GPSLatitudeRef=N",
                    "-GPSLongitude=0",
                    "-GPSLongitudeRef=E",
                    "-GPSAltitude=0",
                    "-GPSAltitudeRef#=0",
                    "-GPSHPositioningError=0",
                    "-DateTimeOriginal=2024:06:01 12:00:00",
                ],
                FullExif {
                    captured_at: at("2024-06-01 12:00:00"),
                    ..Default::default()
                },
            ),
        ];
        for (name, tags, expected) in corpus {
            let read = read(&fixture(dir.path(), name, TINY_JPEG, tags)).unwrap();
            assert_same(&read.exif, expected, name);
        }
    }

    /// Writing a target then reading it back yields the target, on both write paths: every field
    /// set, a sparse target (each absent field deleted), and an empty one.
    #[test]
    fn a_target_round_trips_exactly() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let full = FullExif {
            captured_at: at("2024-06-01 12:00:00"),
            gps_lat: Some(-48.858222),
            gps_lng: Some(2.2945),
            gps_alt: Some(-35),
            gps_accuracy_m: Some(1234.56),
            orientation: Some(5),
            camera: CameraExif {
                camera_brand: Some("Canon".into()),
                camera_model: Some("EOS R5".into()),
                focal_length_mm: Some(50.0),
                f_number: Some(1.78),
                iso_speed: Some(400),
                exposure_time_num: Some(1),
                exposure_time_den: Some(125),
                ..Default::default()
            },
        };
        let sparse = FullExif {
            gps_lat: Some(10.5),
            gps_lng: Some(-20.25),
            orientation: Some(1),
            camera: CameraExif {
                iso_speed: Some(100),
                ..Default::default()
            },
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in [("a.jpg", TINY_JPEG), ("a.heic", PLAIN_HEIC)] {
            let path = fixture(dir.path(), name, bytes, &[]);
            for target in [&full, &sparse, &FullExif::default()] {
                write_target(&path, target).unwrap();
                assert_same(&read(&path).unwrap().exif, target, name);
            }
        }
    }

    /// A date edit leaves no other copy of the old date: ImageIO prefers a stale IPTC date over
    /// EXIF once the IPTC digest mismatches (37 §3.3).
    fn pixels(jpeg: &[u8]) -> Vec<u8> {
        magick_rust::magick_wand_genesis();
        let wand = MagickWand::new();
        wand.read_image_blob(jpeg).unwrap();
        let (w, h) = (wand.get_image_width(), wand.get_image_height());
        wand.export_image_pixels(0, 0, w, h, "RGB").unwrap()
    }

    fn samsung_trailer(value: &[u8]) -> Vec<u8> {
        let kind = [0, 0, 0x01, 0x0A];
        let block = [&kind, &4u32.to_le_bytes()[..], b"Name", value].concat();
        let size = (block.len() as u32).to_le_bytes();
        let mut out = [&block[..], b"SEFH", &[101, 0, 0, 0, 1, 0, 0, 0]].concat();
        out.extend([kind, size, size, 24u32.to_le_bytes()].concat());
        out.extend(b"SEFT");
        out
    }

    /// Feature 45 §6: Samsung's panoramas have no end marker before their trailer.
    #[test]
    fn a_samsung_panorama_takes_edits() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let edit = |lat, model: &str| FullExif {
            gps_lat: Some(lat),
            gps_lng: Some(2.5),
            orientation: Some(1),
            camera: CameraExif {
                camera_model: Some(model.into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original");
        // The second one is progressive, and too large for ExifTool to read it in one piece.
        for (photo, complete) in [
            &include_bytes!("../../tests/fixtures/sample.jpg")[..],
            include_bytes!("../../tests/progressive.jpg"),
        ]
        .into_iter()
        .enumerate()
        {
            let bare = complete.strip_suffix(&[0xFF, 0xD9]).unwrap();
            let shown = pixels(complete);
            let trailers = [
                &b"1700000000000"[..],
                b"\xFF\xD9 inside",
                TINY_JPEG,
                complete,
            ];
            for (i, value) in trailers.into_iter().enumerate() {
                let trailer = samsung_trailer(value);
                std::fs::write(&path, [bare, &trailer].concat()).unwrap();
                let content = content_hash(&path);
                // The image data, to the end of the file: ExifTool only touches what precedes it.
                let scan = bare.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
                let kept = [&bare[scan..], &trailer].concat();

                for target in [
                    edit(48.5, "SM-1"),
                    edit(-10.25, "SM-22"),
                    FullExif::default(),
                ] {
                    let what = format!("photo {photo}, trailer {i}, {target:?}");
                    let written = write_target(&path, &target).unwrap();
                    assert_same(&written.exif, &target, &what);
                    let bytes = std::fs::read(&path).unwrap();
                    assert!(bytes.ends_with(&kept), "{what}");
                    assert!(!bytes[..bytes.len() - kept.len()].ends_with(&kept[..64]));
                    // ImageMagick reads on into an image in the trailer, edited or not.
                    let marked = dir.path().join("marked");
                    std::fs::write(&marked, &bytes).unwrap();
                    assert!(jpeg::add_end_marker(&marked).unwrap());
                    assert!(pixels(&std::fs::read(&marked).unwrap()) == shown, "{what}");
                    std::fs::remove_file(&marked).unwrap();
                    assert!(i > 1 || pixels(&bytes) == shown, "{what}");
                    assert_eq!(content_hash(&path), content, "{what}");
                    assert_eq!(jpeg::is_incomplete(&path).unwrap(), Some(false));
                    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
                }
            }

            // A file really cut gains no ending.
            let cut = [&bare[..bare.len() - 20], &samsung_trailer(b"x")[..30]].concat();
            std::fs::write(&path, &cut).unwrap();
            let _ = write_target(&path, &edit(48.5, "SM-1"));
            assert_eq!(jpeg::is_incomplete(&path).unwrap(), Some(true));
        }
    }

    #[test]
    fn a_date_edit_leaves_no_stale_copy() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(
            dir.path(),
            "a.jpg",
            TINY_JPEG,
            &[
                "-EXIF:DateTimeOriginal=2024:10:14 22:49:36",
                "-XMP-xmp:CreateDate=2024:10:14 22:49:36",
                "-XMP-photoshop:DateCreated=2024:10:14 22:49:36",
                "-XMP-exif:DateTimeOriginal=2024:10:14 22:49:36",
                "-XMP-exif:DateTimeDigitized=2024:10:14 22:49:36",
                "-XMP-tiff:DateTime=2024:10:14 22:49:36",
                "-IPTC:DateCreated=2024:10:14",
                "-IPTC:TimeCreated=22:49:36",
                "-IPTC:DigitalCreationDate=2024:10:14",
                "-IPTC:DigitalCreationTime=22:49:36",
            ],
        );
        let target = FullExif {
            captured_at: at("2026-09-17 21:08:00"),
            ..Default::default()
        };
        write_target(&path, &target).unwrap();

        let dates = Command::new("exiftool")
            .args(["-a", "-s3", "-time:all", "-x", "System:all"])
            .arg(&path)
            .output()
            .unwrap();
        let dates = String::from_utf8(dates.stdout).unwrap();
        assert!(
            !dates.contains("2024") && !dates.contains("22:49:36"),
            "{dates}"
        );
        assert!(dates.contains("2026:09:17 21:08:00"), "{dates}");
    }

    /// Viewers ignore EXIF `Orientation` in a HEIF, so the read does too (37 §2).
    #[test]
    fn a_heif_orientation_is_its_containers() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let exif_only = fixture(dir.path(), "exif.heic", PLAIN_HEIC, &["-Orientation#=6"]);
        assert_eq!(read(&exif_only).unwrap().exif.orientation, None);
        let imageio = fixture(
            dir.path(),
            "imageio.heic",
            APPLE6_HEIC,
            &["-Orientation#=1"],
        );
        assert_eq!(read(&imageio).unwrap().exif.orientation, Some(6));
    }

    /// A newline in a value must not reach exiftool as a separate argument.
    #[test]
    fn a_value_cannot_inject_arguments() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "a.jpg", TINY_JPEG, &[]);
        let target = FullExif {
            camera: CameraExif {
                camera_model: Some("EOS\n-Make=Evil".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        write_target(&path, &target).unwrap();
        let camera = read(&path).unwrap().exif.camera;
        assert_eq!(camera.camera_model.as_deref(), Some("EOS -Make=Evil"));
        assert_eq!(camera.camera_brand, None);
    }

    /// A target that drops the accuracy removes a stale one without touching the location, and a
    /// location-less target keeps it (feature 36 §3).
    #[test]
    fn gps_accuracy_is_its_own_tag() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "a.jpg", TINY_JPEG, &[]);
        let located = FullExif {
            gps_lat: Some(48.858222),
            gps_lng: Some(2.2945),
            gps_accuracy_m: Some(40.0),
            ..Default::default()
        };
        write_target(&path, &located).unwrap();
        write_target(
            &path,
            &FullExif {
                gps_accuracy_m: None,
                ..located.clone()
            },
        )
        .unwrap();
        let read_back = read(&path).unwrap().exif;
        assert_eq!(read_back.gps_accuracy_m, None);
        assert!(read_back.gps_lat.is_some());

        let bare = FullExif {
            gps_accuracy_m: Some(40.0),
            ..Default::default()
        };
        write_target(&path, &bare).unwrap();
        assert_same(&read(&path).unwrap().exif, &bare, "accuracy only");
    }

    #[test]
    fn a_file_without_metadata_reads_empty() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "note.txt", b"not an image at all\n", &[]);
        assert_eq!(read(&path).unwrap().exif, FullExif::default());
    }

    #[test]
    fn an_empty_download_is_an_io_fault_not_a_format_verdict() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "truncated.jpg", b"", &[]);
        let err = read(&path).expect_err("an empty file cannot be read");
        assert!(err.is_retriable(), "{err} must be retriable");
        assert_eq!(err.exif_verdict(), None);
    }

    /// A write ExifTool refuses is a write failure on the first attempt, never a silent success that
    /// the backend would record as `synced`; the file is left as it was.
    #[test]
    fn a_refused_write_is_a_write_failure() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let corrupt = &TINY_JPEG[..60];
        let path = fixture(dir.path(), "original", corrupt, &[]);
        assert_eq!(read(&path).unwrap().exif, FullExif::default());
        let target = FullExif {
            orientation: Some(6),
            ..Default::default()
        };
        let missed = (0..200)
            .filter(|_| !matches!(write_target(&path, &target), Err(WorkerError::Exif(_))))
            .count();
        assert_eq!(missed, 0, "of 200 refused writes");
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
    }

    /// ExifTool reports success when it drops a value; the previous one stays in the file.
    #[test]
    fn a_value_the_file_cannot_hold_is_a_write_failure() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "a.jpg", TINY_JPEG, &["-ISO=100"]);
        let target = FullExif {
            camera: CameraExif {
                iso_speed: Some(102_400),
                ..Default::default()
            },
            ..Default::default()
        };
        let err = write_target(&path, &target).unwrap_err();
        assert!(
            matches!(&err, WorkerError::Exif(m) if m.ends_with("iso_speed")),
            "{err}"
        );
    }

    #[test]
    fn a_removed_value_still_in_the_file_is_a_write_failure() {
        let written = FullExif {
            orientation: Some(6),
            gps_alt: Some(12),
            ..Default::default()
        };
        let target = FullExif {
            orientation: Some(6),
            ..Default::default()
        };
        let err = check_written(&target, &written).unwrap_err();
        assert!(
            matches!(&err, WorkerError::Exif(m) if m.ends_with("the removed gps_alt")),
            "{err}"
        );
        check_written(&target, &target).unwrap();
    }

    /// The check on the written file must not refuse what the tags merely round.
    #[test]
    fn rounding_is_not_a_write_failure() {
        if !exiftool_available() {
            eprintln!("exiftool not found; skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "a.jpg", TINY_JPEG, &[]);
        let exposures = [
            (1, 3),
            (3, 10),
            (10, 13),
            (2, 7),
            (2, 9),
            (10, 36),
            (10, 25),
            (1, 16000),
            (0, 1),
            (30, 1),
            (3600, 1),
            (13, 10),
            (100, 6000),
            (1, 1_000_000),
        ];
        for (i, (num, den)) in exposures.into_iter().enumerate() {
            let v = i as f64 * 1.2345678;
            let target = FullExif {
                captured_at: at("2024-06-01 12:00:00")
                    .map(|t| t + chrono::Duration::milliseconds(123)),
                gps_lat: Some(-89.0 + 11.0 * v),
                gps_lng: Some(179.99999 - 20.0 * v),
                gps_alt: Some(i as i32 * 700 - 400),
                gps_accuracy_m: Some(v * 1000.0),
                orientation: Some(i as i16 % 8 + 1),
                camera: CameraExif {
                    camera_brand: Some(" Müller\t写真 🙂 ".into()),
                    camera_model: Some(" ".into()),
                    focal_length_mm: Some(v * 30.0),
                    f_number: Some(v),
                    iso_speed: Some(i as i32 * 5000),
                    exposure_time_num: Some(num),
                    exposure_time_den: Some(den),
                    ..Default::default()
                },
            };
            write_target(&path, &target).unwrap_or_else(|e| panic!("{target:?}: {e}"));
        }
    }
}
