mod auth;
mod backend;
mod config;
mod error;
mod imaging;
mod jobs;
mod observability;
mod peer;
mod tool;

use archypix_common::job::JobType;
use backend::BackendClient;
use config::Config;
use imaging::resize::{RENDER_COMMAND, render_main};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tracing::{info, warn};

fn main() -> anyhow::Result<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == RENDER_COMMAND) {
        return Ok(render_main(args));
    }
    // Load .env before reading config so OTEL_EXPORTER_OTLP_ENDPOINT is available.
    dotenvy::dotenv().ok();
    let config = Config::from_env()?;
    // SAFETY: no other thread has started yet.
    unsafe { config::forget_secrets() };
    serve(config)?;
    Ok(ExitCode::SUCCESS)
}

#[tokio::main]
async fn serve(config: Config) -> anyhow::Result<()> {
    let _guard = observability::init("archypix-worker", config.worker_id.clone());

    info!("Starting Archypix Worker...");

    info!("Worker ID:         {}", config.worker_id);
    info!(
        "Backends:          {}",
        config
            .backends
            .iter()
            .map(|b| b.back_domain.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    info!("Poll interval:     {}ms", config.poll_interval_ms);
    info!("Max concurrent:    {}", config.max_concurrent_jobs);
    info!("Job types:         {:?}", config.job_types);
    info!("Max concurrent ML: {}", config.max_concurrent_ml_jobs);
    if imaging::video::tools_available() {
        info!("ffmpeg/ffprobe:    available");
    } else {
        warn!(
            "ffmpeg/ffprobe not found on PATH — video metadata extraction and thumbnails will be \
             skipped (install ffmpeg or rebuild the worker image)"
        );
    }
    if imaging::metadata::exiftool_available() {
        info!("exiftool:          available");
    } else {
        warn!(
            "exiftool not found on PATH — image metadata reads and writes will be retried until \
             exiftool is installed"
        );
    }

    // One semaphore shared across all backend loops — total concurrency is bounded globally.
    let sem = Arc::new(Semaphore::new(config.max_concurrent_jobs));
    // Loaded in the background (first start downloads the models); ml_analyze waits for it.
    let ml = Arc::new(jobs::Ml::new(config.max_concurrent_ml_jobs));
    let wants_ml = config.job_types.is_empty() || config.job_types.contains(&JobType::MlAnalyze);
    if config.ml_enabled && wants_ml {
        tokio::spawn(load_ml(config.ml_models_dir.clone(), ml.clone()));
    } else {
        info!("ML:                disabled");
    }
    let config = Arc::new(config);

    // Health check HTTP server (minimal, just for orchestration probes).
    let health_addr = config.listen_addr.clone();
    let health_ml = ml.clone();
    tokio::spawn(async move {
        run_health_server(&health_addr, health_ml).await;
    });

    // Spawn one job-loop task per backend.  All loops compete for slots on the shared semaphore,
    // which gives natural fair-share allocation: a backend with many pending jobs saturates its
    // share of slots; a quiet backend yields its share without any explicit scheduler.
    let mut handles = Vec::with_capacity(config.backends.len());
    for backend_cfg in &config.backends {
        let client = Arc::new(BackendClient::new(&config, backend_cfg));
        let config_clone = config.clone();
        let sem_clone = sem.clone();
        handles.push(tokio::spawn(jobs::run_job_loop(
            config_clone,
            client,
            sem_clone,
            ml.clone(),
        )));
    }

    // All loops run forever; join keeps main alive and surfaces panics.
    futures_util::future::join_all(handles).await;

    Ok(())
}

#[cfg(feature = "onnx")]
async fn load_ml(dir: PathBuf, ml: Arc<jobs::Ml>) {
    use archypix_ml::{MlError, onnx, registry};
    let loaded = async {
        registry::ensure_files(&dir, registry::VISION_FILES).await?;
        tokio::task::spawn_blocking(move || onnx::load_vision(&dir))
            .await
            .map_err(|e| MlError::Model(e.to_string()))?
    }
    .await;
    match loaded {
        Ok(engines) => {
            ml.set_engines(engines);
            info!("ML engines loaded (model set {})", archypix_ml::MODEL_SET);
        }
        Err(e) => warn!(error = %e, "ML engines failed to load — ml_analyze will not be claimed"),
    }
}

#[cfg(not(feature = "onnx"))]
async fn load_ml(_: PathBuf, _: Arc<jobs::Ml>) {
    warn!("built without the `onnx` feature — ml_analyze will not be claimed");
}

async fn run_health_server(addr: &str, ml: Arc<jobs::Ml>) {
    use axum::{Json, Router, routing::get};

    let app = Router::new().route(
        "/health",
        get(move || async move {
            Json(serde_json::json!({
                "status": "healthy",
                "service": "archypix-worker",
                "ml": ml.available(),
            }))
        }),
    );

    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(addr, error = ?e, "health server failed to bind");
            return;
        }
    };
    info!("Health server listening on {}", addr);
    if let Err(e) = axum::serve(listener, app).await {
        tracing::warn!(error = ?e, "health server error");
    }
}
