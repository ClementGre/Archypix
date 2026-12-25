//! The HTTP client for every URL or domain a peer or a user can influence
//! (doc/features/07_security_audit.md §2.13): it only connects to public addresses and the private
//! networks the operator listed, checked on the resolved address and on every redirect.

use crate::infra::settings::keys;
use crate::infra::spool;
use archypix_common::error::AppError;
use archypix_common::net_guard::AddressGuard;
use archypix_common::settings::Settings;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, ClientBuilder, RequestBuilder, Response, Url, redirect};
use serde::de::DeserializeOwned;
use std::net::SocketAddr;
use std::time::Duration;
use tempfile::NamedTempFile;
use tracing::warn;

const MAX_REDIRECTS: usize = 3;
/// Ceiling on a peer's JSON answer; the largest legitimate ones are presign batches of a few MB.
const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;
/// A download has no fixed duration: it may stall this long, and last [`DOWNLOAD_TIMEOUT`] in total.
const DOWNLOAD_STALL_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(3600);

#[derive(Clone)]
pub struct OutboundClient {
    http: Client,
    downloads: Client,
    policy: Policy,
}

#[derive(Clone)]
struct Policy {
    guard: AddressGuard,
    https_only: bool,
}

/// The refusal carried through reqwest's error chain and shown in the logs.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Refused(String);

impl OutboundClient {
    pub fn from_settings(settings: &Settings) -> anyhow::Result<Self> {
        let policy = Policy {
            guard: allowed_private_networks(settings).map_err(anyhow::Error::msg)?,
            https_only: settings.get(keys::FEDERATION_USE_HTTPS),
        };
        // A *down* peer fails fast on connect, a *slow* one on the overall timeout (feature 28 §4.1).
        let connect = Duration::from_millis(settings.get(keys::FEDERATION_CONNECT_TIMEOUT_MS));
        let total = Duration::from_millis(settings.get(keys::FEDERATION_REQUEST_TIMEOUT_MS));
        let builder = || policy.client_builder().connect_timeout(connect);
        Ok(Self {
            http: builder().timeout(total).build()?,
            downloads: builder()
                .read_timeout(DOWNLOAD_STALL_TIMEOUT)
                .timeout(DOWNLOAD_TIMEOUT)
                .build()?,
            policy,
        })
    }

    pub fn get(&self, url: &str) -> Result<RequestBuilder, AppError> {
        Ok(self.http.get(self.policy.parse(url)?))
    }

    pub fn post(&self, url: &str) -> Result<RequestBuilder, AppError> {
        Ok(self.http.post(self.policy.parse(url)?))
    }

    /// Decode a JSON answer, reading at most [`MAX_JSON_BYTES`].
    pub async fn json<T: DeserializeOwned>(mut resp: Response) -> Result<T, AppError> {
        let bad = |e: &dyn std::fmt::Display| {
            warn!(error = %e, "outbound: unreadable response");
            AppError::ServiceUnavailable("The remote instance sent an unreadable response.".into())
        };
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| bad(&e))? {
            if body.len() + chunk.len() > MAX_JSON_BYTES {
                return Err(bad(&"response too large"));
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|e| bad(&e))
    }

    /// Download `url` to a temp file, stopping with `too_large` past `max_bytes`.
    pub async fn download(
        &self,
        url: &str,
        max_bytes: u64,
        too_large: impl FnOnce() -> AppError,
    ) -> Result<(NamedTempFile, u64), AppError> {
        let resp = self
            .downloads
            .get(self.policy.parse(url)?)
            .send()
            .await
            .and_then(Response::error_for_status)
            .map_err(|e| {
                warn!(error = ?e.without_url(), "outbound: download failed");
                AppError::ServiceUnavailable(
                    "The remote instance's file could not be downloaded — try again later.".into(),
                )
            })?;
        spool::to_temp_file(resp.bytes_stream(), max_bytes, too_large).await
    }

    /// Check a URL another process will fetch. It resolves the name itself, so this is a first filter:
    /// the fetcher must check the address it connects to.
    pub async fn check(&self, url: &str) -> Result<(), AppError> {
        let url = self.policy.parse(url)?;
        if let Some(url::Host::Domain(host)) = url.host() {
            self.policy.guard_lookup(host).await.map_err(|e| {
                warn!(error = %e, "outbound: refused a URL");
                AppError::BadRequest("The remote URL cannot be used.".into())
            })?;
        }
        Ok(())
    }
}

/// The parsed `FEDERATION_ALLOWED_PRIVATE_NETWORKS`.
pub fn allowed_private_networks(settings: &Settings) -> Result<AddressGuard, String> {
    let key = keys::FEDERATION_ALLOWED_PRIVATE_NETWORKS;
    AddressGuard::parse(&key.env_name(), &settings.get(key))
}

impl Policy {
    fn client_builder(&self) -> ClientBuilder {
        let policy = self.clone();
        Client::builder()
            // Through a proxy, the proxy picks the address and nothing here is checked.
            .no_proxy()
            .dns_resolver(self.clone())
            .redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() > MAX_REDIRECTS {
                    return attempt.error(Refused("too many redirects".into()));
                }
                match policy.check_url(attempt.url()) {
                    Ok(()) => attempt.follow(),
                    Err(e) => attempt.error(e),
                }
            }))
    }

    fn parse(&self, url: &str) -> Result<Url, AppError> {
        Url::parse(url)
            .map_err(|e| Refused(e.to_string()))
            .and_then(|url| self.check_url(&url).map(|()| url))
            .map_err(|e| {
                warn!(error = %e, "outbound: refused a URL");
                AppError::BadRequest("The remote URL cannot be used.".into())
            })
    }

    /// Scheme, credentials, and an address given literally: the resolver never sees that one.
    fn check_url(&self, url: &Url) -> Result<(), Refused> {
        let scheme_ok = url.scheme() == "https" || (url.scheme() == "http" && !self.https_only);
        if !scheme_ok {
            return Err(Refused(format!("scheme {:?} is not allowed", url.scheme())));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Refused("credentials in the URL".into()));
        }
        let literal = match url.host() {
            Some(url::Host::Ipv4(ip)) => Some(ip.into()),
            Some(url::Host::Ipv6(ip)) => Some(ip.into()),
            Some(url::Host::Domain(_)) => None,
            None => return Err(Refused("no host in the URL".into())),
        };
        match literal {
            Some(ip) if !self.guard.allows(ip) => Err(private(&ip.to_string(), &[ip])),
            _ => Ok(()),
        }
    }

    /// The addresses of `host` that may be contacted; an error when there are none.
    async fn guard_lookup(&self, host: &str) -> Result<Vec<SocketAddr>, Refused> {
        let found: Vec<SocketAddr> = tokio::net::lookup_host((host, 0))
            .await
            .map_err(|e| Refused(format!("cannot resolve {host}: {e}")))?
            .collect();
        let (allowed, refused): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|addr| self.guard.allows(addr.ip()));
        if allowed.is_empty() {
            let ips: Vec<_> = refused.iter().map(SocketAddr::ip).collect();
            return Err(private(host, &ips));
        }
        Ok(allowed)
    }
}

fn private(host: &str, ips: &[std::net::IpAddr]) -> Refused {
    Refused(format!(
        "{host} is at {ips:?}, not a public address. If it is one of your own servers, add its \
         address to {}",
        keys::FEDERATION_ALLOWED_PRIVATE_NETWORKS.env_name()
    ))
}

impl Resolve for Policy {
    fn resolve(&self, name: Name) -> Resolving {
        let policy = self.clone();
        Box::pin(async move {
            let addrs = policy.guard_lookup(name.as_str()).await.inspect_err(|e| {
                warn!(error = %e, "outbound: connection refused");
            })?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::settings::test_settings_with;
    use axum::response::Redirect;
    use axum::routing::get;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn client(allowed: &str, https: &str) -> OutboundClient {
        OutboundClient::from_settings(&test_settings_with(&[
            ("FEDERATION_ALLOWED_PRIVATE_NETWORKS", allowed),
            ("FEDERATION_USE_HTTPS", https),
        ]))
        .unwrap()
    }

    /// A server on `ip` counting its hits: `/` answers, `/to?<url>` redirects there.
    async fn serve(ip: &str) -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        let app = axum::Router::new()
            .route("/", get(|| async { "0123456789" }))
            .route(
                "/to",
                get(|q: axum::extract::RawQuery| async move { Redirect::temporary(&q.0.unwrap()) }),
            )
            .layer(axum::middleware::map_request(move |req: axum::extract::Request| {
                counter.fetch_add(1, Ordering::SeqCst);
                std::future::ready(req)
            }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (addr, hits)
    }

    async fn reaches(client: &OutboundClient, url: &str) -> bool {
        match client.get(url) {
            Ok(req) => req.send().await.is_ok(),
            Err(_) => false,
        }
    }

    #[tokio::test]
    async fn private_addresses_are_never_contacted_unless_listed() {
        let (addr, hits) = serve("127.0.0.1").await;
        let port = addr.port();
        let public_only = client("", "false");
        // A literal address, its other spellings, and a name that resolves to it.
        for host in ["127.0.0.1", "0x7f.1", "[::ffff:127.0.0.1]", "localhost"] {
            let url = format!("http://{host}:{port}/");
            assert!(!reaches(&public_only, &url).await, "{url}");
            assert!(public_only.check(&url).await.is_err(), "{url}");
            assert!(public_only.download(&url, 100, || unreachable!()).await.is_err(), "{url}");
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        let lan = client("127.0.0.0/8", "false");
        assert!(reaches(&lan, &format!("http://127.0.0.1:{port}/")).await);
        assert!(reaches(&lan, &format!("http://localhost:{port}/")).await);
    }

    #[tokio::test]
    async fn redirects_are_checked_too() {
        let (inner, hits) = serve("127.0.0.1").await;
        let (outer, _) = serve("127.0.0.2").await;
        let to = |host: &str| format!("http://{outer}/to?http://{host}:{}/", inner.port());
        let c = client("127.0.0.2", "false");
        assert!(!reaches(&c, &to("127.0.0.1")).await);
        assert!(!reaches(&c, &to("localhost")).await);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(reaches(&client("127.0.0.0/8", "false"), &to("127.0.0.1")).await);
        let endless = format!("http://{outer}/to?/to?/to");
        assert!(!reaches(&c, &endless).await);
    }

    #[tokio::test]
    async fn unusable_urls_are_refused() {
        let c = client("", "true");
        for url in ["http://a.test/", "ftp://a.test/", "https://u:p@a.test/", "file:///etc/passwd", "x"] {
            assert!(c.get(url).is_err(), "{url}");
        }
        assert!(c.get("https://a.test/").is_ok());
        assert!(client("", "false").get("http://a.test/").is_ok());
    }

    #[tokio::test]
    async fn downloads_stop_at_the_cap() {
        let (addr, _) = serve("127.0.0.1").await;
        let c = client("127.0.0.1", "false");
        let url = format!("http://{addr}/");
        let (file, size) = c.download(&url, 10, || unreachable!()).await.unwrap();
        assert_eq!((size, std::fs::read(file.path()).unwrap().len()), (10, 10));
        let too_large = || AppError::PayloadTooLarge("cap".into());
        let err = c.download(&url, 9, too_large).await.unwrap_err();
        assert!(matches!(err, AppError::PayloadTooLarge(_)));
    }
}
