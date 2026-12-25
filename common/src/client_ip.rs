//! The client's address behind a reverse proxy, and the key per-IP rate limits use
//! (doc/features/43_self_hosting_hardening.md §4).

use crate::error::AppError;
use axum::extract::{ConnectInfo, FromRef, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use ipnet::{IpNet, Ipv4Net, Ipv6Net};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

const X_FORWARDED_FOR: &str = "x-forwarded-for";

/// Help text of the `TRUSTED_PROXIES` setting, the same on both services.
pub const TRUSTED_PROXIES_DOC: &str = "Reverse proxies (IPs or CIDRs, comma-separated) whose X-Forwarded-For gives the client address used by the per-IP rate limits. Empty = the TCP peer, so behind a proxy every client shares one limit. List only your proxies: a client inside these ranges can pick its own address.";

/// The proxies whose `X-Forwarded-For` is believed (the `TRUSTED_PROXIES` setting).
#[derive(Clone, Debug, Default)]
pub struct TrustedProxies(Arc<[IpNet]>);

impl TrustedProxies {
    /// Parse a list of IPs and CIDRs. Refuses `/0`: trusting everyone lets clients pick their own IP.
    pub fn parse(entries: &[String]) -> Result<Self, String> {
        entries
            .iter()
            .map(|entry| {
                let net = entry
                    .parse::<IpNet>()
                    .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                    .map_err(|_| format!("TRUSTED_PROXIES: {entry:?} is not an IP or a CIDR"))?;
                match canonical_net(net) {
                    net if net.prefix_len() == 0 => Err(format!(
                        "TRUSTED_PROXIES: {entry:?} trusts every address; list only your proxies"
                    )),
                    net => Ok(net),
                }
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    fn contains(&self, ip: &IpAddr) -> bool {
        self.0.iter().any(|net| net.contains(ip))
    }
}

/// An IPv4-mapped network as plain IPv4, since addresses are compared in canonical form.
fn canonical_net(net: IpNet) -> IpNet {
    match net {
        IpNet::V6(v6) if v6.prefix_len() >= 96 => v6
            .addr()
            .to_ipv4_mapped()
            .and_then(|v4| Ipv4Net::new(v4, v6.prefix_len() - 96).ok())
            .map_or(net, IpNet::V4),
        _ => net,
    }
}

/// The right-most untrusted hop of `X-Forwarded-For`, or `peer` when it is not a trusted proxy.
/// An unreadable hop ends the walk at the last trusted address: never a value the client chose.
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: &TrustedProxies) -> IpAddr {
    let mut client = peer.to_canonical();
    if !trusted.contains(&client) {
        return client;
    }
    let lines = headers.get_all(X_FORWARDED_FOR).iter().rev();
    for hop in lines.flat_map(|line| line.as_bytes().rsplit(|b| *b == b',')) {
        let Some(ip) = parse_hop(hop) else { break };
        client = ip;
        if !trusted.contains(&client) {
            break;
        }
    }
    client
}

/// A bare address, `v4:port` or `[v6]:port`.
fn parse_hop(hop: &[u8]) -> Option<IpAddr> {
    let hop = std::str::from_utf8(hop).ok()?.trim();
    hop.parse::<IpAddr>()
        .or_else(|_| hop.parse::<SocketAddr>().map(|addr| addr.ip()))
        .ok()
        .map(|ip| ip.to_canonical())
}

/// The rate-limit key of an address: the IPv4 address, or the /64 one IPv6 subscriber holds.
pub fn ip_bucket(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let prefix = Ipv6Addr::from_bits(v6.to_bits() & (!0 << 64));
            Ipv6Net::new_assert(prefix, 64).to_string()
        }
    }
}

/// Extracts the client's address. The router must be served with `ConnectInfo<SocketAddr>`.
#[derive(Clone, Copy, Debug)]
pub struct ClientIp(pub IpAddr);

impl<S> FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
    TrustedProxies: FromRef<S>,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let ConnectInfo(peer) = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .ok_or_else(|| AppError::InternalServerError("no peer address".to_string()))?;
        let trusted = TrustedProxies::from_ref(state);
        Ok(Self(client_ip(peer.ip(), &parts.headers, &trusted)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn trusted(entries: &[&str]) -> Result<TrustedProxies, String> {
        TrustedProxies::parse(&entries.iter().map(|e| e.to_string()).collect::<Vec<_>>())
    }

    /// `client_ip` behind `10.0.0.0/8` and `fd00::/8`, as a string.
    fn resolve(peer: &str, lines: &[&[u8]]) -> String {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append(X_FORWARDED_FOR, HeaderValue::from_bytes(line).unwrap());
        }
        let trusted = trusted(&["10.0.0.0/8", "fd00::/8"]).unwrap();
        client_ip(peer.parse().unwrap(), &headers, &trusted).to_string()
    }

    #[test]
    fn untrusted_peer_ignores_headers() {
        assert_eq!(resolve("203.0.113.9", &[b"198.51.100.1"]), "203.0.113.9");
        assert_eq!(resolve("203.0.113.9", &[b"10.0.0.1"]), "203.0.113.9");
        let mut headers = HeaderMap::new();
        headers.insert(X_FORWARDED_FOR, HeaderValue::from_static("198.51.100.1"));
        let peer = "10.0.0.1".parse().unwrap();
        assert_eq!(client_ip(peer, &headers, &TrustedProxies::default()), peer);
    }

    #[test]
    fn right_most_untrusted_hop_wins() {
        // The left-hand entry is what the client sent; the proxies appended the rest.
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1, 203.0.113.9"]), "203.0.113.9");
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1,203.0.113.9 , 10.0.0.2"]), "203.0.113.9");
        assert_eq!(resolve("fd00::1", &[b"1.1.1.1, 2001:db8::7"]), "2001:db8::7");
    }

    #[test]
    fn header_lines_are_one_list() {
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1", b"203.0.113.9"]), "203.0.113.9");
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1, 203.0.113.9", b"10.0.0.2"]), "203.0.113.9");
    }

    #[test]
    fn all_trusted_or_absent() {
        assert_eq!(resolve("10.0.0.1", &[b"10.0.0.3, 10.0.0.2"]), "10.0.0.3");
        assert_eq!(resolve("10.0.0.1", &[]), "10.0.0.1");
    }

    #[test]
    fn unparsable_hop_stops_at_the_last_trusted_address() {
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1, unknown, 10.0.0.2"]), "10.0.0.2");
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1, garbage"]), "10.0.0.1");
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1,"]), "10.0.0.1");
        assert_eq!(resolve("10.0.0.1", &[b""]), "10.0.0.1");
        // Bytes that are not text spoil their own hop only.
        assert_eq!(resolve("10.0.0.1", &[b"\xff\xfe, 203.0.113.9"]), "203.0.113.9");
        assert_eq!(resolve("10.0.0.1", &[b"1.1.1.1, \xff"]), "10.0.0.1");
    }

    #[test]
    fn ipv4_mapped_addresses_are_ipv4() {
        assert_eq!(resolve("::ffff:10.0.0.1", &[b"::ffff:203.0.113.9"]), "203.0.113.9");
        assert_eq!(resolve("::ffff:203.0.113.9", &[b"1.1.1.1"]), "203.0.113.9");
        assert_eq!(resolve("10.0.0.1", &[b"203.0.113.9, ::ffff:10.0.0.2"]), "203.0.113.9");
        let mapped = trusted(&["::ffff:10.0.0.0/104"]).unwrap();
        assert!(mapped.contains(&"10.1.2.3".parse().unwrap()));
        assert!(!mapped.contains(&"11.0.0.1".parse().unwrap()));
    }

    #[test]
    fn hops_may_carry_a_port() {
        assert_eq!(resolve("10.0.0.1", &[b"203.0.113.9:4711"]), "203.0.113.9");
        assert_eq!(resolve("10.0.0.1", &[b"[2001:db8::7]:4711"]), "2001:db8::7");
    }

    #[test]
    fn buckets() {
        let bucket = |ip: &str| ip_bucket(ip.parse().unwrap());
        assert_eq!(bucket("203.0.113.9"), "203.0.113.9");
        assert_eq!(bucket("::ffff:203.0.113.9"), "203.0.113.9");
        assert_eq!(bucket("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_eq!(bucket("2001:db8:1:2:aaaa::1"), bucket("2001:db8:1:2:bbbb::9"));
        assert_ne!(bucket("2001:db8:1:2::1"), bucket("2001:db8:1:3::1"));
    }

    #[test]
    fn trusted_proxies_parsing() {
        assert!(trusted(&[]).is_ok());
        let ok = trusted(&["172.30.0.10", "172.16.5.4/12", "::1", "fd00::/8"]).unwrap();
        assert!(ok.contains(&"172.30.0.10".parse().unwrap()));
        assert!(ok.contains(&"172.31.255.1".parse().unwrap()));
        assert!(!ok.contains(&"172.32.0.1".parse().unwrap()));
        for bad in ["traefik", "10.0.0.0/33", "10.0.0", "10.0.0.1 10.0.0.2", "0.0.0.0/0", "::/0", "::ffff:0.0.0.0/96"] {
            assert!(trusted(&[bad]).is_err(), "{bad}");
        }
    }
}
