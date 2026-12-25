//! IP networks in settings.

use ipnet::{IpNet, Ipv4Net};
use std::net::IpAddr;

/// Parse a list of IPs and CIDRs. IPv4-mapped networks become plain IPv4: compare canonical addresses.
pub fn parse_nets(setting: &str, entries: &[String]) -> Result<Vec<IpNet>, String> {
    entries
        .iter()
        .map(|entry| {
            entry
                .parse::<IpNet>()
                .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                .map(canonical_net)
                .map_err(|_| format!("{setting}: {entry:?} is not an IP or a CIDR"))
        })
        .collect()
}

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
