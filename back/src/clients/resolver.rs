use crate::domain::auth::TokenType;
use crate::infra::crypto::JwtService;
use crate::infra::settings::keys;
use archypix_common::backend_key::{BackendKey, PROOF_HEADER};
use archypix_common::error::AppError;
use archypix_common::registration::{Invite, RegistrationMode};
use archypix_common::settings::Settings;
use chrono::{DateTime, Utc};
use reqwest::{Client as HttpClient, Method, RequestBuilder, Response, StatusCode};
use serde::Serialize;
use std::sync::Arc;
use tracing::{debug, info, warn};

/// Outbound client for the Resolver service.
#[derive(Clone)]
pub struct ResolverClient {
    http: HttpClient,
    settings: Arc<Settings>,
    /// Signs the shared-secret `Resolver` **push** tokens (self-register, update, heartbeat).
    jwt: JwtService,
    /// Proves that they come from this backend (feature 23 §3.1).
    key: BackendKey,
    /// The backend's own token authority (signed with `JWT_SECRET`) — mints the `ResolverDelegation`
    /// token the resolver replays back at this backend (feature 23 §3.2).
    back_jwt: JwtService,
}

impl ResolverClient {
    pub fn new(
        http: HttpClient,
        settings: Arc<Settings>,
        jwt: JwtService,
        back_jwt: JwtService,
    ) -> Result<Self, AppError> {
        let key = BackendKey::derive(&settings.get(keys::JWT_SECRET))?;
        Ok(Self { http, settings, jwt, key, back_jwt })
    }

    /// Mint a fresh backend-signed `ResolverDelegation` token (feature 23 §3.2): `is_admin`,
    /// `iss = aud = back_domain`, `sub = "resolver"`. The resolver replays it as `Bearer` on every
    /// call it makes to this backend; the backend verifies it with its own `JWT_SECRET`.
    pub fn mint_delegation_token(&self) -> Result<String, AppError> {
        self.back_jwt
            .issue(
                "resolver",
                None,
                &self.settings.get(keys::GLOBAL_DOMAIN),
                TokenType::ResolverDelegation,
                true,
                &self.settings.get(keys::BACK_DOMAIN),
                self.settings.get(keys::RESOLVER_DELEGATION_TTL_SECS),
            )
            .map_err(Into::into)
    }

    /// Push a heartbeat to the resolver: a fresh delegation token + fleet metrics (feature 23 §3.2).
    /// Authenticated by a shared-secret `Resolver` push token. No-op when `use_resolver=false`.
    #[tracing::instrument(skip(self, metrics), fields(otel.kind = "client", back_domain = %self.settings.get(keys::BACK_DOMAIN)))]
    pub async fn heartbeat(&self, metrics: HeartbeatMetrics) -> Result<(), AppError> {
        if !self.settings.get(keys::USE_RESOLVER) {
            return Ok(());
        }
        let delegation_token = self.mint_delegation_token()?;
        let request = self
            .push(Method::POST, "/api/backends/heartbeat")?
            .json(&HeartbeatRequest {
                back_domain: self.settings.get(keys::BACK_DOMAIN).clone(),
                delegation_token,
                user_count: metrics.user_count,
                picture_count: metrics.picture_count,
                storage_bytes: metrics.storage_bytes,
                healthy: metrics.healthy,
                version: env!("CARGO_PKG_VERSION").to_string(),
            });
        send(request, "heartbeat").await?;
        debug!("resolver: heartbeat delivered");
        Ok(())
    }

    /// Register this backend with the resolver at startup. No-op when `use_resolver=false`.
    ///
    /// Sends `back_domain`, `use_https`, and `internal_url` so the resolver can:
    /// - Return the correct public URL when resolving `@user:domain`.
    /// - Use the internal URL to forward user registration requests.
    #[tracing::instrument(skip(self), fields(otel.kind = "client", back_domain = %self.settings.get(keys::BACK_DOMAIN)))]
    pub async fn self_register(&self) -> Result<(), AppError> {
        if !self.settings.get(keys::USE_RESOLVER) {
            debug!("resolver: use_resolver=false, skipping self-registration");
            return Ok(());
        }

        let internal_url = self.settings.get(keys::BACK_INTERNAL_URL);
        let request = self.push(Method::POST, "/api/backends")?.json(&SelfRegisterRequest {
            back_domain: self.settings.get(keys::BACK_DOMAIN).clone(),
            use_https: self.settings.get(keys::BACK_USE_HTTPS),
            internal_url: internal_url.clone(),
        });
        #[derive(serde::Deserialize)]
        struct Registered {
            accepting_registrations: bool,
        }
        let answer = send(request, "self-register").await?.json::<Registered>().await;

        info!(internal_url, "Registered with resolver");
        if answer.is_ok_and(|r| !r.accepting_registrations) {
            warn!(
                "The resolver places no new accounts on this backend. An operator turns \
                 \"Accepting registrations\" on for it in the fleet dashboard."
            );
        }
        Ok(())
    }

    /// A push request: the shared secret admits this backend, its own key proves which one it is.
    fn push(&self, method: Method, path: &str) -> Result<RequestBuilder, AppError> {
        let (back_domain, global_domain) =
            (self.settings.get(keys::BACK_DOMAIN), self.settings.get(keys::GLOBAL_DOMAIN));
        let token = self.jwt.issue(
            "resolver-push", None, &back_domain, TokenType::Resolver, false, &global_domain, 300,
        )?;
        let proof = self.key.prove(&back_domain, &global_domain)?;
        Ok(self
            .http
            .request(method, self.resolver_url(path))
            .bearer_auth(token)
            .header(PROOF_HEADER, proof))
    }

    /// Build a URL to the resolver, prepending the `/archypix-resolver` mount prefix (feature 25) to
    /// the internal base so every backend→resolver call hits the nested router.
    fn resolver_url(&self, path: &str) -> String {
        format!(
            "{}/archypix-resolver{}",
            self.settings
                .get(keys::RESOLVER_INTERNAL_URL)
                .trim_end_matches('/'),
            path
        )
    }

    /// The resolver's **effective** registration mode (authoritative behind a resolver — the backend's
    /// own `registration_mode` setting is standalone-only). Read from the public registration-info.
    #[tracing::instrument(skip(self), fields(otel.kind = "client"))]
    pub async fn registration_mode(&self) -> Result<RegistrationMode, AppError> {
        #[derive(serde::Deserialize)]
        struct Info {
            mode: RegistrationMode,
        }
        let resp = self
            .http
            .get(self.resolver_url("/api/public/registration-info"))
            .send()
            .await
            .map_err(|e| AppError::InternalServerError(format!("Resolver registration_mode: {e}")))?
            .error_for_status()
            .map_err(|e| {
                AppError::InternalServerError(format!("Resolver registration_mode: {e}"))
            })?;
        Ok(resp
            .json::<Info>()
            .await
            .map_err(|e| AppError::InternalServerError(format!("Resolver registration_mode: {e}")))?
            .mode)
    }

    /// Ask the resolver to mint an invite on the backend's behalf (feature 23 §6.2 — in resolver mode
    /// invites live in the resolver's DB). `instance_pin` steers the invitee back to this backend.
    #[tracing::instrument(skip(self), fields(otel.kind = "client", created_by = %created_by))]
    pub async fn create_invite(
        &self,
        created_by: &str,
        max_uses: Option<i64>,
        expires_at: Option<DateTime<Utc>>,
        instance_pin: Option<&str>,
    ) -> Result<Invite, AppError> {
        let request =
            self.push(Method::POST, "/api/backends/invites")?.json(&CreateInviteRequest {
                created_by: created_by.to_string(),
                max_uses,
                expires_at,
                instance_pin: instance_pin.map(str::to_string),
            });
        send(request, "create_invite")
            .await?
            .json::<Invite>()
            .await
            .map_err(|e| AppError::InternalServerError(format!("Resolver create_invite: {e}")))
    }

    /// List the invites minted by `created_by` (resolver mode).
    #[tracing::instrument(skip(self), fields(otel.kind = "client", created_by = %created_by))]
    pub async fn list_invites(&self, created_by: &str) -> Result<Vec<Invite>, AppError> {
        let request = self
            .push(Method::GET, "/api/backends/invites")?
            .query(&[("created_by", created_by)]);
        send(request, "list_invites")
            .await?
            .json::<Vec<Invite>>()
            .await
            .map_err(|e| AppError::InternalServerError(format!("Resolver list_invites: {e}")))
    }

    /// Revoke a resolver-stored invite.
    #[tracing::instrument(skip(self), fields(otel.kind = "client", code = %code))]
    pub async fn delete_invite(&self, code: &str) -> Result<(), AppError> {
        let request = self.push(Method::DELETE, &format!("/api/backends/invites/{code}"))?;
        send(request, "delete_invite").await?;
        Ok(())
    }

    /// Reserve `username` for this backend; `Conflict` when another one has it.
    /// No-op when `use_resolver=false`.
    #[tracing::instrument(skip(self), fields(otel.kind = "client", username = %username, back_domain = %self.settings.get(keys::BACK_DOMAIN)))]
    pub async fn reserve_username(&self, username: &str) -> Result<(), AppError> {
        if !self.settings.get(keys::USE_RESOLVER) {
            return Ok(());
        }
        debug!("resolver: reserve_username");

        let request = self.push(Method::POST, "/api/update")?.json(&UpdateMappingRequest {
            username: username.to_string(),
            back_domain: self.settings.get(keys::BACK_DOMAIN).clone(),
        });
        send(request, "reserve_username").await.map_err(|e| match e {
            AppError::Conflict(_) => AppError::Conflict(format!("Username '{username}' is already taken")),
            e => e,
        })?;
        Ok(())
    }
}

/// Send a push; a refusal carries what the resolver said about it.
async fn send(request: RequestBuilder, what: &str) -> Result<Response, AppError> {
    let response = request.send().await.map_err(|e| {
        warn!(error = %e, what, "resolver: push failed");
        AppError::InternalServerError(format!("Resolver {what}: {e}"))
    })?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let reason = response.text().await.unwrap_or_default();
    warn!(%status, reason, what, "resolver: push refused");
    Err(match status {
        StatusCode::CONFLICT => AppError::Conflict(format!("Resolver {what}: {reason}")),
        _ => AppError::InternalServerError(format!("Resolver {what}: {status}: {reason}")),
    })
}

/// Fleet metrics gathered per heartbeat (feature 23 §3.2), used by the resolver's placement
/// strategies and overview dashboard.
#[derive(Debug, Clone, Copy)]
pub struct HeartbeatMetrics {
    pub user_count: i64,
    pub picture_count: i64,
    pub storage_bytes: i64,
    pub healthy: bool,
}

#[derive(Serialize)]
struct HeartbeatRequest {
    back_domain: String,
    delegation_token: String,
    user_count: i64,
    picture_count: i64,
    storage_bytes: i64,
    healthy: bool,
    version: String,
}

#[derive(Serialize)]
struct SelfRegisterRequest {
    back_domain: String,
    use_https: bool,
    internal_url: String,
}

#[derive(Serialize)]
struct UpdateMappingRequest {
    username: String,
    back_domain: String,
}

#[derive(Serialize)]
struct CreateInviteRequest {
    created_by: String,
    max_uses: Option<i64>,
    expires_at: Option<DateTime<Utc>>,
    instance_pin: Option<String>,
}
