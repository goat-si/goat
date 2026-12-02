//! Pen 2 LAN mDNS DNS-SD client discovery bridge for `_pen._tcp.local.`.
//!
//! Wire-compatible with `pen/internal/mdns` (RFC 6762 / RFC 6763 subset: PTR, SRV, TXT, A, AAAA)
//! with strict packet bounds checks and DNS compression-pointer cycle detection.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4};
use std::pin::Pin;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;

/// Canonical DNS-SD service name for Pen 2 LAN peers.
pub const MDNS_SERVICE_TYPE: &str = "_pen._tcp.local.";
/// Standard mDNS UDP port.
pub const MDNS_PORT: u16 = 5353;
/// Standard IPv4 mDNS multicast group address.
pub const MDNS_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// Default TTL advertised for mDNS records (seconds).
pub const DEFAULT_TTL_SECS: u32 = 120;

const DNS_HEADER_SIZE: usize = 12;
const MAX_LABEL_LEN: usize = 63;
const MAX_NAME_LEN: usize = 255;
const MAX_POINTER_JUMPS: usize = 16;
const MAX_RECORDS: usize = 128;

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_AAAA: u16 = 28;
const TYPE_SRV: u16 = 33;

const CLASS_IN: u16 = 1;
const CLASS_CACHE_FLUSH: u16 = 0x8001;

const FLAG_RESPONSE: u16 = 0x8000;
const FLAG_AUTH: u16 = 0x0400;

/// Errors returned while encoding, decoding, or transporting mDNS packets.
#[derive(Debug, thiserror::Error)]
pub enum MdnsError {
    #[error("mDNS packet is truncated")]
    PacketTooShort,
    #[error("invalid DNS name: {0}")]
    InvalidName(String),
    #[error("DNS label exceeds 63 bytes")]
    LabelTooLong,
    #[error("DNS name exceeds 255 bytes")]
    NameTooLong,
    #[error("DNS compression pointer loop detected")]
    CompressionLoop,
    #[error("DNS compression pointer out of bounds")]
    CompressionOutOfBounds,
    #[error("malformed DNS resource record: {0}")]
    MalformedRecord(String),
    #[error("DNS record count exceeds safety cap")]
    RecordCountTooHigh,
    #[error("mDNS transport I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// A Pen 2 peer discovered over LAN mDNS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub node_id: String,
    pub mesh_id: String,
    pub instance_name: String,
    pub host: String,
    pub port: u16,
    pub addrs: Vec<IpAddr>,
    pub version: String,
    pub txt: BTreeMap<String, String>,
    pub observed_at: Instant,
    pub ttl: Duration,
}

impl DiscoveredPeer {
    /// Returns true when this record is an RFC 6762 goodbye (`TTL == 0`).
    pub fn is_goodbye(&self) -> bool {
        self.ttl.is_zero()
    }

    /// Returns true if the record has expired at `now`.
    pub fn is_expired(&self, now: Instant) -> bool {
        self.ttl.is_zero() || now.saturating_duration_since(self.observed_at) >= self.ttl
    }
}

/// Cache of discovered LAN peers supporting deduplication, TTL expiry, goodbye eviction,
/// and mesh filtering.
#[derive(Debug, Default, Clone)]
pub struct DiscoveryCache {
    entries: BTreeMap<String, DiscoveredPeer>,
}

impl DiscoveryCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn key_for(peer: &DiscoveredPeer) -> String {
        if !peer.instance_name.is_empty() {
            peer.instance_name.to_ascii_lowercase()
        } else {
            peer.node_id.to_ascii_lowercase()
        }
    }

    /// Inserts or updates a peer. A goodbye record (`ttl == 0`) immediately evicts the peer.
    /// Returns `true` if the cache state changed.
    pub fn upsert(&mut self, mut peer: DiscoveredPeer) -> bool {
        let key = Self::key_for(&peer);
        if key.is_empty() {
            return false;
        }
        if peer.is_goodbye() {
            return self.entries.remove(&key).is_some();
        }

        if let Some(existing) = self.entries.get(&key) {
            if peer.host.is_empty() {
                peer.host = existing.host.clone();
            }
            if peer.port == 0 {
                peer.port = existing.port;
            }
            if peer.node_id.is_empty() {
                peer.node_id = existing.node_id.clone();
            }
            if peer.mesh_id.is_empty() {
                peer.mesh_id = existing.mesh_id.clone();
            }
            if peer.version.is_empty() {
                peer.version = existing.version.clone();
            }
            if peer.addrs.is_empty() {
                peer.addrs = existing.addrs.clone();
            }
        }

        self.entries.insert(key, peer);
        true
    }

    /// Removes all peers whose TTL has elapsed as of `now`. Returns the number evicted.
    pub fn prune_expired(&mut self, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, peer| !peer.is_expired(now));
        before - self.entries.len()
    }

    /// Removes a cached peer by instance name.
    pub fn remove_instance(&mut self, instance_name: &str) -> bool {
        self.entries
            .remove(&instance_name.to_ascii_lowercase())
            .is_some()
    }

    /// Prunes expired peers and returns active peers, optionally filtered by `mesh_id`.
    pub fn peers(&mut self, now: Instant, mesh_filter: Option<&str>) -> Vec<DiscoveredPeer> {
        self.prune_expired(now);
        self.entries
            .values()
            .filter(|peer| mesh_filter.is_none_or(|mesh| peer.mesh_id == mesh))
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Normalizes a DNS name to lowercase with a trailing dot.
pub fn normalize_dns_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." {
        return ".".to_owned();
    }
    let mut lower = trimmed.to_ascii_lowercase();
    if !lower.ends_with('.') {
        lower.push('.');
    }
    lower
}

fn full_instance_name(instance: &str, service: &str) -> String {
    let svc = normalize_dns_name(service);
    let inst = instance.trim();
    if inst.is_empty() {
        return svc;
    }
    let lower = inst.to_ascii_lowercase();
    let suffix = format!(".{svc}");
    if lower.ends_with(&suffix) || format!("{lower}.").ends_with(&suffix) {
        normalize_dns_name(inst)
    } else {
        format!("{}.{svc}", inst.trim_end_matches('.'))
    }
}

/// Encodes a domain name as uncompressed DNS wire labels.
pub fn encode_dns_name(name: &str) -> Result<Vec<u8>, MdnsError> {
    if name.is_empty() || name == "." {
        return Ok(vec![0]);
    }
    let trimmed = name.trim_end_matches('.');
    if trimmed.is_empty() {
        return Ok(vec![0]);
    }
    let mut out = Vec::with_capacity(trimmed.len() + 2);
    for label in trimmed.split('.') {
        if label.is_empty() {
            return Err(MdnsError::InvalidName(name.to_owned()));
        }
        if label.len() > MAX_LABEL_LEN {
            return Err(MdnsError::LabelTooLong);
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    if out.len() > MAX_NAME_LEN {
        return Err(MdnsError::NameTooLong);
    }
    Ok(out)
}

/// Decodes a DNS wire name at `offset`, supporting compression pointers with cycle protection.
pub fn decode_dns_name(packet: &[u8], offset: usize) -> Result<(String, usize), MdnsError> {
    if offset >= packet.len() {
        return Err(MdnsError::PacketTooShort);
    }

    let mut labels: Vec<String> = Vec::new();
    let mut visited: HashSet<usize> = HashSet::new();
    let mut pos = offset;
    let mut next_pos = 0usize;
    let mut jumped = false;
    let mut jumps = 0usize;
    let mut total_wire_len = 0usize;

    loop {
        if pos >= packet.len() {
            return Err(MdnsError::PacketTooShort);
        }
        let len_byte = packet[pos];
        if len_byte == 0 {
            if !jumped {
                next_pos = pos + 1;
            }
            total_wire_len += 1;
            if total_wire_len > MAX_NAME_LEN {
                return Err(MdnsError::NameTooLong);
            }
            break;
        }

        // Compression pointer (top two bits = 0b11).
        if len_byte & 0xC0 == 0xC0 {
            if pos + 1 >= packet.len() {
                return Err(MdnsError::PacketTooShort);
            }
            let ptr = (usize::from(len_byte & 0x3F) << 8) | usize::from(packet[pos + 1]);
            if ptr >= packet.len() {
                return Err(MdnsError::CompressionOutOfBounds);
            }
            if !visited.insert(pos) || ptr == pos {
                return Err(MdnsError::CompressionLoop);
            }
            jumps += 1;
            if jumps > MAX_POINTER_JUMPS {
                return Err(MdnsError::CompressionLoop);
            }
            if !jumped {
                next_pos = pos + 2;
                jumped = true;
            }
            pos = ptr;
            continue;
        }

        // Reserved label types (01 or 10).
        if len_byte & 0xC0 != 0 {
            return Err(MdnsError::InvalidName(format!(
                "reserved label prefix 0x{len_byte:02x}"
            )));
        }

        let label_len = usize::from(len_byte);
        if label_len > MAX_LABEL_LEN {
            return Err(MdnsError::LabelTooLong);
        }
        if pos + 1 + label_len > packet.len() {
            return Err(MdnsError::PacketTooShort);
        }
        if !visited.insert(pos) {
            return Err(MdnsError::CompressionLoop);
        }

        let label = String::from_utf8_lossy(&packet[pos + 1..pos + 1 + label_len]).into_owned();
        labels.push(label);
        total_wire_len += 1 + label_len;
        if total_wire_len > MAX_NAME_LEN {
            return Err(MdnsError::NameTooLong);
        }
        pos += 1 + label_len;
    }

    if labels.is_empty() {
        Ok((".".to_owned(), next_pos))
    } else {
        Ok((format!("{}.", labels.join(".")), next_pos))
    }
}

/// Encodes TXT character strings into DNS TXT RDATA.
pub fn encode_txt_rdata(entries: &[String]) -> Result<Vec<u8>, MdnsError> {
    if entries.is_empty() {
        return Ok(vec![0]);
    }
    let mut out = Vec::new();
    for entry in entries {
        if entry.len() > 255 {
            return Err(MdnsError::MalformedRecord(
                "TXT entry exceeds 255 bytes".into(),
            ));
        }
        out.push(entry.len() as u8);
        out.extend_from_slice(entry.as_bytes());
    }
    Ok(out)
}

/// Decodes DNS TXT RDATA into key-value pairs.
pub fn decode_txt_rdata(rdata: &[u8]) -> Result<BTreeMap<String, String>, MdnsError> {
    let mut out = BTreeMap::new();
    let mut pos = 0usize;
    while pos < rdata.len() {
        let len = usize::from(rdata[pos]);
        pos += 1;
        if pos + len > rdata.len() {
            return Err(MdnsError::MalformedRecord("truncated TXT entry".into()));
        }
        if len > 0 {
            let entry = String::from_utf8_lossy(&rdata[pos..pos + len]);
            if let Some((k, v)) = entry.split_once('=') {
                if !k.is_empty() {
                    out.insert(k.to_owned(), v.to_owned());
                }
            } else {
                out.insert(entry.into_owned(), String::new());
            }
        }
        pos += len;
    }
    Ok(out)
}

/// Builds a wire-format mDNS PTR query packet for `service` (e.g., [`MDNS_SERVICE_TYPE`]).
pub fn encode_ptr_query(service: &str) -> Result<Vec<u8>, MdnsError> {
    let svc = if service.trim().is_empty() {
        MDNS_SERVICE_TYPE
    } else {
        service
    };
    let name_wire = encode_dns_name(&normalize_dns_name(svc))?;
    let mut pkt = Vec::with_capacity(DNS_HEADER_SIZE + name_wire.len() + 4);
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ID
    pkt.extend_from_slice(&0u16.to_be_bytes()); // Flags (query)
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCount
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCount
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCount
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCount
    pkt.extend_from_slice(&name_wire);
    pkt.extend_from_slice(&TYPE_PTR.to_be_bytes());
    pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
    Ok(pkt)
}

/// Builds a wire-format mDNS DNS-SD announcement (or goodbye when `ttl_secs == 0`) for `peer`.
pub fn encode_announcement(
    peer: &DiscoveredPeer,
    service: &str,
    ttl_secs: u32,
) -> Result<Vec<u8>, MdnsError> {
    let svc = normalize_dns_name(if service.trim().is_empty() {
        MDNS_SERVICE_TYPE
    } else {
        service
    });
    let instance_label = if !peer.instance_name.trim().is_empty() {
        peer.instance_name.trim()
    } else if !peer.node_id.trim().is_empty() {
        peer.node_id.trim()
    } else {
        return Err(MdnsError::MalformedRecord(
            "peer missing instance_name and node_id".into(),
        ));
    };
    let full_instance = full_instance_name(instance_label, &svc);
    let host_name = {
        let normalized = normalize_dns_name(&peer.host);
        if normalized == "." {
            normalize_dns_name(&format!("{instance_label}.local."))
        } else {
            normalized
        }
    };

    let mut kv = peer.txt.clone();
    if !peer.node_id.is_empty() {
        kv.insert("node".into(), peer.node_id.clone());
    }
    if !peer.mesh_id.is_empty() {
        kv.insert("mesh".into(), peer.mesh_id.clone());
    }
    if !peer.version.is_empty() {
        kv.insert("ver".into(), peer.version.clone());
    }
    let txt_entries: Vec<String> = kv.into_iter().map(|(k, v)| format!("{k}={v}")).collect();

    let mut additionals: Vec<(String, u16, u16, u32, Vec<u8>)> = Vec::new();
    // SRV
    let mut srv_rdata = Vec::new();
    srv_rdata.extend_from_slice(&0u16.to_be_bytes()); // priority
    srv_rdata.extend_from_slice(&0u16.to_be_bytes()); // weight
    srv_rdata.extend_from_slice(&peer.port.to_be_bytes());
    srv_rdata.extend_from_slice(&encode_dns_name(&host_name)?);
    additionals.push((
        full_instance.clone(),
        TYPE_SRV,
        CLASS_CACHE_FLUSH,
        ttl_secs,
        srv_rdata,
    ));

    // TXT
    additionals.push((
        full_instance.clone(),
        TYPE_TXT,
        CLASS_CACHE_FLUSH,
        ttl_secs,
        encode_txt_rdata(&txt_entries)?,
    ));

    // A / AAAA
    for addr in &peer.addrs {
        match addr {
            IpAddr::V4(v4) => additionals.push((
                host_name.clone(),
                TYPE_A,
                CLASS_CACHE_FLUSH,
                ttl_secs,
                v4.octets().to_vec(),
            )),
            IpAddr::V6(v6) => additionals.push((
                host_name.clone(),
                TYPE_AAAA,
                CLASS_CACHE_FLUSH,
                ttl_secs,
                v6.octets().to_vec(),
            )),
        }
    }

    let mut pkt = Vec::with_capacity(256);
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ID
    pkt.extend_from_slice(&(FLAG_RESPONSE | FLAG_AUTH).to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes()); // QDCount
    pkt.extend_from_slice(&1u16.to_be_bytes()); // ANCount (PTR)
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCount
    pkt.extend_from_slice(&(additionals.len() as u16).to_be_bytes()); // ARCount

    // PTR answer
    let ptr_rdata = encode_dns_name(&full_instance)?;
    write_rr(&mut pkt, &svc, TYPE_PTR, CLASS_IN, ttl_secs, &ptr_rdata)?;

    for (name, rr_type, rr_class, ttl, rdata) in additionals {
        write_rr(&mut pkt, &name, rr_type, rr_class, ttl, &rdata)?;
    }

    Ok(pkt)
}

fn write_rr(
    out: &mut Vec<u8>,
    name: &str,
    rr_type: u16,
    rr_class: u16,
    ttl: u32,
    rdata: &[u8],
) -> Result<(), MdnsError> {
    if rdata.len() > usize::from(u16::MAX) {
        return Err(MdnsError::MalformedRecord(
            "RDATA exceeds 65535 bytes".into(),
        ));
    }
    out.extend_from_slice(&encode_dns_name(name)?);
    out.extend_from_slice(&rr_type.to_be_bytes());
    out.extend_from_slice(&rr_class.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
    Ok(())
}

/// Decodes a wire-format mDNS response packet and extracts matching [`DiscoveredPeer`] records.
///
/// Goodbye packets (`TTL == 0`) are returned with `ttl == Duration::ZERO` so callers can evict
/// departed peers from [`DiscoveryCache`]. Non-response packets (queries) return an empty vector.
pub fn decode_response(
    packet: &[u8],
    service: &str,
    now: Instant,
) -> Result<Vec<DiscoveredPeer>, MdnsError> {
    if packet.len() < DNS_HEADER_SIZE {
        return Err(MdnsError::PacketTooShort);
    }

    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    let qd_count = u16::from_be_bytes([packet[4], packet[5]]);
    let an_count = u16::from_be_bytes([packet[6], packet[7]]);
    let ns_count = u16::from_be_bytes([packet[8], packet[9]]);
    let ar_count = u16::from_be_bytes([packet[10], packet[11]]);

    let total_records = usize::from(qd_count)
        + usize::from(an_count)
        + usize::from(ns_count)
        + usize::from(ar_count);
    if total_records > MAX_RECORDS {
        return Err(MdnsError::RecordCountTooHigh);
    }

    // Validate all sections even for queries, or bail cleanly after checking flags.
    let mut pos = DNS_HEADER_SIZE;
    for _ in 0..qd_count {
        let (_, next) = decode_dns_name(packet, pos)?;
        if next + 4 > packet.len() {
            return Err(MdnsError::PacketTooShort);
        }
        pos = next + 4;
    }

    let rr_count = usize::from(an_count) + usize::from(ns_count) + usize::from(ar_count);
    let want_svc = normalize_dns_name(if service.trim().is_empty() {
        MDNS_SERVICE_TYPE
    } else {
        service
    });
    let svc_suffix = format!(".{want_svc}");

    let mut ptr_instances: HashMap<String, u32> = HashMap::new();
    let mut srvs: HashMap<String, (u16, String, u32)> = HashMap::new();
    let mut txts: HashMap<String, (BTreeMap<String, String>, u32)> = HashMap::new();
    let mut host_addrs: HashMap<String, Vec<IpAddr>> = HashMap::new();

    for _ in 0..rr_count {
        let (raw_name, next) = decode_dns_name(packet, pos)?;
        if next + 10 > packet.len() {
            return Err(MdnsError::PacketTooShort);
        }
        let rr_type = u16::from_be_bytes([packet[next], packet[next + 1]]);
        let ttl = u32::from_be_bytes([
            packet[next + 4],
            packet[next + 5],
            packet[next + 6],
            packet[next + 7],
        ]);
        let rd_len = usize::from(u16::from_be_bytes([packet[next + 8], packet[next + 9]]));
        let rdata_start = next + 10;
        let rdata_end = rdata_start + rd_len;
        if rdata_end > packet.len() {
            return Err(MdnsError::PacketTooShort);
        }
        let name = normalize_dns_name(&raw_name);
        let rdata = &packet[rdata_start..rdata_end];

        match rr_type {
            TYPE_PTR => {
                let (target, consumed) = decode_dns_name(packet, rdata_start)?;
                if consumed != rdata_end {
                    return Err(MdnsError::MalformedRecord(
                        "trailing bytes in PTR RDATA".into(),
                    ));
                }
                if name == want_svc {
                    let inst = normalize_dns_name(&target);
                    ptr_instances
                        .entry(inst)
                        .and_modify(|prev| *prev = (*prev).min(ttl))
                        .or_insert(ttl);
                }
            }
            TYPE_SRV => {
                if rd_len < 7 {
                    return Err(MdnsError::MalformedRecord("SRV RDATA too short".into()));
                }
                let port = u16::from_be_bytes([rdata[4], rdata[5]]);
                let (target, consumed) = decode_dns_name(packet, rdata_start + 6)?;
                if consumed != rdata_end {
                    return Err(MdnsError::MalformedRecord(
                        "trailing bytes in SRV RDATA".into(),
                    ));
                }
                if name.ends_with(&svc_suffix) {
                    srvs.insert(name, (port, normalize_dns_name(&target), ttl));
                }
            }
            TYPE_TXT => {
                let kv = decode_txt_rdata(rdata)?;
                if name.ends_with(&svc_suffix) {
                    txts.insert(name, (kv, ttl));
                }
            }
            TYPE_A => {
                if rd_len != 4 {
                    return Err(MdnsError::MalformedRecord(format!(
                        "A record length {rd_len} != 4"
                    )));
                }
                if ttl > 0 {
                    let ip = IpAddr::V4(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]));
                    let list = host_addrs.entry(name).or_default();
                    if !list.contains(&ip) {
                        list.push(ip);
                    }
                }
            }
            TYPE_AAAA => {
                if rd_len != 16 {
                    return Err(MdnsError::MalformedRecord(format!(
                        "AAAA record length {rd_len} != 16"
                    )));
                }
                if ttl > 0 {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(rdata);
                    let ip = IpAddr::V6(Ipv6Addr::from(octets));
                    let list = host_addrs.entry(name).or_default();
                    if !list.contains(&ip) {
                        list.push(ip);
                    }
                }
            }
            _ => {}
        }

        pos = rdata_end;
    }

    if flags & FLAG_RESPONSE == 0 {
        return Ok(Vec::new());
    }

    let mut instances: BTreeSet<String> = BTreeSet::new();
    instances.extend(ptr_instances.keys().cloned());
    instances.extend(srvs.keys().cloned());
    instances.extend(txts.keys().cloned());

    let mut peers = Vec::with_capacity(instances.len());
    for full_inst in instances {
        let short_inst = full_inst
            .strip_suffix(&svc_suffix)
            .unwrap_or(&full_inst)
            .to_owned();

        let mut min_ttl: Option<u32> = None;
        let mut apply_ttl = |t: u32| {
            min_ttl = Some(min_ttl.map_or(t, |cur| cur.min(t)));
        };

        if let Some(&t) = ptr_instances.get(&full_inst) {
            apply_ttl(t);
        }

        let (port, host, addrs) = if let Some((port, target, t)) = srvs.get(&full_inst) {
            apply_ttl(*t);
            let addrs = host_addrs.get(target).cloned().unwrap_or_default();
            (*port, target.clone(), addrs)
        } else {
            (0, String::new(), Vec::new())
        };

        let mut node_id = String::new();
        let mut mesh_id = String::new();
        let mut version = String::new();
        let mut txt = BTreeMap::new();

        if let Some((kv, t)) = txts.get(&full_inst) {
            apply_ttl(*t);
            if let Some(v) = kv.get("node") {
                node_id = v.clone();
            }
            if let Some(v) = kv.get("mesh") {
                mesh_id = v.clone();
            }
            if let Some(v) = kv.get("ver") {
                version = v.clone();
            }
            txt = kv.clone();
        }

        let ttl_secs = min_ttl.unwrap_or(0);
        if ttl_secs == 0 || port > 0 || !node_id.is_empty() {
            peers.push(DiscoveredPeer {
                node_id,
                mesh_id,
                instance_name: short_inst,
                host,
                port,
                addrs,
                version,
                txt,
                observed_at: now,
                ttl: Duration::from_secs(u64::from(ttl_secs)),
            });
        }
    }

    Ok(peers)
}

/// Async packet transport abstraction for mDNS discovery (UDP multicast in production,
/// deterministic mock transport in unit tests).
pub trait MdnsTransport: Send + Sync {
    fn send<'a>(
        &'a self,
        packet: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), MdnsError>> + Send + 'a>>;

    fn recv<'a>(
        &'a self,
        buf: &'a mut [u8],
    ) -> Pin<Box<dyn Future<Output = Result<usize, MdnsError>> + Send + 'a>>;
}

/// Production IPv4 multicast UDP transport targeting `224.0.0.251:5353`.
pub struct UdpMdnsTransport {
    socket: UdpSocket,
    target: SocketAddr,
}

impl UdpMdnsTransport {
    /// Binds a UDP socket for mDNS queries and joins the IPv4 multicast group `224.0.0.251`.
    pub async fn bind_v4() -> Result<Self, MdnsError> {
        let bind_with_reuse = |port: u16| -> Result<UdpSocket, std::io::Error> {
            let sock = socket2::Socket::new(
                socket2::Domain::IPV4,
                socket2::Type::DGRAM,
                Some(socket2::Protocol::UDP),
            )?;
            sock.set_reuse_address(true)?;
            #[cfg(all(
                unix,
                not(any(target_os = "solaris", target_os = "illumos", target_os = "cygwin"))
            ))]
            let _ = sock.set_reuse_port(true);
            sock.set_nonblocking(true)?;
            let addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
            sock.bind(&socket2::SockAddr::from(addr))?;
            let std_sock: std::net::UdpSocket = sock.into();
            UdpSocket::from_std(std_sock)
        };
        let socket = match bind_with_reuse(MDNS_PORT) {
            Ok(sock) => sock,
            Err(_) => bind_with_reuse(0)?,
        };
        socket.set_multicast_loop_v4(true)?;
        // Joining multicast may fail on hosts without multicast routing; unicast/direct replies still work.
        let _ = socket.join_multicast_v4(MDNS_MULTICAST_V4, Ipv4Addr::UNSPECIFIED);
        Ok(Self {
            socket,
            target: SocketAddr::V4(SocketAddrV4::new(MDNS_MULTICAST_V4, MDNS_PORT)),
        })
    }
}

impl MdnsTransport for UdpMdnsTransport {
    fn send<'a>(
        &'a self,
        packet: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), MdnsError>> + Send + 'a>> {
        Box::pin(async move {
            self.socket.send_to(packet, self.target).await?;
            Ok(())
        })
    }

    fn recv<'a>(
        &'a self,
        buf: &'a mut [u8],
    ) -> Pin<Box<dyn Future<Output = Result<usize, MdnsError>> + Send + 'a>> {
        Box::pin(async move {
            let (n, _) = self.socket.recv_from(buf).await?;
            Ok(n)
        })
    }
}

/// Sends an mDNS PTR query for [`MDNS_SERVICE_TYPE`] and collects peers until `timeout` elapses.
pub async fn discover_peers(
    transport: &dyn MdnsTransport,
    timeout: Duration,
    mesh_filter: Option<&str>,
) -> Result<Vec<DiscoveredPeer>, MdnsError> {
    let mut cache = DiscoveryCache::new();
    discover_peers_into_cache(transport, &mut cache, timeout, mesh_filter).await
}

/// Sends an mDNS PTR query for [`MDNS_SERVICE_TYPE`], updates `cache` until `timeout` elapses,
/// and returns active matching peers.
pub async fn discover_peers_into_cache(
    transport: &dyn MdnsTransport,
    cache: &mut DiscoveryCache,
    timeout: Duration,
    mesh_filter: Option<&str>,
) -> Result<Vec<DiscoveredPeer>, MdnsError> {
    let query = encode_ptr_query(MDNS_SERVICE_TYPE)?;
    transport.send(&query).await?;

    const MAX_CONSECUTIVE_RECV_ERRORS: usize = 32;
    let deadline = tokio::time::Instant::now() + timeout;
    let mut buf = [0u8; 4096];
    let mut consecutive_errors = 0usize;

    loop {
        let now_tokio = tokio::time::Instant::now();
        if now_tokio >= deadline {
            break;
        }
        let remaining = deadline - now_tokio;
        match tokio::time::timeout(remaining, transport.recv(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => {
                consecutive_errors = 0;
                if let Ok(peers) = decode_response(&buf[..n], MDNS_SERVICE_TYPE, Instant::now()) {
                    for peer in peers {
                        cache.upsert(peer);
                    }
                }
            }
            Ok(Ok(_)) => {
                consecutive_errors = 0;
                continue;
            }
            Ok(Err(_)) => {
                consecutive_errors += 1;
                if consecutive_errors >= MAX_CONSECUTIVE_RECV_ERRORS {
                    break;
                }
                tokio::task::yield_now().await;
                continue;
            }
            Err(_) => break,
        }
    }

    Ok(cache.peers(Instant::now(), mesh_filter))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    fn sample_peer(instance: &str, node: &str, mesh: &str, port: u16) -> DiscoveredPeer {
        let mut txt = BTreeMap::new();
        txt.insert("caps".into(), "direct,relay".into());
        txt.insert("role".into(), "workstation".into());
        DiscoveredPeer {
            node_id: node.into(),
            mesh_id: mesh.into(),
            instance_name: instance.into(),
            host: format!("{instance}.local."),
            port,
            addrs: vec![
                IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
                IpAddr::V6("fe80::2".parse().unwrap()),
            ],
            version: "2.0.0".into(),
            txt,
            observed_at: Instant::now(),
            ttl: Duration::from_secs(120),
        }
    }

    #[test]
    fn query_and_announcement_round_trip() {
        let query = encode_ptr_query(MDNS_SERVICE_TYPE).unwrap();
        // Query decodes cleanly and yields 0 response peers.
        let decoded_query = decode_response(&query, MDNS_SERVICE_TYPE, Instant::now()).unwrap();
        assert!(decoded_query.is_empty());

        let peer = sample_peer(
            "studio-a",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "mmmmmmmmmmmmmmmmmmmmmmmmmm",
            42420,
        );
        let pkt = encode_announcement(&peer, MDNS_SERVICE_TYPE, 120).unwrap();
        let now = Instant::now();
        let decoded = decode_response(&pkt, MDNS_SERVICE_TYPE, now).unwrap();
        assert_eq!(decoded.len(), 1);
        let got = &decoded[0];
        assert_eq!(got.instance_name, "studio-a");
        assert_eq!(got.node_id, "aaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert_eq!(got.mesh_id, "mmmmmmmmmmmmmmmmmmmmmmmmmm");
        assert_eq!(got.host, "studio-a.local.");
        assert_eq!(got.port, 42420);
        assert_eq!(got.version, "2.0.0");
        assert_eq!(got.ttl, Duration::from_secs(120));
        assert_eq!(
            got.txt.get("caps").map(String::as_str),
            Some("direct,relay")
        );
        assert_eq!(got.txt.get("role").map(String::as_str), Some("workstation"));
        assert_eq!(got.addrs.len(), 2);

        // Goodbye packet (TTL=0)
        let goodbye_pkt = encode_announcement(&peer, MDNS_SERVICE_TYPE, 0).unwrap();
        let gone = decode_response(&goodbye_pkt, MDNS_SERVICE_TYPE, now).unwrap();
        assert_eq!(gone.len(), 1);
        assert!(gone[0].is_goodbye());
        assert_eq!(gone[0].instance_name, "studio-a");
    }

    #[test]
    fn decodes_compressed_ptr_and_srv_names() {
        let mut pkt = vec![0u8; 12];
        pkt[2..4].copy_from_slice(&(FLAG_RESPONSE | FLAG_AUTH).to_be_bytes());
        pkt[6..8].copy_from_slice(&1u16.to_be_bytes()); // ANCount = 1
        pkt[10..12].copy_from_slice(&1u16.to_be_bytes()); // ARCount = 1

        let svc_offset = pkt.len();
        pkt.extend_from_slice(&encode_dns_name(MDNS_SERVICE_TYPE).unwrap());
        pkt.extend_from_slice(&TYPE_PTR.to_be_bytes());
        pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
        pkt.extend_from_slice(&90u32.to_be_bytes());

        // PTR RDATA: "node1" + pointer to svc_offset
        let ptr_rdata_start = pkt.len() + 2;
        let mut ptr_rdata = vec![5];
        ptr_rdata.extend_from_slice(b"node1");
        ptr_rdata.extend_from_slice(&((0xC000u16) | (svc_offset as u16)).to_be_bytes());
        pkt.extend_from_slice(&(ptr_rdata.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ptr_rdata);

        // Additional SRV: name = pointer to ptr_rdata_start
        pkt.extend_from_slice(&((0xC000u16) | (ptr_rdata_start as u16)).to_be_bytes());
        pkt.extend_from_slice(&TYPE_SRV.to_be_bytes());
        pkt.extend_from_slice(&CLASS_CACHE_FLUSH.to_be_bytes());
        pkt.extend_from_slice(&90u32.to_be_bytes());

        // SRV target: "box" + pointer to "local." inside svc_offset (+5 for "_pen" +5 for "_tcp")
        let local_offset = svc_offset + 5 + 5;
        let mut srv_rdata = vec![0, 0, 0, 0];
        srv_rdata.extend_from_slice(&7777u16.to_be_bytes());
        srv_rdata.extend_from_slice(&[3, b'b', b'o', b'x']);
        srv_rdata.extend_from_slice(&((0xC000u16) | (local_offset as u16)).to_be_bytes());
        pkt.extend_from_slice(&(srv_rdata.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&srv_rdata);

        let peers = decode_response(&pkt, MDNS_SERVICE_TYPE, Instant::now()).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].instance_name, "node1");
        assert_eq!(peers[0].host, "box.local.");
        assert_eq!(peers[0].port, 7777);
        assert_eq!(peers[0].ttl, Duration::from_secs(90));
    }

    #[test]
    fn rejects_malformed_and_compression_loop_packets() {
        // Short header
        assert!(matches!(
            decode_response(&[0, 1, 2], MDNS_SERVICE_TYPE, Instant::now()),
            Err(MdnsError::PacketTooShort)
        ));

        // Self-loop pointer at offset 12 -> 12
        let mut self_loop = vec![0u8; 12];
        self_loop[4..6].copy_from_slice(&1u16.to_be_bytes());
        self_loop.extend_from_slice(&[0xC0, 12, 0, 12, 0, 1]);
        assert!(matches!(
            decode_response(&self_loop, MDNS_SERVICE_TYPE, Instant::now()),
            Err(MdnsError::CompressionLoop)
        ));

        // Mutual 2-node cycle: 12 -> 14 -> 12
        let mut cycle = vec![0u8; 12];
        cycle[4..6].copy_from_slice(&1u16.to_be_bytes());
        cycle.extend_from_slice(&[0xC0, 14, 0xC0, 12, 0, 12, 0, 1]);
        assert!(matches!(
            decode_response(&cycle, MDNS_SERVICE_TYPE, Instant::now()),
            Err(MdnsError::CompressionLoop)
        ));

        // Out-of-bounds pointer
        let mut oob = vec![0u8; 12];
        oob[4..6].copy_from_slice(&1u16.to_be_bytes());
        oob.extend_from_slice(&[0xC0, 0xFF, 0, 12, 0, 1]);
        assert!(matches!(
            decode_response(&oob, MDNS_SERVICE_TYPE, Instant::now()),
            Err(MdnsError::CompressionOutOfBounds)
        ));

        // Bad A record length (3 instead of 4)
        let mut bad_a = vec![0u8; 12];
        bad_a[2..4].copy_from_slice(&FLAG_RESPONSE.to_be_bytes());
        bad_a[6..8].copy_from_slice(&1u16.to_be_bytes());
        bad_a.extend_from_slice(&encode_dns_name("bad.local.").unwrap());
        bad_a.extend_from_slice(&TYPE_A.to_be_bytes());
        bad_a.extend_from_slice(&CLASS_IN.to_be_bytes());
        bad_a.extend_from_slice(&60u32.to_be_bytes());
        bad_a.extend_from_slice(&3u16.to_be_bytes());
        bad_a.extend_from_slice(&[10, 0, 1]);
        assert!(matches!(
            decode_response(&bad_a, MDNS_SERVICE_TYPE, Instant::now()),
            Err(MdnsError::MalformedRecord(_))
        ));

        // Oversized label (> 63 bytes)
        let long_label = format!("{}.local.", "a".repeat(64));
        assert!(matches!(
            encode_dns_name(&long_label),
            Err(MdnsError::LabelTooLong)
        ));
    }

    #[test]
    fn txt_parsing_handles_kv_flags_and_truncation() {
        let raw = encode_txt_rdata(&[
            "node=abc".into(),
            "mesh=xyz".into(),
            "flagonly".into(),
            "ver=2.0.0".into(),
        ])
        .unwrap();
        let parsed = decode_txt_rdata(&raw).unwrap();
        assert_eq!(parsed.get("node").map(String::as_str), Some("abc"));
        assert_eq!(parsed.get("mesh").map(String::as_str), Some("xyz"));
        assert_eq!(parsed.get("flagonly").map(String::as_str), Some(""));
        assert_eq!(parsed.get("ver").map(String::as_str), Some("2.0.0"));

        // Truncated TXT RDATA rejected
        assert!(matches!(
            decode_txt_rdata(&[10, b'a', b'b']),
            Err(MdnsError::MalformedRecord(_))
        ));
    }

    #[test]
    fn cache_handles_dedup_ttl_expiry_goodbye_and_mesh_filter() {
        let mut cache = DiscoveryCache::new();
        let t0 = Instant::now();

        let mut p1 = sample_peer("alpha", "node-1", "mesh-a", 9000);
        p1.addrs = vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))];
        p1.observed_at = t0;
        p1.ttl = Duration::from_secs(30);

        let mut p1_v6 = sample_peer("alpha", "node-1", "mesh-a", 9000);
        p1_v6.addrs = vec![IpAddr::V6("fd00::1".parse().unwrap())];
        p1_v6.observed_at = t0 + Duration::from_secs(5);
        p1_v6.ttl = Duration::from_secs(30);

        let mut p1_no_addrs = sample_peer("alpha", "node-1", "mesh-a", 9000);
        p1_no_addrs.addrs = Vec::new();
        p1_no_addrs.observed_at = t0 + Duration::from_secs(6);
        p1_no_addrs.ttl = Duration::from_secs(29);

        let mut p2 = sample_peer("beta", "node-2", "mesh-b", 9001);
        p2.observed_at = t0;
        p2.ttl = Duration::from_secs(60);

        assert!(cache.upsert(p1));
        assert!(cache.upsert(p1_v6));
        assert!(cache.upsert(p2.clone()));
        assert_eq!(cache.len(), 2);

        // Non-empty update replaces stale addresses instead of accumulating them.
        let mesh_a = cache.peers(t0 + Duration::from_secs(10), Some("mesh-a"));
        assert_eq!(mesh_a.len(), 1);
        assert_eq!(
            mesh_a[0].addrs,
            vec![IpAddr::V6("fd00::1".parse().unwrap())]
        );

        // An update omitting A/AAAA preserves existing addresses.
        assert!(cache.upsert(p1_no_addrs));
        let mesh_a = cache.peers(t0 + Duration::from_secs(10), Some("mesh-a"));
        assert_eq!(mesh_a.len(), 1);
        assert_eq!(
            mesh_a[0].addrs,
            vec![IpAddr::V6("fd00::1".parse().unwrap())]
        );

        // At t0 + 35s, alpha expires while beta remains
        let after_expiry = cache.peers(t0 + Duration::from_secs(35), None);
        assert_eq!(after_expiry.len(), 1);
        assert_eq!(after_expiry[0].instance_name, "beta");

        // Goodbye evicts beta immediately
        let mut goodbye = p2;
        goodbye.ttl = Duration::ZERO;
        assert!(cache.upsert(goodbye));
        assert!(cache.is_empty());
    }

    #[test]
    fn decode_dns_name_handles_non_utf8_labels_lossily() {
        // Label containing invalid UTF-8 bytes (0xFF, 0xFE) followed by "local."
        let pkt = [
            5, b'h', 0xFF, 0xFE, b'x', b'1', 5, b'l', b'o', b'c', b'a', b'l', 0,
        ];
        let (name, next) = decode_dns_name(&pkt, 0).unwrap();
        assert_eq!(next, pkt.len());
        assert!(name.ends_with(".local."), "got {name}");
        assert!(
            name.contains('\u{FFFD}'),
            "expected replacement char in {name}"
        );
    }

    enum MockRecv {
        Packet(Vec<u8>),
        Error,
    }

    struct MockTransport {
        sent: Mutex<Vec<Vec<u8>>>,
        incoming: Mutex<VecDeque<MockRecv>>,
    }

    impl MockTransport {
        fn new(packets: Vec<Vec<u8>>) -> Self {
            Self {
                sent: Mutex::new(Vec::new()),
                incoming: Mutex::new(packets.into_iter().map(MockRecv::Packet).collect()),
            }
        }

        fn with_events(events: Vec<MockRecv>) -> Self {
            Self {
                sent: Mutex::new(Vec::new()),
                incoming: Mutex::new(events.into()),
            }
        }
    }

    impl MdnsTransport for MockTransport {
        fn send<'a>(
            &'a self,
            packet: &'a [u8],
        ) -> Pin<Box<dyn Future<Output = Result<(), MdnsError>> + Send + 'a>> {
            self.sent.lock().unwrap().push(packet.to_vec());
            Box::pin(async { Ok(()) })
        }

        fn recv<'a>(
            &'a self,
            buf: &'a mut [u8],
        ) -> Pin<Box<dyn Future<Output = Result<usize, MdnsError>> + Send + 'a>> {
            let next = self.incoming.lock().unwrap().pop_front();
            Box::pin(async move {
                match next {
                    Some(MockRecv::Packet(pkt)) => {
                        let n = pkt.len().min(buf.len());
                        buf[..n].copy_from_slice(&pkt[..n]);
                        Ok(n)
                    }
                    Some(MockRecv::Error) => Err(MdnsError::Io(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "transient recv error",
                    ))),
                    None => {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        Ok(0)
                    }
                }
            })
        }
    }

    #[tokio::test]
    async fn discover_peers_with_mock_transport_filters_and_handles_goodbye() {
        let p1 = sample_peer("studio-a", "node-a", "mesh-1", 51820);
        let p2 = sample_peer("linux-box", "node-b", "mesh-2", 51821);
        let p3 = sample_peer("departing", "node-c", "mesh-1", 51822);

        let transport = MockTransport::new(vec![
            vec![0xFF, 0x00], // malformed packet should be ignored safely
            encode_announcement(&p1, MDNS_SERVICE_TYPE, 120).unwrap(),
            encode_announcement(&p2, MDNS_SERVICE_TYPE, 120).unwrap(),
            encode_announcement(&p3, MDNS_SERVICE_TYPE, 120).unwrap(),
            encode_announcement(&p3, MDNS_SERVICE_TYPE, 0).unwrap(), // goodbye evicts p3
        ]);

        let peers = discover_peers(&transport, Duration::from_millis(60), Some("mesh-1"))
            .await
            .unwrap();
        assert_eq!(transport.sent.lock().unwrap().len(), 1);
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].instance_name, "studio-a");
        assert_eq!(peers[0].node_id, "node-a");
        assert_eq!(peers[0].port, 51820);
    }

    #[tokio::test]
    async fn discover_peers_continues_past_transient_recv_errors() {
        let p1 = sample_peer("studio-a", "node-a", "mesh-1", 51820);
        let transport = MockTransport::with_events(vec![
            MockRecv::Error,
            MockRecv::Error,
            MockRecv::Packet(encode_announcement(&p1, MDNS_SERVICE_TYPE, 120).unwrap()),
        ]);

        let peers = discover_peers(&transport, Duration::from_millis(60), Some("mesh-1"))
            .await
            .unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].instance_name, "studio-a");
        assert_eq!(peers[0].node_id, "node-a");
    }
}
