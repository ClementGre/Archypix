//! The pinned model files of [`crate::MODEL_SET`] (§4.1), and their checksum-verified download.

use crate::MODEL_SET;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    /// File name under `<dir>/<MODEL_SET>/`.
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

impl ModelFile {
    pub fn path(&self, dir: &Path) -> PathBuf {
        dir.join(MODEL_SET).join(self.name)
    }

    /// Whether the file at [`Self::path`] has the pinned size and sha256.
    pub fn is_valid(&self, dir: &Path) -> std::io::Result<bool> {
        let path = self.path(dir);
        match std::fs::metadata(&path) {
            Ok(m) if m.len() == self.size => Ok(sha256_file(&path)? == self.sha256),
            Ok(_) => Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

// One pinned revision for the three SigLIP 2 files.
macro_rules! siglip2 {
    ($path:literal) => {
        concat!(
            "https://huggingface.co/onnx-community/siglip2-base-patch16-256-ONNX/resolve/d1114256522a37ffa257a0a58017348ab0058db2",
            $path
        )
    };
}

pub const SIGLIP2_VISION: ModelFile = ModelFile {
    name: "siglip2_vision.onnx",
    url: siglip2!("/onnx/vision_model.onnx"),
    sha256: "f5cb16728a704703f05516ded628397e11dbca4de2eb5db04b0c0bcee988aa7a",
    size: 371_992_072,
};
pub const SIGLIP2_TEXT: ModelFile = ModelFile {
    name: "siglip2_text.onnx",
    url: siglip2!("/onnx/text_model.onnx"),
    sha256: "d3de4a6bbbfcb429b6615ac496790353cf4a4fc0f19fbbe7179e523ae60daaef",
    size: 1_129_469_657,
};
pub const SIGLIP2_TOKENIZER: ModelFile = ModelFile {
    name: "siglip2_tokenizer.json",
    url: siglip2!("/tokenizer.json"),
    sha256: "cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322",
    size: 34_363_039,
};
pub const YUNET: ModelFile = ModelFile {
    name: "face_detection_yunet_2023mar.onnx",
    url: "https://huggingface.co/opencv/face_detection_yunet/resolve/3cc26e7f1014a5ee5d74a42acee58bafc9d0a310/face_detection_yunet_2023mar.onnx",
    sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    size: 232_589,
};
pub const AURAFACE: ModelFile = ModelFile {
    name: "auraface_v1_glintr100.onnx",
    url: "https://huggingface.co/fal/AuraFace-v1/resolve/af6d057c9b0ec4071d4c49c80e3539258798b609/glintr100.onnx",
    sha256: "a7933ea5330113b01c9b60351d8f4c33003f145d8470ac5f0e52ee2effe25c60",
    size: 260_694_151,
};

// GeoNames has no versioned dumps: pinned Wayback Machine snapshots (CC-BY 4.0, feature 40 §4.2).
macro_rules! geonames {
    ($ts:literal, $file:literal) => {
        concat!(
            "https://web.archive.org/web/",
            $ts,
            "id_/https://download.geonames.org/export/dump/",
            $file
        )
    };
}

pub const GEONAMES_CITIES: ModelFile = ModelFile {
    name: "geonames_cities500.zip",
    url: geonames!("20260128045545", "cities500.zip"),
    sha256: "fd2dfe6734a3a4d120034af2dd301cb3bf2068c5c25605a44de418a0fcd241bc",
    size: 12_733_504,
};
pub const GEONAMES_ADMIN1: ModelFile = ModelFile {
    name: "geonames_admin1CodesASCII.txt",
    url: geonames!("20251219130027", "admin1CodesASCII.txt"),
    sha256: "4e098d3a60902ca053f9f031c0cc455dbd8fd29e5036372ee40ad089f64eb38d",
    size: 145_927,
};
pub const GEONAMES_ADMIN2: ModelFile = ModelFile {
    name: "geonames_admin2Codes.txt",
    url: geonames!("20251113003130", "admin2Codes.txt"),
    sha256: "6a8106b74720455957c67031e335c75a0ee22fbb0e2667cb06f2c1c50944a09c",
    size: 2_370_431,
};
pub const GEONAMES_COUNTRIES: ModelFile = ModelFile {
    name: "geonames_countryInfo.txt",
    url: "https://web.archive.org/web/20260105172951id_/http://download.geonames.org/export/dump/countryInfo.txt",
    sha256: "486ca2fb0f38f58d857013493e03b79f7db912167303587198d70132726c1eb4",
    size: 31_668,
};

/// The offline reverse geocoder's gazetteer (the backend, timeline models and `place_*` fields).
pub const GEONAMES_FILES: &[ModelFile] = &[
    GEONAMES_CITIES,
    GEONAMES_ADMIN1,
    GEONAMES_ADMIN2,
    GEONAMES_COUNTRIES,
];

/// What the worker needs (`analyse`).
pub const VISION_FILES: &[ModelFile] = &[SIGLIP2_VISION, YUNET, AURAFACE];
/// What the backend needs (the text encoder).
pub const TEXT_FILES: &[ModelFile] = &[SIGLIP2_TEXT, SIGLIP2_TOKENIZER];

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Make every file of `files` present and valid under `dir`, downloading what is missing or wrong.
/// Each download is hashed as it streams and renamed into place only once it verifies.
#[cfg(feature = "onnx")]
pub async fn ensure_files(dir: &Path, files: &[ModelFile]) -> crate::Result<()> {
    use crate::MlError;
    use futures_util::StreamExt;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    // No total timeout (1 GB files), but a stalled connect or read fails the download.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| MlError::Download(e.to_string()))?;
    for file in files {
        let (dir2, f) = (dir.to_path_buf(), *file);
        let valid = tokio::task::spawn_blocking(move || f.is_valid(&dir2))
            .await
            .map_err(|e| MlError::Download(e.to_string()))??;
        if valid {
            continue;
        }
        let path = file.path(dir);
        let parent = path.parent().expect("model path has a parent");
        tokio::fs::create_dir_all(parent).await?;
        tracing::info!(file = file.name, size = file.size, "downloading model file");
        let resp = client
            .get(file.url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| MlError::Download(format!("{}: {e}", file.name)))?;
        // A unique part file: several processes may share the models volume.
        let part = tempfile::Builder::new()
            .prefix(file.name)
            .suffix(".part")
            .tempfile_in(parent)?;
        let mut out = tokio::fs::File::from_std(part.reopen()?);
        let mut hasher = Sha256::new();
        let mut len = 0u64;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| MlError::Download(format!("{}: {e}", file.name)))?;
            hasher.update(&chunk);
            len += chunk.len() as u64;
            out.write_all(&chunk).await?;
        }
        out.flush().await?;
        drop(out);
        let sha = hex(&hasher.finalize());
        if len != file.size || sha != file.sha256 {
            return Err(MlError::Download(format!(
                "{}: got {len} bytes / sha256 {sha}, expected {} / {}",
                file.name, file.size, file.sha256
            )));
        }
        #[cfg(unix)]
        {
            // Readable by the other services sharing the volume (tempfile creates 0600).
            use std::os::unix::fs::PermissionsExt;
            part.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
        part.persist(&path).map_err(|e| e.error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validity_checks_size_and_hash() {
        let dir = std::env::temp_dir().join(format!("archypix-ml-{}", std::process::id()));
        let body = b"hello";
        let file = ModelFile {
            name: "t.bin",
            url: "",
            sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
            size: 5,
        };
        assert!(!file.is_valid(&dir).unwrap());
        std::fs::create_dir_all(file.path(&dir).parent().unwrap()).unwrap();
        std::fs::write(file.path(&dir), body).unwrap();
        assert!(file.is_valid(&dir).unwrap());
        std::fs::write(file.path(&dir), b"hellO").unwrap();
        assert!(!file.is_valid(&dir).unwrap());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn urls_are_pinned_to_a_revision() {
        for f in VISION_FILES.iter().chain(TEXT_FILES) {
            assert!(
                f.url.contains("/resolve/") && !f.url.contains("/resolve/main/"),
                "{f:?}"
            );
            assert_eq!(f.sha256.len(), 64);
        }
        for f in GEONAMES_FILES {
            assert!(f.url.contains("id_/"), "a raw snapshot: {f:?}");
            assert_eq!(f.sha256.len(), 64);
        }
    }
}
