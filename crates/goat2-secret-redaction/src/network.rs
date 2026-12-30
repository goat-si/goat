//! Addresses no agent page may reach: packages/secret-redaction/network-ranges.json.
use std::net::IpAddr;
use std::sync::LazyLock;

use serde::Deserialize;

const NETWORK_RANGES_JSON: &str =
    include_str!("../../../packages/secret-redaction/network-ranges.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressRange {
    /// In no listed range. A mapped, NAT64 or 6to4 address counts as public here: judge the address inside it.
    Public,
    Loopback,
    NonPublic,
}

#[derive(Deserialize)]
struct Tables<T> {
    ipv4: Family<T>,
    ipv6: Family<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Family<T> {
    loopback: Vec<T>,
    metadata: Vec<T>,
    non_public: Vec<T>,
}

/// A network's leading bits, as the low end of a u128, and how many low bits are free.
#[derive(Deserialize)]
#[serde(try_from = "String")]
struct Network {
    prefix: u128,
    free_bits: u32,
}

/// The address as a number and its width in bits.
fn bits_of(ip: IpAddr) -> (u128, u32) {
    match ip {
        IpAddr::V4(v4) => (u128::from(v4.to_bits()), 32),
        IpAddr::V6(v6) => (v6.to_bits(), 128),
    }
}

impl TryFrom<String> for Network {
    type Error = String;

    fn try_from(range: String) -> Result<Self, String> {
        let parsed = range.split_once('/').and_then(|(network, length)| {
            let (bits, width) = bits_of(network.parse().ok()?);
            let free_bits = width.checked_sub(length.parse().ok()?)?;
            let prefix = bits.checked_shr(free_bits)?;
            Some(Self { prefix, free_bits })
        });
        parsed.ok_or_else(|| format!("unreadable network range {range}"))
    }
}

static TABLES: LazyLock<Tables<Network>> =
    LazyLock::new(|| match serde_json::from_str(NETWORK_RANGES_JSON) {
        Ok(parsed) => parsed,
        Err(err) => panic!("network-ranges.json is valid: {err}"),
    });

pub fn address_range(ip: IpAddr) -> AddressRange {
    let family = if ip.is_ipv4() {
        &TABLES.ipv4
    } else {
        &TABLES.ipv6
    };
    let (bits, _) = bits_of(ip);
    let is_in = |networks: &[Network]| {
        networks
            .iter()
            .any(|network| bits >> network.free_bits == network.prefix)
    };
    if is_in(&family.loopback) {
        AddressRange::Loopback
    } else if is_in(&family.metadata) || is_in(&family.non_public) {
        AddressRange::NonPublic
    } else {
        AddressRange::Public
    }
}
