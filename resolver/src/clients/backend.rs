//! Outbound resolver→backend client (feature 23 §3.2 delegation replay, §5.3 proxy).
//!
//! Every call replays the backend-signed `ResolverDelegation` token the backend delivered via its
//! last heartbeat — the resolver never mints a token a backend will accept. A backend with no live
//! token (never/ stale heartbeat) is unreachable and yields `503`.

use crate::repository;
use archypix_common::error::AppError;
use reqwest::{Method, Response, StatusCode};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use std::time::Duration;

/// A backend that accepts connections and stays silent must not hold a routine or a signup.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// What came of a signup sent to a backend.
pub enum Signup {
    Created,
    /// The backend made no account.
    Refused(AppError),
    /// No clear answer: the account may exist.
    Unknown(AppError),
}

#[derive(Clone)]
pub struct BackendClient {
    db: PgPool,
    http: reqwest::Client,
}

impl BackendClient {
    pub fn new(db: PgPool) -> Self {
        Self::with_timeout(db, REQUEST_TIMEOUT)
    }

    pub fn with_timeout(db: PgPool, timeout: Duration) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(timeout)
            .build()
            .expect("HTTP client");
        Self { db, http }
    }

    /// Resolve a reachable backend's `(internal_url, delegation_token)`, or `503` if unreachable.
    async fn target(&self, back_domain: &str) -> Result<(String, String), AppError> {
        let b = repository::get_backend(&self.db, back_domain)
            .await?
            .ok_or_else(|| AppError::NotFound)?;
        match (b.reachable, b.delegation_token) {
            (true, Some(token)) => Ok((b.internal_url, token)),
            _ => Err(AppError::ServiceUnavailable(format!(
                "backend '{back_domain}' is unreachable (no live delegation token)"
            ))),
        }
    }

    /// Send a request to `path` on a backend, with its delegation token.
    async fn send<B: Serialize>(
        &self,
        (internal_url, token): (String, String),
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> reqwest::Result<Response> {
        let url = format!("{}{}", internal_url.trim_end_matches('/'), path);
        let mut req = self.http.request(method, &url).bearer_auth(token);
        if let Some(b) = body {
            req = req.json(b);
        }
        req.send().await
    }

    /// The parsed JSON body on 2xx, or a `BackendError(status, body)` otherwise.
    pub async fn json_request<B: Serialize>(
        &self,
        back_domain: &str,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<Value, AppError> {
        let target = self.target(back_domain).await?;
        let resp = self
            .send(target, method, path, body)
            .await
            .map_err(|e| unavailable(back_domain, e))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| unavailable(back_domain, e))?;
        if status.is_success() {
            Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
        } else {
            Err(AppError::BackendError(status.as_u16(), text))
        }
    }

    pub async fn get_json(&self, back_domain: &str, path: &str) -> Result<Value, AppError> {
        self.json_request::<()>(back_domain, Method::GET, path, None)
            .await
    }

    /// Pass-through proxy (feature 23 §5.3): forwards `method`+`path`(+JSON body) with the delegation
    /// bearer and returns `(status, body)` **without** turning a backend 4xx/5xx into an error, so the
    /// dashboard sees the real backend response.
    pub async fn proxy_json(
        &self,
        back_domain: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), AppError> {
        let target = self.target(back_domain).await?;
        let resp = self
            .send(target, method, path, body.as_ref())
            .await
            .map_err(|e| unavailable(back_domain, e))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        Ok((
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        ))
    }

    /// Provision a user on the chosen backend (feature 23 §6.4): the backend accepts every
    /// resolver-forwarded signup; the resolver supplies `invited_by`.
    pub async fn register_user(&self, back_domain: &str, payload: &Value) -> Signup {
        let target = match self.target(back_domain).await {
            Ok(target) => target,
            Err(e) => return Signup::Refused(e),
        };
        let sent = self.send(target, Method::POST, "/api/resolver/users", Some(payload)).await;
        let resp = match sent {
            Ok(resp) => resp,
            Err(e) if e.is_connect() => return Signup::Refused(unavailable(back_domain, e)),
            Err(e) => return Signup::Unknown(unavailable(back_domain, e)),
        };
        let status = resp.status();
        if status.is_success() {
            return Signup::Created;
        }
        let error = AppError::BackendError(status.as_u16(), resp.text().await.unwrap_or_default());
        if status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT {
            Signup::Refused(error)
        } else {
            Signup::Unknown(error)
        }
    }
}

fn unavailable(back_domain: &str, e: reqwest::Error) -> AppError {
    AppError::ServiceUnavailable(format!("backend '{back_domain}': {e}"))
}
