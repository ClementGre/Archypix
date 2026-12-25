//! Resolver application state, mirroring the backend's `state.rs`.

use crate::clients::BackendClient;
use crate::config::{Config, setting_keys as sk};
use crate::ratelimit::RateLimiter;
use crate::services::operator;
use archypix_common::auth::JwtService;
use archypix_common::client_ip::TrustedProxies;
use archypix_common::routine::{RoutineStatus, TriggerAny};
use moka::future::Cache;
use axum::extract::FromRef;
use sqlx::PgPool;
use std::sync::Arc;

/// One monitored routine for the resolver Routines tab (feature 24): live status + a type-erased
/// "trigger now" handle. Tuning fields are discovered from the settings registry.
pub struct RoutineEntry {
    pub name: &'static str,
    pub status: RoutineStatus,
    pub trigger: Arc<dyn TriggerAny>,
}

/// Registry of the resolver's spawned routines, read by `GET /api/resolver-admin/routines`.
#[derive(Clone, Default)]
pub struct RoutineRegistry {
    pub entries: Arc<Vec<RoutineEntry>>,
}

/// Injected into every Axum handler via `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    /// username → backend public URL cache (moka TTL).
    pub cache: Cache<String, String>,
    /// The layered runtime config (feature 23 §4).
    pub config: Config,
    /// Verifies backend **push** tokens, signed with the shared `resolver_jwt_secret`.
    pub push_jwt: JwtService,
    /// Signs and verifies operator sessions, with a key drawn at start-up that no backend holds. A
    /// restart ends the 15-minute sessions; the refresh token (in the DB) opens a new one.
    pub operator_jwt: JwtService,
    /// Outbound client that replays each backend's stored delegation token (feature 23 §3.2, §5.3).
    pub backends: BackendClient,
    /// Spawned routines with live status + manual-trigger handles (feature 24 Routines tab).
    pub routine_registry: RoutineRegistry,
    /// Per-client counters of the registration and operator login routes (feature 43 §4.5).
    pub rate_limiter: RateLimiter,
}

impl AppState {
    pub fn new(db: PgPool, config: Config, routine_registry: RoutineRegistry) -> Self {
        let domain = config.get(sk::GLOBAL_DOMAIN);
        let push_jwt = JwtService::new(&config.get(sk::RESOLVER_JWT_SECRET), &domain);
        let operator_jwt = JwtService::new(&operator::random_token(), &domain);
        let cache = Cache::builder()
            .time_to_live(std::time::Duration::from_secs(
                config.get(sk::CACHE_TTL_SECS),
            ))
            .max_capacity(config.get(sk::CACHE_MAX_CAPACITY))
            .build();
        let backends = BackendClient::new(db.clone(), reqwest::Client::new());
        Self {
            db,
            cache,
            config,
            push_jwt,
            operator_jwt,
            backends,
            routine_registry,
            rate_limiter: RateLimiter::default(),
        }
    }

    pub fn global_domain(&self) -> String {
        self.config.get(sk::GLOBAL_DOMAIN)
    }
}

impl FromRef<AppState> for TrustedProxies {
    /// Validated at start-up; an unreadable list trusts nobody.
    fn from_ref(state: &AppState) -> Self {
        Self::parse(&state.config.get(sk::TRUSTED_PROXIES)).unwrap_or_default()
    }
}
