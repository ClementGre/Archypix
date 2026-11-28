pub mod edit_picture;
pub mod ml;
pub mod thumbnail;

use crate::backend::BackendClient;
use crate::config::Config;
use crate::error::WorkerError;
use crate::observability;
use archypix_common::job::{JobConfig, JobType};
use archypix_common::transfer::{ClaimJobResponse, JobOutcome, JobProduct, PictureWork};
use archypix_ml::Engines;
use opentelemetry::trace::TraceContextExt;
use std::sync::{Arc, OnceLock};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Duration, sleep};
use tracing::Instrument;
use tracing::{error, info, warn};
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// The worker's ML capability: engines once loaded (never, if loading failed), and the
/// `MAX_CONCURRENT_ML_JOBS` slots `ml_analyze` jobs run in, within the global job slots.
pub struct Ml {
    engines: OnceLock<Arc<Engines>>,
    slots: Arc<Semaphore>,
}

impl Ml {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            engines: OnceLock::new(),
            slots: Arc::new(Semaphore::new(max_concurrent)),
        }
    }

    #[cfg_attr(not(feature = "onnx"), allow(dead_code))]
    pub fn set_engines(&self, engines: Engines) {
        let _ = self.engines.set(Arc::new(engines));
    }

    /// Reported as `ml` on `/health`.
    pub fn available(&self) -> bool {
        self.engines.get().is_some()
    }

    fn claimable(&self) -> bool {
        self.available() && self.slots.available_permits() > 0
    }

    async fn slot(&self) -> OwnedSemaphorePermit {
        self.slots
            .clone()
            .acquire_owned()
            .await
            .expect("semaphore closed")
    }
}

/// The types to claim this round: the configured ones (empty = all), minus `ml_analyze` while ML
/// is unavailable or its slots are full. Empty means "claim nothing", never "claim anything".
fn claim_types(configured: &[JobType], ml_claimable: bool) -> Vec<JobType> {
    let base = if configured.is_empty() {
        &JobType::ALL[..]
    } else {
        configured
    };
    base.iter()
        .filter(|t| ml_claimable || **t != JobType::MlAnalyze)
        .cloned()
        .collect()
}

/// Poll one backend for jobs, competing with other backend loops for slots on the shared semaphore.
///
/// When a job is claimed the loop immediately tries for another (no sleep), so burst workloads
/// fill the slot pool as fast as the backend can issue claims.  When idle the loop backs off to
/// `poll_interval_ms`.  On error it backs off to `5 × poll_interval_ms`.
pub async fn run_job_loop(
    config: Arc<Config>,
    client: Arc<BackendClient>,
    sem: Arc<Semaphore>,
    ml: Arc<Ml>,
) {
    info!(
        worker_id = %config.worker_id,
        backend = %client.back_domain(),
        poll_interval_ms = config.poll_interval_ms,
        max_concurrent_jobs = config.max_concurrent_jobs,
        job_types = ?config.job_types,
        "job runner started"
    );

    loop {
        // Block until a concurrency slot is free, then poll immediately.
        let permit = sem.clone().acquire_owned().await.expect("semaphore closed");
        let types = claim_types(&config.job_types, ml.claimable());
        if types.is_empty() {
            drop(permit);
            sleep(Duration::from_millis(config.poll_interval_ms)).await;
            continue;
        }

        match client.claim_next_job(&types).await {
            Ok(None) => {
                drop(permit);
                sleep(Duration::from_millis(config.poll_interval_ms)).await;
            }
            Ok(Some(job)) => {
                let job_id = job.job_id;
                let job_type = job.job_type.clone();
                let client_clone = client.clone();
                let ml = ml.clone();

                tokio::spawn(async move {
                    info!(job_id = %job_id, %job_type, "starting job");
                    dispatch(client_clone.as_ref(), job, &ml).await;
                    drop(permit);
                });
                // No sleep — immediately compete for the next slot so burst workloads
                // keep all concurrent slots saturated.
            }
            Err(e) => {
                warn!(error = ?e, backend = %client.back_domain(), "error polling for jobs");
                drop(permit);
                sleep(Duration::from_millis(config.poll_interval_ms * 5)).await;
            }
        }
    }
}

/// Decompose the claim response and dispatch to the appropriate handler.
///
/// Errors are reported to the backend via `fail_job` before returning.
/// The function itself is infallible — callers never need to check its result.
async fn dispatch(client: &BackendClient, job: ClaimJobResponse, ml: &Ml) {
    let job_id = job.job_id;
    let job_type = job.job_type.clone();
    let claim_token = job.claim_token;
    let presigned_read = job.presigned_read;
    let presigned_writes = job.presigned_writes;
    let mime_type = job.mime_type;
    let trace_context = job.trace_context.clone();

    // Create a new root span for this job and link it back to the enqueueing trace.
    let job_span = tracing::info_span!(
        "job",
        "otel.name" = %job_type,
        job_id = %job_id,
        job_type = %job_type,
        picture_id = ?job.picture_id,
    );
    if let Some(ctx_map) = &trace_context {
        let remote_cx = observability::extract_context(ctx_map);
        let remote_sc = remote_cx.span().span_context().clone();
        if remote_sc.is_valid() {
            job_span.add_link(remote_sc);
        }
    }

    async move {
        // Handlers fill this in as they go, so a job that dies still reports its partial work.
        let mut work = PictureWork::default();
        let mut analysis = None;

        let result = match job.config {
            JobConfig::GenThumbnail(config) => {
                thumbnail::handle(
                    client,
                    config,
                    presigned_read,
                    presigned_writes,
                    mime_type,
                    &mut work,
                )
                .await
            }
            JobConfig::EditPicture(config) => {
                edit_picture::handle(
                    client,
                    config,
                    presigned_read,
                    presigned_writes,
                    mime_type,
                    &mut work,
                )
                .await
            }
            JobConfig::MlAnalyze(config) => match ml.engines.get() {
                Some(engines) => {
                    let _slot = ml.slot().await;
                    ml::handle(client, engines.clone(), config, presigned_read)
                        .await
                        .map(|a| analysis = Some(a))
                }
                None => Err(WorkerError::Model("ML engines are not loaded".into())),
            },
        };

        let outcome = match &result {
            Ok(()) => JobOutcome::Done,
            Err(e) if e.is_retriable() => JobOutcome::Retry {
                error: e.to_string(),
            },
            Err(e) => JobOutcome::Failed {
                error: e.to_string(),
            },
        };
        if let Err(e) = &result {
            if let Some(verdict) = e.exif_verdict() {
                work.exif = verdict;
            }
            error!(job_id = %job_id, ?outcome, error = ?e, "job failed");
        }

        let product = match job_type {
            JobType::GenThumbnail => JobProduct::GenThumbnail(work),
            JobType::EditPicture => JobProduct::EditPicture(work),
            JobType::MlAnalyze => JobProduct::Ml { analysis },
        };
        if let Err(report_err) = client.respond(job_id, claim_token, outcome, product).await {
            error!(job_id = %job_id, error = ?report_err, "failed to report job response");
        }
    }
    .instrument(job_span)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ml_analyze_is_dropped_while_ml_cannot_be_claimed() {
        use JobType::*;
        assert_eq!(claim_types(&[], true), JobType::ALL);
        assert_eq!(claim_types(&[], false), [GenThumbnail, EditPicture]);
        assert_eq!(claim_types(&[MlAnalyze], true), [MlAnalyze]);
        assert!(claim_types(&[MlAnalyze], false).is_empty());
    }
}
