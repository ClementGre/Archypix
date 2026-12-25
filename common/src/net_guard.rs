//! Which addresses a server may contact on behalf of someone else (doc/features/07_security_audit.md §2.13).

use crate::ip_net::parse_nets;
use ipnet::IpNet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

/// Lets public addresses through, and the private networks the operator listed.
#[derive(Clone, Debug, Default)]
pub struct AddressGuard(Arc<[IpNet]>);

impl AddressGuard {
    /// `entries` are IPs and CIDRs; `setting` names them in the error.
    pub fn parse(setting: &str, entries: &[String]) -> Result<Self, String> {
        parse_nets(setting, entries).map(|nets| Self(nets.into()))
    }

    pub fn allows(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        is_public(ip) || self.0.iter().any(|net| net.contains(&ip))
    }
}

/// Whether `ip` is a globally routable unicast address.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224 // multicast, reserved, broadcast
        || (a == 100 && (64..128).contains(&b)) // carrier-grade NAT
        || (a == 192 && b == 0 && c == 0) // IETF protocol assignments
        || (a == 198 && (b == 18 || b == 19))) // benchmarking
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let embedded = |hi: u16, lo: u16| {
        let ([a, b], [c, d]) = (hi.to_be_bytes(), lo.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    match s {
        // NAT64 and 6to4 reach the IPv4 address they embed.
        [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => embedded(hi, lo),
        [0x2002, hi, lo, ..] => embedded(hi, lo),
        // IETF protocol assignments (Teredo, ORCHID…) and documentation.
        [0x2001, 0..=0x1ff, ..] | [0x2001, 0xdb8, ..] | [0x3fff, 0..=0xfff, ..] => false,
        // Global unicast; everything else is loopback, link-local, unique-local, multicast or reserved.
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard(entries: &[&str]) -> AddressGuard {
        let entries: Vec<String> = entries.iter().map(|e| e.to_string()).collect();
        AddressGuard::parse("NETS", &entries).unwrap()
    }

    #[test]
    fn only_public_addresses_pass() {
        let g = guard(&[]);
        for ip in ["1.1.1.1", "172.32.0.1", "100.128.0.1", "2606:4700::1111", "64:ff9b::101:101"] {
            assert!(g.allows(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "0.0.0.0", "10.0.0.1", "100.64.0.1", "127.0.0.1", "169.254.169.254", "172.16.0.1",
            "192.0.0.1", "192.168.1.1", "198.18.0.1", "224.0.0.1", "255.255.255.255", "::", "::1",
            "::ffff:127.0.0.1", "::127.0.0.1", "64:ff9b::a00:1", "64:ff9b:1::1", "2002:7f00:1::",
            "2001::1", "2001:db8::1", "fc00::1", "fd12::1", "fe80::1", "fec0::1", "ff02::1",
        ] {
            assert!(!g.allows(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn listed_networks_pass() {
        let g = guard(&["172.30.0.10", "fd00::/8", "::ffff:10.0.0.0/104"]);
        for ip in ["172.30.0.10", "::ffff:172.30.0.10", "fd12::1", "10.1.2.3"] {
            assert!(g.allows(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["172.30.0.11", "127.0.0.1", "fe80::1"] {
            assert!(!g.allows(ip.parse().unwrap()), "{ip}");
        }
        assert!(AddressGuard::parse("NETS", &["lan".to_string()]).unwrap_err().contains("NETS"));
    }
}
