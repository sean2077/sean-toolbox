//! IPv4 and IPv6 CIDR subnet calculator.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubnetRow {
    pub label: &'static str,
    pub value: String,
}

pub fn calculate_subnet(input: &str) -> Result<Vec<SubnetRow>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter an IP or CIDR such as 192.168.1.10/24".into());
    }
    let (ip_part, prefix_part) = match trimmed.split_once('/') {
        Some((ip, prefix)) => (ip.trim(), Some(prefix.trim())),
        None => (trimmed, None),
    };
    let addr: IpAddr = ip_part
        .parse()
        .map_err(|_| format!("Invalid IP address: {ip_part}"))?;

    match addr {
        IpAddr::V4(v4) => {
            let prefix = match prefix_part {
                Some(p) => p
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid IPv4 prefix length: {p}"))?,
                None => 32,
            };
            if prefix > 32 {
                return Err("IPv4 prefix length must be between 0 and 32".into());
            }
            Ok(ipv4_rows(v4, prefix))
        }
        IpAddr::V6(v6) => {
            let prefix = match prefix_part {
                Some(p) => p
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid IPv6 prefix length: {p}"))?,
                None => 128,
            };
            if prefix > 128 {
                return Err("IPv6 prefix length must be between 0 and 128".into());
            }
            Ok(ipv6_rows(v6, prefix))
        }
    }
}

fn ipv4_rows(addr: Ipv4Addr, prefix: u32) -> Vec<SubnetRow> {
    let ip = u32::from(addr);
    let mask = if prefix == 0 {
        0
    } else {
        !0u32 << (32 - prefix)
    };
    let wildcard = !mask;
    let network = ip & mask;
    let broadcast = network | wildcard;
    let total = 1u64 << (32 - prefix);
    let (first, last, usable) = match prefix {
        32 => (network, network, 1u64),
        31 => (network, broadcast, 2u64),
        _ => (network + 1, broadcast - 1, total - 2),
    };
    let scope = if addr.is_private() {
        "Private (RFC 1918)"
    } else if addr.is_loopback() {
        "Loopback"
    } else if addr.is_link_local() {
        "Link-Local"
    } else if addr.is_multicast() {
        "Multicast"
    } else if addr.is_broadcast() {
        "Broadcast"
    } else {
        "Public / Global"
    };
    let binary = addr
        .octets()
        .iter()
        .map(|o| format!("{o:08b}"))
        .collect::<Vec<_>>()
        .join(".");

    vec![
        SubnetRow {
            label: "CIDR",
            value: format!("{}/{prefix}", Ipv4Addr::from(network)),
        },
        SubnetRow {
            label: "Network",
            value: Ipv4Addr::from(network).to_string(),
        },
        SubnetRow {
            label: "Broadcast",
            value: Ipv4Addr::from(broadcast).to_string(),
        },
        SubnetRow {
            label: "Netmask",
            value: Ipv4Addr::from(mask).to_string(),
        },
        SubnetRow {
            label: "Wildcard",
            value: Ipv4Addr::from(wildcard).to_string(),
        },
        SubnetRow {
            label: "Host Range",
            value: format!("{} - {}", Ipv4Addr::from(first), Ipv4Addr::from(last)),
        },
        SubnetRow {
            label: "Usable / Total",
            value: format!("{usable} / {total}"),
        },
        SubnetRow {
            label: "Scope",
            value: scope.into(),
        },
        SubnetRow {
            label: "Binary",
            value: binary,
        },
    ]
}

fn ipv6_rows(addr: Ipv6Addr, prefix: u32) -> Vec<SubnetRow> {
    let ip = u128::from(addr);
    let mask = if prefix == 0 {
        0
    } else {
        !0u128 << (128 - prefix)
    };
    let network = ip & mask;
    let last = network | !mask;
    let total = if prefix == 0 {
        "2^128".to_string()
    } else {
        format!("2^{}", 128 - prefix)
    };
    let scope = if addr.is_loopback() {
        "Loopback"
    } else if addr.is_unicast_link_local() {
        "Link-Local"
    } else if addr.is_unique_local() {
        "Unique Local (ULA)"
    } else if addr.is_multicast() {
        "Multicast"
    } else {
        "Global Unicast"
    };

    vec![
        SubnetRow {
            label: "CIDR",
            value: format!("{}/{prefix}", Ipv6Addr::from(network)),
        },
        SubnetRow {
            label: "Network",
            value: Ipv6Addr::from(network).to_string(),
        },
        SubnetRow {
            label: "Last Address",
            value: Ipv6Addr::from(last).to_string(),
        },
        SubnetRow {
            label: "Prefix Mask",
            value: Ipv6Addr::from(mask).to_string(),
        },
        SubnetRow {
            label: "Addresses",
            value: total,
        },
        SubnetRow {
            label: "Scope",
            value: scope.into(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculates_ipv4_and_ipv6_subnets() {
        let v4 = calculate_subnet("192.168.1.42/24").unwrap();
        assert_eq!(v4[1].value, "192.168.1.0");
        assert_eq!(v4[2].value, "192.168.1.255");
        assert_eq!(v4[3].value, "255.255.255.0");
        assert_eq!(v4[6].value, "254 / 256");

        let v6 = calculate_subnet("2001:db8::42/64").unwrap();
        assert_eq!(v6[1].value, "2001:db8::");
    }
}
