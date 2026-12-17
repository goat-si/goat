//! Peer records and the response parser (`pen/internal/mdns/discovery.go:100-330`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use tokio::time::Instant;

use super::wire::{
    MAX_TXT_BYTES, MAX_TXT_RECORDS, SERVICE_TYPE, SrvData, TYPE_A, TYPE_AAAA, TYPE_PTR, TYPE_SRV,
    TYPE_TXT, WireError, decode_message, normalize_name,
};
use crate::directaddrs::lossy;

/// Caps accepted record TTLs (240 s) so a peer cannot pin cache entries with TTL 0xFFFFFFFF.
pub const MAX_TTL: u32 = 2 * super::wire::DEFAULT_TTL;
/// The most distinct peers a `Cache` holds.
pub const MAX_CACHED_PEERS: usize = 256;
/// The most addresses kept per peer.
pub const MAX_ADDRS_PER_PEER: usize = 8;
/// The most capability tokens kept per peer.
pub const MAX_CAPS_PER_PEER: usize = 16;

const IPV4_METADATA: Ipv4Addr = Ipv4Addr::new(169, 254, 169, 254);
const IPV6_METADATA: Ipv6Addr = Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254);

/// A Pen 2 node advertised or discovered over LAN mDNS (`discovery.go:100`).
///
/// Go keeps TXT-derived strings as raw bytes; here an invalid UTF-8 byte becomes one U+FFFD, which is what Go's JSON
/// output of the same record shows. Two peers whose TXT values differ only in invalid bytes are the one place the two
/// can differ (they share a cache key here).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub instance: String,
    pub node_id: String,
    pub mesh_id: String,
    pub host_name: String,
    pub port: u16,
    pub version: String,
    pub caps: Vec<String>,
    pub addresses: Vec<IpAddr>,
    pub txt: BTreeMap<String, String>,
    pub ttl: u32,
    /// When a parser or cache last saw the record; `None` for a record built locally.
    pub observed_at: Option<Instant>,
}

fn unmap(addr: IpAddr) -> IpAddr {
    addr.to_canonical()
}

/// Whether addr is safe to cache and dial: IPv4-mapped IPv6 is unmapped first; unspecified, 0.0.0.0/8, loopback,
/// multicast, broadcast and cloud metadata addresses are refused (`discovery.go:44`).
pub fn is_valid_peer_addr(addr: IpAddr) -> bool {
    let addr = unmap(addr);
    if addr.is_unspecified() || addr.is_loopback() || addr.is_multicast() {
        return false;
    }
    match addr {
        IpAddr::V4(v4) => v4.octets()[0] != 0 && v4 != Ipv4Addr::BROADCAST && v4 != IPV4_METADATA,
        IpAddr::V6(v6) => v6 != IPV6_METADATA,
    }
}

/// Whether a UDP source IP is structurally valid for RFC 6762 §6.7 / §11 handling; unlike `is_valid_peer_addr`,
/// loopback is allowed (on-link prefixes decide) (`discovery.go:70`).
pub(crate) fn is_valid_source_ip(addr: IpAddr) -> bool {
    let addr = unmap(addr);
    if addr.is_unspecified() || addr.is_multicast() {
        return false;
    }
    match addr {
        IpAddr::V4(v4) => v4.octets()[0] != 0 && v4 != Ipv4Addr::BROADCAST && v4 != IPV4_METADATA,
        IpAddr::V6(v6) => v6 != IPV6_METADATA,
    }
}

/// Extracts the peer records for service from an mDNS response (`discovery.go:125`). A query yields no records.
/// Goodbyes come back with TTL 0 so a cache can start their hold.
pub fn parse_response(pkt: &[u8], service: &str, now: Instant) -> Result<Vec<Record>, WireError> {
    let msg = decode_message(pkt)?;
    if !msg.is_response() {
        return Ok(Vec::new());
    }
    let service = if service.trim().is_empty() {
        SERVICE_TYPE
    } else {
        service
    };
    let want_svc = normalize_name(service);
    let suffix = format!(".{want_svc}");

    let mut ptr_instances: HashMap<String, u32> = HashMap::new();
    let mut srvs: HashMap<String, (SrvData, u32)> = HashMap::new();
    let mut txts: HashMap<String, (Vec<Vec<u8>>, u32)> = HashMap::new();
    let mut host_addrs: HashMap<String, Vec<IpAddr>> = HashMap::new();
    let mut host_saw_any: HashMap<String, bool> = HashMap::new();

    for rr in msg
        .answers
        .iter()
        .chain(&msg.authorities)
        .chain(&msg.additionals)
    {
        let name = normalize_name(&rr.name);
        match rr.rtype {
            TYPE_PTR if name == want_svc && !rr.target.is_empty() => {
                let inst = normalize_name(&rr.target);
                let e = ptr_instances.entry(inst).or_insert(rr.ttl);
                if rr.ttl < *e {
                    *e = rr.ttl;
                }
            }
            TYPE_SRV => {
                if let Some(srv) = &rr.srv
                    && name.ends_with(&suffix)
                {
                    srvs.insert(name, (srv.clone(), rr.ttl));
                }
            }
            TYPE_TXT if name.ends_with(&suffix) => {
                txts.insert(name, (rr.txt.clone(), rr.ttl));
            }
            TYPE_A | TYPE_AAAA => {
                if let (Some(addr), true) = (rr.addr, rr.ttl > 0) {
                    host_saw_any.insert(name.clone(), true);
                    let addr = unmap(addr);
                    let list = host_addrs.entry(name).or_default();
                    if is_valid_peer_addr(addr)
                        && list.len() < MAX_ADDRS_PER_PEER
                        && !list.contains(&addr)
                    {
                        list.push(addr);
                    }
                }
            }
            _ => {}
        }
    }

    let instances: BTreeSet<&String> = ptr_instances
        .keys()
        .chain(srvs.keys())
        .chain(txts.keys())
        .collect();
    let mut records = Vec::with_capacity(instances.len());
    for full in instances {
        let short = full.strip_suffix(suffix.as_str()).unwrap_or(full);
        let mut rec = Record {
            instance: short.to_owned(),
            observed_at: Some(now),
            ..Default::default()
        };
        let mut min_ttl: Option<u32> = None;
        let mut apply = |t: u32| {
            if min_ttl.is_none_or(|m| t < m) {
                min_ttl = Some(t);
            }
        };
        if let Some(&t) = ptr_instances.get(full) {
            apply(t);
        }
        let mut has_srv = false;
        if let Some((srv, t)) = srvs.get(full) {
            has_srv = true;
            apply(*t);
            rec.host_name = normalize_name(&srv.target);
            rec.port = srv.port;
            if let Some(addrs) = host_addrs.get(&rec.host_name).filter(|a| !a.is_empty()) {
                rec.addresses = addrs.clone();
            }
        }
        if let Some((values, t)) = txts.get(full) {
            apply(*t);
            parse_txt_into_record(values, &mut rec);
        }
        if let Some(t) = min_ttl {
            rec.ttl = t.min(MAX_TTL);
        }
        // A packet that carried A/AAAA records for this host, all of them invalid, is a poisoned address update.
        if rec.ttl > 0
            && has_srv
            && host_saw_any.get(&rec.host_name).copied().unwrap_or(false)
            && rec.addresses.is_empty()
        {
            continue;
        }
        // A goodbye, or at least SRV or node metadata.
        if rec.ttl == 0 || rec.port > 0 || !rec.node_id.is_empty() {
            records.push(rec);
        }
    }
    Ok(records)
}

/// Applies TXT strings to rec, within `MAX_TXT_RECORDS` and `MAX_TXT_BYTES` counted on the raw bytes
/// (`discovery.go:274`).
fn parse_txt_into_record(entries: &[Vec<u8>], rec: &mut Record) {
    let mut total = 0;
    for entry in entries {
        if rec.txt.len() >= MAX_TXT_RECORDS || total + entry.len() > MAX_TXT_BYTES {
            break;
        }
        let (k, v, has_eq) = match entry.iter().position(|&b| b == b'=') {
            Some(i) => (&entry[..i], &entry[i + 1..], true),
            None => (&entry[..], &[][..], false),
        };
        if k.is_empty() {
            continue;
        }
        total += entry.len();
        let k = lossy(k);
        if !has_eq {
            rec.txt.insert(k, String::new());
            continue;
        }
        let v = lossy(v);
        match k.as_str() {
            "node" => rec.node_id = v.clone(),
            "mesh" => rec.mesh_id = v.clone(),
            "ver" => rec.version = v.clone(),
            "caps" => {
                rec.caps = v
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .take(MAX_CAPS_PER_PEER)
                    .map(str::to_owned)
                    .collect();
            }
            _ => {}
        }
        rec.txt.insert(k, v);
    }
}
