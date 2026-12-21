use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CidrNet {
    V4 { network: u32, mask: u32 },
    V6 { network: u128, mask: u128 },
}

impl CidrNet {
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (ip_str, prefix_opt) = match trimmed.split_once('/') {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (trimmed, None),
        };
        let ip: IpAddr = ip_str.parse().ok()?;
        match ip {
            IpAddr::V4(v4) => {
                let prefix: u32 = match prefix_opt {
                    Some(p) => p.parse().ok()?,
                    None => 32,
                };
                if prefix > 32 {
                    return None;
                }
                let mask = if prefix == 0 {
                    0u32
                } else {
                    !0u32 << (32 - prefix)
                };
                Some(Self::V4 {
                    network: u32::from(v4) & mask,
                    mask,
                })
            }
            IpAddr::V6(v6) => {
                let prefix: u32 = match prefix_opt {
                    Some(p) => p.parse().ok()?,
                    None => 128,
                };
                if prefix > 128 {
                    return None;
                }
                let mask = if prefix == 0 {
                    0u128
                } else {
                    !0u128 << (128 - prefix)
                };
                Some(Self::V6 {
                    network: u128::from(v6) & mask,
                    mask,
                })
            }
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let canonical = ip.to_canonical();
        match (self, canonical) {
            (Self::V4 { network, mask }, IpAddr::V4(v4)) => (u32::from(v4) & *mask) == *network,
            (Self::V6 { network, mask }, IpAddr::V6(v6)) => (u128::from(v6) & *mask) == *network,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CidrList {
    nets: Vec<CidrNet>,
    raw: String,
}

impl CidrList {
    pub fn parse_csv(csv: &str) -> Self {
        let nets = csv
            .split([',', '\n', ';', ' '])
            .filter_map(CidrNet::parse)
            .collect();
        Self {
            nets,
            raw: csv.trim().to_string(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nets.is_empty()
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        self.nets.iter().any(|n| n.contains(ip))
    }
}

pub fn is_loopback_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || v4 == Ipv4Addr::LOCALHOST,
        IpAddr::V6(v6) => v6.is_loopback() || v6 == Ipv6Addr::LOCALHOST,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_lan_and_tailscale_cidrs() {
        let list = CidrList::parse_csv(
            "127.0.0.0/8,::1/128,192.168.1.0/24,100.64.0.0/10,fd7a:115c:a1e0::/48",
        );

        // LAN IPv4 + IPv4-mapped IPv6
        assert!(list.contains("192.168.1.42".parse().unwrap()));
        assert!(list.contains("::ffff:192.168.1.42".parse().unwrap()));
        assert!(!list.contains("192.168.2.1".parse().unwrap()));

        // Tailscale IPv4 CGNAT (100.64.0.0 - 100.127.255.255)
        assert!(list.contains("100.64.0.42".parse().unwrap()));
        assert!(list.contains("::ffff:100.64.0.1".parse().unwrap()));
        assert!(!list.contains("100.128.0.1".parse().unwrap()));

        // Tailscale IPv6 ULA
        assert!(list.contains("fd7a:115c:a1e0::1".parse().unwrap()));
        assert!(!list.contains("2001:db8::1".parse().unwrap()));

        // Public IP rejected
        assert!(!list.contains("8.8.8.8".parse().unwrap()));
    }
}
