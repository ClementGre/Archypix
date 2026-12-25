//! The backend text encoder (feature 40 §13.1): the SigLIP 2 text tower, loaded on first use and
//! unloaded when idle, behind a prompt-embedding cache in `ml_text_embeddings`.

use crate::infra::settings::keys;
use crate::repository::ml::MlRepository;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use archypix_ml::{MODEL_SET, TextEmbedder};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Loader = dyn Fn() -> archypix_ml::Result<Arc<dyn TextEmbedder>> + Send + Sync;

pub struct TextEncoder {
    loader: Box<Loader>,
    enabled: Box<dyn Fn() -> bool + Send + Sync>,
    loaded: Mutex<Option<(Arc<dyn TextEmbedder>, Instant)>>,
}

impl TextEncoder {
    pub fn new(loader: Box<Loader>) -> Self {
        Self {
            loader,
            enabled: Box::new(|| true),
            loaded: Mutex::new(None),
        }
    }

    /// Answer from the cache alone while `ml_enabled` is off: the model is neither downloaded nor loaded.
    pub fn when_ml_enabled(self, settings: Arc<Settings>) -> Self {
        let enabled = Box::new(move || settings.get(keys::ML_ENABLED));
        Self { enabled, ..self }
    }

    /// Deterministic hash-derived vectors, for tests.
    pub fn stub() -> Self {
        Self::new(Box::new(|| {
            Ok(Arc::new(archypix_ml::stub::StubTextEmbedder))
        }))
    }

    /// The real tower from `dir`, downloaded there on first use.
    #[cfg(feature = "onnx")]
    pub fn onnx(dir: std::path::PathBuf) -> Self {
        use archypix_ml::{onnx, registry};
        Self::new(Box::new(move || {
            tokio::runtime::Handle::current()
                .block_on(registry::ensure_files(&dir, registry::TEXT_FILES))?;
            Ok(Arc::new(onnx::SiglipText::load(&dir)?))
        }))
    }

    fn engine(&self) -> archypix_ml::Result<Arc<dyn TextEmbedder>> {
        let mut slot = self.loaded.lock().expect("text encoder lock");
        let engine = match slot.take() {
            Some((e, _)) => e,
            None => {
                tracing::info!("loading the text encoder");
                (self.loader)()?
            }
        };
        *slot = Some((engine.clone(), Instant::now()));
        Ok(engine)
    }

    /// Drop the tower after `idle` without use (`ml_text_idle_unload_secs`). Skips while it loads.
    pub fn unload_if_idle(&self, idle: Duration) {
        let Ok(mut slot) = self.loaded.try_lock() else {
            return;
        };
        if slot.as_ref().is_some_and(|(_, at)| at.elapsed() >= idle) {
            tracing::info!("unloading the idle text encoder");
            *slot = None;
        }
    }

    /// Embeddings of `texts`, from the cache or computed and cached (§7.2). An encoder failure
    /// leaves the misses out (logged): the caller sees them in [`Embedded::missing`].
    pub async fn embed_cached(
        self: &Arc<Self>,
        db: &PgPool,
        texts: &[String],
    ) -> Result<Embedded, AppError> {
        let mut vectors = MlRepository::text_embeddings(db, MODEL_SET, texts).await?;
        let mut missing: Vec<String> = texts
            .iter()
            .filter(|t| !vectors.contains_key(*t))
            .cloned()
            .collect();
        missing.sort();
        missing.dedup();
        if missing.is_empty() || !(self.enabled)() {
            return Ok(Embedded { vectors, missing });
        }
        let this = self.clone();
        let todo = missing.clone();
        let computed = tokio::task::spawn_blocking(move || {
            let engine = this.engine()?;
            todo.into_iter()
                .map(|t| engine.embed(&t).map(|v| (t, v)))
                .collect::<archypix_ml::Result<Vec<_>>>()
        })
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()));
        match computed {
            Ok(Ok(computed)) => {
                MlRepository::insert_text_embeddings(db, MODEL_SET, &computed).await?;
                vectors.extend(computed);
                missing.clear();
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, misses = missing.len(), "text encoder unavailable")
            }
            Err(e) => return Err(e),
        }
        Ok(Embedded { vectors, missing })
    }

    /// Embeddings of all `texts`, or `503` when the encoder cannot (a rule save §11, a search §13.2).
    pub async fn embed_all(
        self: &Arc<Self>,
        db: &PgPool,
        texts: &[String],
    ) -> Result<HashMap<String, Vec<f32>>, AppError> {
        if texts.is_empty() {
            return Ok(HashMap::new());
        }
        let embedded = self.embed_cached(db, texts).await?;
        if !embedded.missing.is_empty() {
            return Err(AppError::ServiceUnavailable(
                "the text encoder is unavailable or image recognition is off: prompts cannot be embedded".into(),
            ));
        }
        Ok(embedded.vectors)
    }
}

/// Text embeddings found or computed, and the texts that could not be embedded.
#[derive(Debug, Default)]
pub struct Embedded {
    pub vectors: HashMap<String, Vec<f32>>,
    pub missing: Vec<String>,
}
