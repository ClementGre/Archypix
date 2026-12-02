//! The process-wide reverse geocoder (feature 40 §4.2): the GeoNames gazetteer, downloaded into
//! `ml_models_dir` and loaded on first use. Static reference data, like `thresholds::get()`.

use crate::domain::geo::Gazetteer;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// A failed load is retried after this long.
const RETRY: Duration = Duration::from_secs(300);

enum Slot {
    Empty,
    Loaded(Arc<Gazetteer>),
    Failed(Instant),
}

struct Geocoder {
    dir: Option<PathBuf>,
    slot: Mutex<Slot>,
}

static GEO: OnceLock<Geocoder> = OnceLock::new();

/// Load the gazetteer from `dir` on first use (startup).
pub fn configure(dir: PathBuf) {
    let _ = GEO.set(Geocoder {
        dir: Some(dir),
        slot: Mutex::new(Slot::Empty),
    });
}

/// Use `g` (tests); the first install wins.
pub fn install(g: Gazetteer) {
    let _ = GEO.set(Geocoder {
        dir: None,
        slot: Mutex::new(Slot::Loaded(Arc::new(g))),
    });
}

/// The gazetteer, or `None` when it is not configured or cannot be loaded (logged).
pub async fn gazetteer() -> Option<Arc<Gazetteer>> {
    let geo = GEO.get()?;
    let mut slot = geo.slot.lock().await;
    match &*slot {
        Slot::Loaded(g) => return Some(g.clone()),
        Slot::Failed(at) if at.elapsed() < RETRY => return None,
        _ => {}
    }
    let dir = geo.dir.clone()?;
    match load(dir).await {
        Ok(g) => {
            tracing::info!(cities = g.len(), "gazetteer loaded");
            let g = Arc::new(g);
            *slot = Slot::Loaded(g.clone());
            Some(g)
        }
        Err(e) => {
            tracing::warn!(error = %e, "gazetteer unavailable");
            *slot = Slot::Failed(Instant::now());
            None
        }
    }
}

async fn load(dir: PathBuf) -> Result<Gazetteer, String> {
    use archypix_ml::registry::{
        GEONAMES_ADMIN1, GEONAMES_ADMIN2, GEONAMES_CITIES, GEONAMES_COUNTRIES,
    };
    #[cfg(feature = "onnx")]
    archypix_ml::registry::ensure_files(&dir, archypix_ml::registry::GEONAMES_FILES)
        .await
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        use std::io::BufReader;
        let s = |e: &dyn std::fmt::Display| e.to_string();
        let open = |f: archypix_ml::registry::ModelFile| {
            std::fs::File::open(f.path(&dir))
                .map(BufReader::new)
                .map_err(|e| s(&e))
        };
        let mut zip = zip::ZipArchive::new(open(GEONAMES_CITIES)?).map_err(|e| s(&e))?;
        let cities = BufReader::new(zip.by_name("cities500.txt").map_err(|e| s(&e))?);
        Gazetteer::parse(
            cities,
            open(GEONAMES_ADMIN1)?,
            open(GEONAMES_ADMIN2)?,
            open(GEONAMES_COUNTRIES)?,
        )
        .map_err(|e| s(&e))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    /// The pinned files under `ML_MODELS_DIR` (downloaded when missing): real reverse geocoding.
    #[tokio::test]
    #[ignore]
    async fn real_gazetteer() {
        let dir = std::env::var("ML_MODELS_DIR").expect("ML_MODELS_DIR");
        let g = super::load(dir.into()).await.unwrap();
        assert!(g.len() > 200_000);
        let p = g.place((45.7578, 4.8320)).unwrap();
        assert_eq!((p.city.as_str(), p.country.as_str()), ("Lyon", "France"));
        let p = g.place((41.9028, 12.4964)).unwrap();
        assert_eq!(
            (p.city.as_str(), p.region.as_deref()),
            ("Rome", Some("Lazio"))
        );
    }
}
