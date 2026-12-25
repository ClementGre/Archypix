//! The `render` child process, end to end against the installed ImageMagick.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

const VARIANTS: [&str; 3] = ["small.webp", "medium.webp", "large.webp"];

fn render(content: &[u8]) -> (TempDir, Output) {
    let dir = tempfile::tempdir().unwrap();
    // The name the worker gives a download: it carries no hint of the format.
    let src = dir.path().join("original");
    std::fs::write(&src, content).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_archypix-worker"))
        .arg("render")
        .args([&src, dir.path()])
        .output()
        .unwrap();
    (dir, out)
}

fn assert_refused(name: &str, content: &[u8]) {
    let (dir, out) = render(content);
    assert!(!out.status.success(), "{name} was rendered");
    assert!(out.status.code().is_some(), "{name} crashed the renderer");
    assert!(out.stdout.is_empty(), "{name}");
    let left = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(left, 1, "{name} produced a file");
}

fn worker(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

#[test]
fn every_supported_format_renders() {
    let mut samples: Vec<_> = std::fs::read_dir(worker("tests/fixtures"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    samples.push(worker("src/imaging/metadata/testdata/plain.heic"));
    assert_eq!(samples.len(), 11);

    for sample in samples {
        let (dir, out) = render(&std::fs::read(&sample).unwrap());
        let name = sample.display();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}: {stderr}");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        if sample.extension().unwrap() != "heic" {
            assert_eq!((&json["width"], &json["height"]), (&32.into(), &24.into()));
        }
        assert!(json["blurhash"].is_string(), "{name}: {json}");
        for variant in VARIANTS {
            let webp = std::fs::read(dir.path().join(variant)).unwrap();
            assert_eq!(&webp[8..12], b"WEBP", "{name} {variant}");
        }
    }
}

#[test]
fn anything_but_a_supported_raster_is_refused() {
    let png = std::fs::read(worker("tests/fixtures/sample.png")).unwrap();
    for (name, content) in [
        ("empty", &b""[..]),
        ("text", b"plain text"),
        (
            "svg",
            b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>",
        ),
        (
            "mvg",
            b"push graphic-context\nviewbox 0 0 9 9\npop graphic-context\n",
        ),
        ("postscript", b"%!PS-Adobe-3.0\nshowpage\n"),
        ("pdf", b"%PDF-1.4\n"),
        ("indirect read", b"@sample"),
        ("truncated png", &png[..40]),
        (
            "jpeg magic, other content",
            b"\xff\xd8\xff\xe0<svg width='9' height='9'/>",
        ),
        (
            "heif magic, other content",
            b"\0\0\0\x14ftypheic\0\0\0\0mif1<svg/>",
        ),
    ] {
        assert_refused(name, content);
    }
}

#[test]
fn oversized_dimensions_are_refused_from_the_header() {
    assert_refused("too many pixels", b"P6\n60000 60000\n255\n");
    assert_refused("too wide", b"P6\n70000 10\n255\n");
}
