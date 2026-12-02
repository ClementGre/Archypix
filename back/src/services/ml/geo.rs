//! The process-wide reverse geocoder (feature 40 §4.2): the GeoNames gazetteer, downloaded once into
//! `ml_models_dir` and loaded in the background. Static reference data, like `thresholds::get()`.

use crate::domain::geo::Gazetteer;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A failed load is retried after this long.
const RETRY: Duration = Duration::from_secs(300);
/// Download and parse, all files together.
const TIMEOUT: Duration = Duration::from_secs(600);

enum Slot {
    Loading,
    Loaded(Arc<Gazetteer>),
    Failed(Instant),
}

struct Geocoder {
    dir: Option<PathBuf>,
    slot: Mutex<Slot>,
}

static GEO: OnceLock<Geocoder> = OnceLock::new();

/// Start loading the gazetteer from `dir` (startup, inside the runtime).
pub fn configure(dir: PathBuf) {
    if GEO
        .set(Geocoder {
            dir: Some(dir),
            slot: Mutex::new(Slot::Loading),
        })
        .is_ok()
    {
        spawn_load();
    }
}

/// Use `g` (tests); the first install wins.
pub fn install(g: Gazetteer) {
    let _ = GEO.set(Geocoder {
        dir: None,
        slot: Mutex::new(Slot::Loaded(Arc::new(g))),
    });
}

fn spawn_load() {
    tokio::spawn(async {
        let geo = GEO.get().expect("configured");
        let Some(dir) = geo.dir.clone() else { return };
        let loaded = tokio::time::timeout(TIMEOUT, load(dir))
            .await
            .unwrap_or_else(|_| Err("timed out".into()));
        let mut slot = geo.slot.lock().expect("gazetteer lock");
        *slot = match loaded {
            Ok(g) => {
                tracing::info!(cities = g.len(), "gazetteer loaded");
                Slot::Loaded(Arc::new(g))
            }
            Err(e) => {
                tracing::warn!(error = %e, "gazetteer unavailable");
                Slot::Failed(Instant::now())
            }
        };
    });
}

/// The gazetteer, or `None` while it loads, when it cannot be loaded (retried in the background
/// after a while), or when none is configured.
pub fn gazetteer() -> Option<Arc<Gazetteer>> {
    let geo = GEO.get()?;
    let mut slot = geo.slot.lock().expect("gazetteer lock");
    match &*slot {
        Slot::Loaded(g) => Some(g.clone()),
        Slot::Failed(at) if at.elapsed() >= RETRY => {
            *slot = Slot::Loading;
            spawn_load();
            None
        }
        _ => None,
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
        let zip = zip::ZipArchive::new(open(GEONAMES_CITIES)?).map_err(|e| s(&e));
        // A truncated or corrupt download is fetched again on the next attempt.
        let mut zip = zip.inspect_err(|_| {
            let _ = std::fs::remove_file(GEONAMES_CITIES.path(&dir));
        })?;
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
