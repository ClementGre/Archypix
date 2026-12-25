//! Reads from a URL another instance named (doc/features/07_security_audit.md §2.13): only public
//! addresses and the networks the backend allows are contacted, checked at connect time and on
//! every redirect. The rules are the backend's, sent with the claim.

use crate::error::{Result, WorkerError};
use archypix_common::net_guard::AddressGuard;
use archypix_common::transfer::ClaimJobResponse;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, Url, redirect};
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

const MAX_REDIRECTS: usize = 3;
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(300);

/// Present on a claim whose `presigned_read` comes from another instance.
#[derive(Debug, Clone, Deserialize)]
pub struct PeerRead {
    /// The backend's `FEDERATION_ALLOWED_PRIVATE_NETWORKS`.
    pub allowed_networks: Vec<String>,
    pub https_only: bool,
}

#[derive(Deserialize)]
pub struct Claim {
    #[serde(flatten)]
    pub job: ClaimJobResponse,
    /// Absent: the file is in the backend's own storage, wherever that is.
    #[serde(default)]
    pub peer_read: Option<PeerRead>,
}

/// The file a job reads.
#[derive(Debug)]
pub struct ReadUrl {
    pub url: String,
    pub peer: Option<PeerRead>,
}

#[derive(Clone)]
struct Policy {
    guard: AddressGuard,
    https_only: bool,
}

/// Carried through reqwest's error chain, to tell a refusal from a transport error.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Refused(String);

/// Start the download of a peer's `url`. A refusal is permanent, a transport error retriable.
pub async fn get(url: &str, peer: &PeerRead) -> Result<reqwest::Response> {
    let guard = AddressGuard::parse("allowed_networks", &peer.allowed_networks)
        .map_err(WorkerError::Refused)?;
    let policy = Policy {
        guard,
        https_only: peer.https_only,
    };
    let url = Url::parse(url)
        .map_err(|e| WorkerError::Refused(e.to_string()))
        .and_then(|url| match policy.check_url(&url) {
            Ok(()) => Ok(url),
            Err(Refused(why)) => Err(WorkerError::Refused(why)),
        })?;
    policy.client()?.get(url).send().await.map_err(|e| {
        let e = e.without_url();
        let mut source = std::error::Error::source(&e);
        while let Some(cause) = source {
            if let Some(Refused(why)) = cause.downcast_ref() {
                return WorkerError::Refused(why.clone());
            }
            source = cause.source();
        }
        WorkerError::Http(e)
    })
}

impl Policy {
    fn client(&self) -> reqwest::Result<Client> {
        let policy = self.clone();
        Client::builder()
            // Through a proxy, the proxy picks the address and nothing here is checked.
            .no_proxy()
            .dns_resolver(std::sync::Arc::new(self.clone()))
            .redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() > MAX_REDIRECTS {
                    return attempt.error(Refused("too many redirects".into()));
                }
                match policy.check_url(attempt.url()) {
                    Ok(()) => attempt.follow(),
                    Err(e) => attempt.error(e),
                }
            }))
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(STALL_TIMEOUT)
            .timeout(TOTAL_TIMEOUT)
            .build()
    }

    /// Scheme, credentials, and an address given literally: the resolver never sees that one.
    fn check_url(&self, url: &Url) -> std::result::Result<(), Refused> {
        if !(url.scheme() == "https" || (url.scheme() == "http" && !self.https_only)) {
            return Err(Refused(format!("scheme {:?} is not allowed", url.scheme())));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Refused("credentials in the URL".into()));
        }
        let host = url.host_str().unwrap_or_default();
        match host.trim_matches(['[', ']']).parse::<IpAddr>() {
            Ok(ip) if !self.guard.allows(ip) => Err(private(host)),
            _ => Ok(()),
        }
    }
}

fn private(host: &str) -> Refused {
    Refused(format!(
        "{host} is not at a public address, nor in the backend's FEDERATION_ALLOWED_PRIVATE_NETWORKS"
    ))
}

impl Resolve for Policy {
    fn resolve(&self, name: Name) -> Resolving {
        let policy = self.clone();
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let allowed: Vec<SocketAddr> = found.filter(|a| policy.guard.allows(a.ip())).collect();
            if allowed.is_empty() {
                return Err(private(name.as_str()).into());
            }
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::RawQuery;
    use axum::response::Redirect;
    use axum::routing::get as route;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn peer(networks: &[&str], https_only: bool) -> PeerRead {
        PeerRead {
            allowed_networks: networks.iter().map(|n| n.to_string()).collect(),
            https_only,
        }
    }

    /// A server on `ip` counting its hits: `/` answers, `/to?<url>` redirects there, `/loop` to itself.
    async fn serve(ip: &str) -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind((ip, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let (a, b) = (hits.clone(), hits.clone());
        let app = axum::Router::new()
            .route(
                "/",
                route(move || async move {
                    a.fetch_add(1, Ordering::SeqCst);
                    "0123456789"
                }),
            )
            .route(
                "/to",
                route(move |RawQuery(to): RawQuery| async move {
                    b.fetch_add(1, Ordering::SeqCst);
                    Redirect::temporary(&to.unwrap())
                }),
            );
        let app = app.route("/loop", route(async || Redirect::temporary("/loop")));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (addr, hits)
    }

    fn assert_refused(got: Result<reqwest::Response>, what: &str) {
        let err = got.expect_err(what);
        assert!(matches!(err, WorkerError::Refused(_)), "{what}: {err:?}");
        assert!(!err.is_retriable());
    }

    #[tokio::test]
    async fn private_addresses_are_never_contacted_unless_allowed() {
        let (addr, hits) = serve("127.0.0.1").await;
        let port = addr.port();
        for host in ["127.0.0.1", "0x7f.1", "[::ffff:127.0.0.1]", "localhost"] {
            let url = format!("http://{host}:{port}/");
            assert_refused(get(&url, &peer(&[], false)).await, &url);
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        for host in ["127.0.0.1", "localhost"] {
            let url = format!("http://{host}:{port}/");
            let got = get(&url, &peer(&["127.0.0.0/8"], false)).await;
            assert!(got.unwrap().status().is_success(), "{url}");
        }
    }

    #[tokio::test]
    async fn redirects_are_checked_too() {
        let (inner, hits) = serve("127.0.0.1").await;
        let (outer, _) = serve("127.0.0.2").await;
        let only_outer = peer(&["127.0.0.2"], false);
        for host in ["127.0.0.1", "localhost"] {
            let url = format!("http://{outer}/to?http://{host}:{}/", inner.port());
            assert_refused(get(&url, &only_outer).await, &url);
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        let endless = format!("http://{outer}/loop");
        assert_refused(get(&endless, &only_outer).await, "endless");
    }

    #[tokio::test]
    async fn unusable_urls_and_rules_are_refused() {
        for url in [
            "http://a.test/",
            "https://u:p@a.test/",
            "file:///etc/hostname",
            "x",
        ] {
            assert_refused(get(url, &peer(&[], true)).await, url);
        }
        assert_refused(get("https://a.test/", &peer(&["lan"], true)).await, "rules");
    }

    #[tokio::test]
    async fn a_transport_error_stays_retriable() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let url = format!("http://{addr}/");
        let err = get(&url, &peer(&["127.0.0.1"], false)).await.unwrap_err();
        assert!(err.is_retriable(), "{err:?}");
    }

    #[test]
    fn a_claim_says_when_its_read_is_a_peers() {
        let id = uuid::Uuid::nil();
        let mut claim = serde_json::json!({
            "job_id": id, "job_type": "ml_analyze", "picture_id": id, "mime_type": null,
            "config": {
                "type": "ml_analyze", "picture_id": id, "ml_key": "k", "orientation": 1, "faces": true
            },
            "presigned_read": "https://a.test/x", "presigned_writes": {}, "claim_token": id,
        });
        let own: Claim = serde_json::from_value(claim.clone()).unwrap();
        assert!(own.peer_read.is_none());
        assert_eq!(own.job.presigned_read.as_deref(), Some("https://a.test/x"));

        claim["peer_read"] =
            serde_json::json!({"allowed_networks": ["10.0.0.0/8"], "https_only": true});
        let peers: Claim = serde_json::from_slice(claim.to_string().as_bytes()).unwrap();
        let rules = peers.peer_read.unwrap();
        assert_eq!((rules.allowed_networks.len(), rules.https_only), (1, true));

        // Rules that cannot be read fail the claim: never a fallback to the unguarded client.
        claim["peer_read"] = serde_json::json!({});
        assert!(serde_json::from_value::<Claim>(claim).is_err());
    }
}
