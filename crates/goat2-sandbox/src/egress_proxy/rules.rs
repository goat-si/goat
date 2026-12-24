//! Which hosts, ports and addresses the egress proxy may connect to.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, validate_allowlist_host};

/// The host a client asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetHost {
    /// A lower-case DNS name without a trailing dot.
    Name(String),
    Address(IpAddr),
}

/// A host and port a client asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: TargetHost,
    pub port: u16,
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.host {
            TargetHost::Name(name) => write!(f, "{name}:{}", self.port),
            TargetHost::Address(IpAddr::V4(ip)) => write!(f, "{ip}:{}", self.port),
            TargetHost::Address(IpAddr::V6(ip)) => write!(f, "[{ip}]:{}", self.port),
        }
    }
}

/// The checked form of [NetworkPolicy::Allowlist].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressRules {
    names: BTreeSet<String>,
    /// ".example.com" for "*.example.com".
    suffixes: BTreeSet<String>,
    addresses: BTreeSet<IpAddr>,
    ports: BTreeSet<u16>,
}

impl EgressRules {
    /// The rules of an allowlist policy. An address no rule may ever open is an error: listing it does not
    /// override the refused ranges.
    pub fn from_policy(network: &NetworkPolicy) -> Result<Self, SandboxError> {
        let NetworkPolicy::Allowlist { hosts, ports } = network else {
            return Err(invalid("the egress proxy needs network mode allowlist"));
        };
        let mut rules = Self {
            names: BTreeSet::new(),
            suffixes: BTreeSet::new(),
            addresses: BTreeSet::new(),
            ports: ports.iter().copied().collect(),
        };
        for host in hosts {
            validate_allowlist_host(host)?;
            if let Some(parent) = host.strip_prefix("*.") {
                rules
                    .suffixes
                    .insert(format!(".{}", parent.to_ascii_lowercase()));
                continue;
            }
            match parse_host(host) {
                Some(TargetHost::Name(name)) => {
                    rules.names.insert(name);
                }
                Some(TargetHost::Address(ip)) if is_public_address(ip) => {
                    rules.addresses.insert(ip);
                }
                Some(TargetHost::Address(_)) => {
                    return Err(invalid(&format!(
                        "allowlist host {host:?} is a private, local or reserved address and can never be opened"
                    )));
                }
                None => {
                    return Err(invalid(&format!(
                        "allowlist host {host:?} is neither a host name nor an address"
                    )));
                }
            }
        }
        if rules.ports.is_empty() || rules.ports.contains(&0) {
            return Err(invalid("an allowlist needs ports, none of them 0"));
        }
        Ok(rules)
    }

    /// Whether the policy names this host and this port.
    pub fn allows(&self, target: &Target) -> bool {
        self.ports.contains(&target.port)
            && match &target.host {
                TargetHost::Address(ip) => self.addresses.contains(ip),
                TargetHost::Name(name) => {
                    self.names.contains(name)
                        || name
                            .match_indices('.')
                            .any(|(dot, _)| dot > 0 && self.suffixes.contains(&name[dot..]))
                }
            }
    }
}

fn invalid(detail: &str) -> SandboxError {
    SandboxError::InvalidNetworkPolicy(detail.to_owned())
}

/// A host name or address as a client may write it. None for anything a resolver could read differently
/// than this function does, such as "127.1" or "0x7f000001".
pub fn parse_host(raw: &str) -> Option<TargetHost> {
    if let Some(inner) = raw.strip_prefix('[') {
        let ip: Ipv6Addr = inner.strip_suffix(']')?.parse().ok()?;
        return Some(TargetHost::Address(IpAddr::V6(ip).to_canonical()));
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Some(TargetHost::Address(ip.to_canonical()));
    }
    let name = raw.strip_suffix('.').unwrap_or(raw);
    if name.starts_with('*') || validate_allowlist_host(name).is_err() {
        return None;
    }
    let name = name.to_ascii_lowercase();
    let last = name.rsplit('.').next().unwrap_or_default();
    if last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x") {
        return None;
    }
    Some(TargetHost::Name(name))
}

/// "host:port", or "host" where the scheme has a default port.
pub fn parse_authority(raw: &str, default_port: Option<u16>) -> Option<Target> {
    let split = if raw.starts_with('[') {
        let end = raw.find(']')? + 1;
        (&raw[..end], &raw[end..])
    } else {
        raw.find(':').map_or((raw, ""), |at| raw.split_at(at))
    };
    let port = match split.1.strip_prefix(':') {
        Some(digits) => {
            if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            digits.parse().ok().filter(|port| *port != 0)?
        }
        None if split.1.is_empty() => default_port?,
        None => return None,
    };
    // Without brackets an IPv6 address was cut at its first colon and is no host here.
    let host = parse_host(split.0)?;
    Some(Target { host, port })
}

/// Whether an address is on the public internet. Everything that is not known to be public is refused.
pub fn is_public_address(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

/// IANA special-purpose blocks that are not globally reachable, multicast and reserved space, and the
/// public address one cloud answers its instance metadata on.
const REFUSED_V4: &[(Ipv4Addr, u8)] = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 3),
    (Ipv4Addr::new(168, 63, 129, 16), 32),
];

fn is_public_v4(ip: Ipv4Addr) -> bool {
    !REFUSED_V4
        .iter()
        .any(|(net, bits)| (u32::from(ip) ^ u32::from(*net)) >> (32 - u32::from(*bits)) == 0)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    // NAT64 carries an IPv4 address in its last 32 bits.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return is_public_v4(Ipv4Addr::new(a, b, c, d));
    }
    s[0] & 0xe000 == 0x2000 // 2000::/3, all that is assigned as global unicast
        && !(s[0] == 0x2001 && s[1] < 0x0200) // 2001::/23, protocol assignments and Teredo
        && !(s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        && s[0] != 0x2002 // 6to4
        && !(s[0] == 0x3fff && s[1] < 0x1000) // documentation
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
