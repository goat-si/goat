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
/// Maximum TTL accepted from mDNS responses (`2 * DEFAULT_TTL_SECS`, 240s) to prevent cache pinning.
pub const MAX_TTL_SECS: u32 = 2 * DEFAULT_TTL_SECS;
/// Maximum number of peers retained simultaneously in [`DiscoveryCache`].
pub const MAX_CACHED_PEERS: usize = 256;
/// Maximum number of TXT key-value records retained per peer.
pub const MAX_TXT_RECORDS: usize = 32;
/// Maximum total TXT key+value bytes retained per peer.
pub const MAX_TXT_BYTES: usize = 2048;
/// Maximum number of validated IP addresses retained per peer.
pub const MAX_ADDRS_PER_PEER: usize = 8;
/// RFC 6762 §10.1 hold duration before evicting a peer after a `TTL=0` goodbye packet.
pub const GOODBYE_HOLD_DURATION: Duration = Duration::from_secs(1);

const CLOUD_METADATA_V4: Ipv4Addr = Ipv4Addr::new(169, 254, 169, 254);
const CLOUD_METADATA_V6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);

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

/// Returns `true` when `ip` is a valid, safe LAN mDNS dial-target address.
///
/// Canonicalizes IPv4-mapped IPv6 addresses first and rejects unspecified (`0.0.0.0/8`, `::`),
/// loopback (`127.0.0.0/8`, `::1`), multicast (`224.0.0.0/4`, `ff00::/8`), IPv4 broadcast
/// (`255.255.255.255`), and cloud metadata endpoints (`169.254.169.254`, `fd00:ec2::254`).
pub fn is_valid_peer_addr(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            !(v4.is_unspecified()
                || v4.octets()[0] == 0
                || v4.is_loopback()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4 == CLOUD_METADATA_V4)
        }
        IpAddr::V6(v6) => {
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || v6 == CLOUD_METADATA_V6)
        }
    }
}

/// Returns `true` when `ip` is a valid on-link/local source address for an incoming mDNS
/// response (RFC 6762 §11).
///
/// Canonicalizes IPv4-mapped IPv6 addresses first; rejects unspecified (`0.0.0.0/8`, `::`),
/// multicast, IPv4 broadcast (`255.255.255.255`), cloud metadata (`169.254.169.254`,
/// `fd00:ec2::254`), and off-link public/global routable addresses. Allows RFC 1918 private,
/// CGNAT (`100.64.0.0/10`), link-local (`169.254.0.0/16` excluding `.169.254`, `fe80::/10`),
/// IPv6 ULA (`fc00::/7`), and loopback (`127.0.0.0/8`, `::1`) for local host responders.
pub fn is_valid_response_source(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            if v4.is_unspecified()
                || v4.octets()[0] == 0
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4 == CLOUD_METADATA_V4
            {
                return false;
            }
            let octets = v4.octets();
            let is_cgnat = octets[0] == 100 && (octets[1] & 0xC0) == 64;
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || is_cgnat
        }
        IpAddr::V6(v6) => {
            if v6.is_unspecified() || v6.is_multicast() || v6 == CLOUD_METADATA_V6 {
                return false;
            }
            let first_seg = v6.segments()[0];
            let is_link_local = (first_seg & 0xffc0) == 0xfe80;
            let is_ula = (first_seg & 0xfe00) == 0xfc00;
            v6.is_loopback() || is_link_local || is_ula
        }
    }
}

fn sanitize_addrs(addrs: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for ip in addrs {
        if out.len() >= MAX_ADDRS_PER_PEER {
            break;
        }
        let canonical = ip.to_canonical();
        if is_valid_peer_addr(canonical) && !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    out
}

fn sanitize_txt(txt: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut total_bytes = 0usize;
    for (k, v) in txt {
        if out.len() >= MAX_TXT_RECORDS {
            break;
        }
        if k.is_empty() {
            continue;
        }
        let entry_bytes = k.len().saturating_add(v.len());
        if total_bytes.saturating_add(entry_bytes) > MAX_TXT_BYTES {
            continue;
        }
        total_bytes += entry_bytes;
        out.insert(k, v);
    }
    out
}

#[derive(Debug, Clone)]
struct CachedPeer {
    peer: DiscoveredPeer,
    expires_at: Instant,
    goodbye_pending: bool,
}

/// Cache of discovered LAN peers supporting deduplication, TTL expiry, RFC 6762 §10.1 goodbye
/// hold + re-query, anti-overwrite keying, strict capacity caps, and mesh filtering.
#[derive(Debug, Default, Clone)]
pub struct DiscoveryCache {
    entries: BTreeMap<String, CachedPeer>,
    requery_needed: bool,
    mesh_filter: Option<String>,
}

impl DiscoveryCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a cache that rejects peers outside `mesh_id` at insert time (before capacity checks).
    pub fn with_mesh_filter(mesh_id: impl Into<String>) -> Self {
        Self {
            entries: BTreeMap::new(),
            requery_needed: false,
            mesh_filter: Some(mesh_id.into()),
        }
    }

    /// Sets or clears the insert-time mesh filter. When set to `Some(mesh)`, existing cached
    /// entries from other meshes are immediately removed.
    pub fn set_mesh_filter(&mut self, mesh_filter: Option<String>) {
        if let Some(ref want) = mesh_filter {
            self.entries
                .retain(|_, cached| cached.peer.mesh_id == *want);
        }
        self.mesh_filter = mesh_filter;
    }

    fn key_for(peer: &DiscoveredPeer) -> String {
        if !peer.node_id.is_empty() {
            format!("node:{}", peer.node_id.to_ascii_lowercase())
        } else if !peer.instance_name.is_empty() {
            format!("inst:{}", peer.instance_name.to_ascii_lowercase())
        } else {
            String::new()
        }
    }

    /// Inserts or updates a peer while enforcing anti-OOM caps, address validation,
    /// anti-overwrite keying, and RFC 6762 §10.1 1-second goodbye hold semantics.
    ///
    /// Returns `true` if the cache state changed.
    pub fn upsert(&mut self, mut peer: DiscoveredPeer) -> bool {
        let key = Self::key_for(&peer);
        if key.is_empty() {
            return false;
        }

        if let Some(ref want_mesh) = self.mesh_filter
            && peer.mesh_id != *want_mesh
        {
            return false;
        }

        self.prune_expired(peer.observed_at);

        if peer.is_goodbye() {
            let Some(existing) = self.entries.get_mut(&key) else {
                return false;
            };
            if !existing.peer.mesh_id.is_empty()
                && !peer.mesh_id.is_empty()
                && existing.peer.mesh_id != peer.mesh_id
            {
                return false;
            }
            let hold_until = peer.observed_at + GOODBYE_HOLD_DURATION;
            if hold_until < existing.expires_at || !existing.goodbye_pending {
                existing.expires_at = existing.expires_at.min(hold_until);
                existing.peer.observed_at = peer.observed_at;
                existing.peer.ttl = existing
                    .expires_at
                    .saturating_duration_since(peer.observed_at);
                existing.goodbye_pending = true;
                self.requery_needed = true;
                return true;
            }
            return false;
        }

        let max_ttl = Duration::from_secs(u64::from(MAX_TTL_SECS));
        if peer.ttl > max_ttl {
            peer.ttl = max_ttl;
        }

        // An unauthenticated update with empty `node_id` must never overwrite, shadow, or evict
        // an existing `node:*` entry that owns the same instance name.
        if peer.node_id.is_empty()
            && self.entries.iter().any(|(k, cached)| {
                k.starts_with("node:")
                    && cached
                        .peer
                        .instance_name
                        .eq_ignore_ascii_case(&peer.instance_name)
            })
        {
            return false;
        }

        let had_raw_addrs = !peer.addrs.is_empty();
        peer.addrs = sanitize_addrs(peer.addrs);
        if had_raw_addrs && peer.addrs.is_empty() {
            return false;
        }
        peer.txt = sanitize_txt(peer.txt);

        if let Some(existing) = self.entries.get(&key) {
            if !existing.peer.mesh_id.is_empty()
                && !peer.mesh_id.is_empty()
                && existing.peer.mesh_id != peer.mesh_id
            {
                return false;
            }
            if peer.instance_name.is_empty() {
                peer.instance_name = existing.peer.instance_name.clone();
            }
            if peer.host.is_empty() {
                peer.host = existing.peer.host.clone();
            }
            if peer.port == 0 {
                peer.port = existing.peer.port;
            }
            if peer.node_id.is_empty() {
                peer.node_id = existing.peer.node_id.clone();
            }
            if peer.mesh_id.is_empty() {
                peer.mesh_id = existing.peer.mesh_id.clone();
            }
            if peer.version.is_empty() {
                peer.version = existing.peer.version.clone();
            }
            if peer.addrs.is_empty() {
                peer.addrs = existing.peer.addrs.clone();
            }
        } else if self.entries.len() >= MAX_CACHED_PEERS {
            return false;
        }

        let expires_at = peer.observed_at + peer.ttl;
        self.entries.insert(
            key,
            CachedPeer {
                peer,
                expires_at,
                goodbye_pending: false,
            },
        );
        true
    }

    /// Returns `true` (and clears the flag) if a pending RFC 6762 §10.1 goodbye requires a
    /// verification re-query.
    pub fn take_requery_needed(&mut self) -> bool {
        std::mem::take(&mut self.requery_needed)
    }

    /// Removes all peers whose TTL (or goodbye hold) has elapsed as of `now`. Returns the number evicted.
    pub fn prune_expired(&mut self, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, cached| now < cached.expires_at);
        before - self.entries.len()
    }

    /// Removes all cached peers matching `instance_name` (case-insensitive).
    pub fn remove_instance(&mut self, instance_name: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|_, cached| {
            !cached
                .peer
                .instance_name
                .eq_ignore_ascii_case(instance_name)
        });
        self.entries.len() != before
    }

    /// Prunes expired peers and returns active peers, optionally filtered by `mesh_id`.
    pub fn peers(&mut self, now: Instant, mesh_filter: Option<&str>) -> Vec<DiscoveredPeer> {
        self.prune_expired(now);
        self.entries
            .values()
            .filter(|cached| mesh_filter.is_none_or(|mesh| cached.peer.mesh_id == mesh))
            .map(|cached| cached.peer.clone())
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

/// Decodes DNS TXT RDATA into key-value pairs, enforcing [`MAX_TXT_RECORDS`] and
/// [`MAX_TXT_BYTES`] safety caps.
pub fn decode_txt_rdata(rdata: &[u8]) -> Result<BTreeMap<String, String>, MdnsError> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut pos = 0usize;
    let mut total_bytes = 0usize;
    while pos < rdata.len() {
        let len = usize::from(rdata[pos]);
        pos += 1;
        if pos + len > rdata.len() {
            return Err(MdnsError::MalformedRecord("truncated TXT entry".into()));
        }
        if len > 0 {
            let entry = String::from_utf8_lossy(&rdata[pos..pos + len]);
            let (k, v) = if let Some((k, v)) = entry.split_once('=') {
                (k.to_owned(), v.to_owned())
            } else {
                (entry.into_owned(), String::new())
            };
            if !k.is_empty() {
                if let Some(prev) = out.get(&k) {
                    let prev_bytes = k.len().saturating_add(prev.len());
                    let next_bytes = k.len().saturating_add(v.len());
                    let updated_total = total_bytes
                        .saturating_sub(prev_bytes)
                        .saturating_add(next_bytes);
                    if updated_total <= MAX_TXT_BYTES {
                        total_bytes = updated_total;
                        out.insert(k, v);
                    }
                } else if out.len() < MAX_TXT_RECORDS {
                    let entry_bytes = k.len().saturating_add(v.len());
                    if total_bytes.saturating_add(entry_bytes) <= MAX_TXT_BYTES {
                        total_bytes += entry_bytes;
                        out.insert(k, v);
                    }
                }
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
    let mut host_saw_addr_rr: HashSet<String> = HashSet::new();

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
                    host_saw_addr_rr.insert(name.clone());
                    let ip = IpAddr::V4(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]))
                        .to_canonical();
                    if is_valid_peer_addr(ip) {
                        let list = host_addrs.entry(name).or_default();
                        if list.len() < MAX_ADDRS_PER_PEER && !list.contains(&ip) {
                            list.push(ip);
                        }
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
                    host_saw_addr_rr.insert(name.clone());
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(rdata);
                    let ip = IpAddr::V6(Ipv6Addr::from(octets)).to_canonical();
                    if is_valid_peer_addr(ip) {
                        let list = host_addrs.entry(name).or_default();
                        if list.len() < MAX_ADDRS_PER_PEER && !list.contains(&ip) {
                            list.push(ip);
                        }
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

        let (port, host, addrs, all_addrs_invalid) =
            if let Some((port, target, t)) = srvs.get(&full_inst) {
                apply_ttl(*t);
                let addrs = host_addrs.get(target).cloned().unwrap_or_default();
                let all_invalid = host_saw_addr_rr.contains(target) && addrs.is_empty();
                (*port, target.clone(), addrs, all_invalid)
            } else {
                (0, String::new(), Vec::new(), false)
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
        if ttl_secs > 0 && all_addrs_invalid {
            continue;
        }
        let clamped_ttl_secs = ttl_secs.min(MAX_TTL_SECS);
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
                ttl: Duration::from_secs(u64::from(clamped_ttl_secs)),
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
    /// Binds a UDP socket strictly to `0.0.0.0:5353` with `SO_REUSEADDR`/`SO_REUSEPORT`,
    /// disables multicast loopback, and joins the IPv4 multicast group `224.0.0.251`.
    pub async fn bind_v4() -> Result<Self, MdnsError> {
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
        sock.set_reuse_port(true)?;
        sock.set_nonblocking(true)?;
        let addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT);
        sock.bind(&socket2::SockAddr::from(addr))?;
        let std_sock: std::net::UdpSocket = sock.into();
        let socket = UdpSocket::from_std(std_sock)?;
        socket.set_multicast_loop_v4(false)?;
        socket.join_multicast_v4(MDNS_MULTICAST_V4, Ipv4Addr::UNSPECIFIED)?;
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
            loop {
                let (n, src) = self.socket.recv_from(buf).await?;
                if is_valid_response_source(src.ip()) {
                    return Ok(n);
                }
            }
        })
    }
}

/// Sends an mDNS PTR query for [`MDNS_SERVICE_TYPE`] and collects peers until `timeout` elapses.
pub async fn discover_peers(
    transport: &dyn MdnsTransport,
    timeout: Duration,
    mesh_filter: Option<&str>,
) -> Result<Vec<DiscoveredPeer>, MdnsError> {
    let mut cache = match mesh_filter {
        Some(mesh) => DiscoveryCache::with_mesh_filter(mesh),
        None => DiscoveryCache::new(),
    };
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
    const GOODBYE_REQUERY_MIN_INTERVAL: Duration = Duration::from_millis(250);
    let deadline = tokio::time::Instant::now() + timeout;
    let mut buf = [0u8; 4096];
    let mut consecutive_errors = 0usize;
    let mut last_requery: Option<tokio::time::Instant> = None;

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
                    if cache.take_requery_needed() {
                        let now_rq = tokio::time::Instant::now();
                        let can_send = last_requery.is_none_or(|prev| {
                            now_rq.saturating_duration_since(prev) >= GOODBYE_REQUERY_MIN_INTERVAL
                        });
                        if can_send {
                            last_requery = Some(now_rq);
                            let _ = transport.send(&query).await;
                        }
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

        // RFC 6762 §10.1: Goodbye clamps TTL to 1s hold and requests a re-query rather than
        // evicting immediately.
        let t_goodbye = t0 + Duration::from_secs(40);
        let mut goodbye = p2;
        goodbye.observed_at = t_goodbye;
        goodbye.ttl = Duration::ZERO;
        assert!(cache.upsert(goodbye));
        assert!(cache.take_requery_needed());
        assert!(!cache.take_requery_needed());
        assert_eq!(
            cache
                .peers(t_goodbye + Duration::from_millis(500), None)
                .len(),
            1
        );
        assert!(
            cache
                .peers(t_goodbye + GOODBYE_HOLD_DURATION, None)
                .is_empty()
        );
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
            encode_announcement(&p3, MDNS_SERVICE_TYPE, 0).unwrap(), // goodbye triggers hold + re-query
        ]);

        let mut cache = DiscoveryCache::new();
        let during_hold = discover_peers_into_cache(
            &transport,
            &mut cache,
            Duration::from_millis(60),
            Some("mesh-1"),
        )
        .await
        .unwrap();
        // Initial query + RFC 6762 §10.1 verification re-query after goodbye.
        assert_eq!(transport.sent.lock().unwrap().len(), 2);
        assert_eq!(during_hold.len(), 2);

        // Once the 1-second goodbye hold expires without a refresh, departing peer is evicted.
        let after_hold = cache.peers(
            Instant::now() + GOODBYE_HOLD_DURATION + Duration::from_millis(10),
            Some("mesh-1"),
        );
        assert_eq!(after_hold.len(), 1);
        assert_eq!(after_hold[0].instance_name, "studio-a");
        assert_eq!(after_hold[0].node_id, "node-a");
        assert_eq!(after_hold[0].port, 51820);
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

    #[test]
    fn rejects_invalid_and_ssrf_peer_addresses() {
        let invalid: &[&str] = &[
            "127.0.0.1",
            "127.0.1.1",
            "::1",
            "::ffff:127.0.0.1",
            "0.0.0.0",
            "0.1.2.3",
            "::",
            "::ffff:0.0.0.0",
            "224.0.0.251",
            "ff02::1",
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "fd00:ec2::254",
            "255.255.255.255",
        ];
        for raw in invalid {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_valid_peer_addr(ip), "expected {raw} to be rejected");
        }

        let valid: &[&str] = &[
            "192.168.1.50",
            "10.0.0.1",
            "fd00::1",
            "fe80::2",
            "::ffff:192.168.1.50",
        ];
        for raw in valid {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_valid_peer_addr(ip), "expected {raw} to be allowed");
        }

        // Packet whose A/AAAA records are ALL invalid is dropped by decode_response.
        let mut ssrf_only = sample_peer("ssrf", "node-ssrf", "mesh-1", 42420);
        ssrf_only.addrs = invalid.iter().map(|s| s.parse().unwrap()).collect();
        let pkt = encode_announcement(&ssrf_only, MDNS_SERVICE_TYPE, 120).unwrap();
        let decoded = decode_response(&pkt, MDNS_SERVICE_TYPE, Instant::now()).unwrap();
        assert!(
            decoded.is_empty(),
            "all-invalid A/AAAA packet must be dropped"
        );

        // Packet mixing invalid + valid keeps only canonical valid addresses.
        let mut mixed = sample_peer("mixed", "node-mixed", "mesh-1", 42420);
        mixed.addrs = vec![
            "127.0.0.1".parse().unwrap(),
            "169.254.169.254".parse().unwrap(),
            "::ffff:192.168.1.50".parse().unwrap(),
            "192.168.1.50".parse().unwrap(),
            "fe80::2".parse().unwrap(),
        ];
        let pkt = encode_announcement(&mixed, MDNS_SERVICE_TYPE, 120).unwrap();
        let decoded = decode_response(&pkt, MDNS_SERVICE_TYPE, Instant::now()).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(
            decoded[0].addrs,
            vec![
                IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
                IpAddr::V6("fe80::2".parse().unwrap()),
            ]
        );

        // DiscoveryCache rejects all-invalid updates without clobbering an existing valid peer.
        let mut cache = DiscoveryCache::new();
        let t0 = Instant::now();
        let mut good = sample_peer("peer-a", "node-a", "mesh-1", 42420);
        good.addrs = vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))];
        good.observed_at = t0;
        assert!(cache.upsert(good));

        let mut poison = sample_peer("peer-a", "node-a", "mesh-1", 42420);
        poison.addrs = vec![
            "127.0.0.1".parse().unwrap(),
            "::ffff:169.254.169.254".parse().unwrap(),
        ];
        poison.observed_at = t0 + Duration::from_secs(1);
        assert!(!cache.upsert(poison));

        let peers = cache.peers(t0 + Duration::from_secs(2), None);
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].addrs, vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))]);
    }

    #[test]
    fn enforces_cache_txt_and_addr_caps() {
        // 1. MAX_CACHED_PEERS prevents flood eviction of established peers.
        let mut cache = DiscoveryCache::new();
        let t0 = Instant::now();
        for i in 0..MAX_CACHED_PEERS {
            let mut peer = sample_peer(
                &format!("inst-{i}"),
                &format!("node-{i:04}"),
                "mesh-1",
                40000 + (i as u16),
            );
            peer.observed_at = t0;
            assert!(cache.upsert(peer));
        }
        assert_eq!(cache.len(), MAX_CACHED_PEERS);

        // Flood peer beyond cap is refused.
        let mut flood = sample_peer("flood", "node-flood", "mesh-1", 49999);
        flood.observed_at = t0 + Duration::from_secs(1);
        assert!(!cache.upsert(flood));
        assert_eq!(cache.len(), MAX_CACHED_PEERS);

        // Existing peer can still refresh in place while cache is full.
        let mut refresh = sample_peer("inst-0", "node-0000", "mesh-1", 40000);
        refresh.observed_at = t0 + Duration::from_secs(1);
        assert!(cache.upsert(refresh));
        assert_eq!(cache.len(), MAX_CACHED_PEERS);

        // 2. MAX_TXT_RECORDS (32) and MAX_TXT_BYTES (2048) in decode_txt_rdata and DiscoveryCache.
        let many_entries: Vec<String> = (0..64).map(|i| format!("k{i:02}=v{i}")).collect();
        let encoded_many = encode_txt_rdata(&many_entries).unwrap();
        let decoded_many = decode_txt_rdata(&encoded_many).unwrap();
        assert_eq!(decoded_many.len(), MAX_TXT_RECORDS);

        let large_entries: Vec<String> = (0..20)
            .map(|i| format!("big{i:02}={}", "x".repeat(200)))
            .collect();
        let encoded_large = encode_txt_rdata(&large_entries).unwrap();
        let decoded_large = decode_txt_rdata(&encoded_large).unwrap();
        let total_decoded_bytes: usize = decoded_large.iter().map(|(k, v)| k.len() + v.len()).sum();
        assert!(total_decoded_bytes <= MAX_TXT_BYTES);
        assert!(decoded_large.len() < 20);

        let mut big_txt_peer = sample_peer("big-txt", "node-big-txt", "mesh-1", 42000);
        big_txt_peer.txt.clear();
        for i in 0..50 {
            big_txt_peer.txt.insert(format!("k{i:02}"), "y".repeat(120));
        }
        let mut txt_cache = DiscoveryCache::new();
        assert!(txt_cache.upsert(big_txt_peer));
        let stored = txt_cache.peers(Instant::now(), None);
        assert_eq!(stored.len(), 1);
        assert!(stored[0].txt.len() <= MAX_TXT_RECORDS);
        let stored_bytes: usize = stored[0].txt.iter().map(|(k, v)| k.len() + v.len()).sum();
        assert!(stored_bytes <= MAX_TXT_BYTES);

        // 3. MAX_ADDRS_PER_PEER (8) in decode_response and DiscoveryCache.
        let mut many_addrs = sample_peer("many-addrs", "node-addrs", "mesh-1", 42001);
        many_addrs.addrs = (1..=16)
            .map(|octet| IpAddr::V4(Ipv4Addr::new(10, 1, 0, octet)))
            .collect();
        let pkt = encode_announcement(&many_addrs, MDNS_SERVICE_TYPE, 120).unwrap();
        let decoded = decode_response(&pkt, MDNS_SERVICE_TYPE, Instant::now()).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].addrs.len(), MAX_ADDRS_PER_PEER);

        let mut addr_cache = DiscoveryCache::new();
        assert!(addr_cache.upsert(many_addrs));
        let stored = addr_cache.peers(Instant::now(), None);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].addrs.len(), MAX_ADDRS_PER_PEER);
    }

    #[test]
    fn anti_overwrite_keying_and_mesh_conflict() {
        let mut cache = DiscoveryCache::new();
        let t0 = Instant::now();

        let mut p1 = sample_peer("studio-a", "node-1", "mesh-a", 42001);
        p1.observed_at = t0;
        let mut p2 = sample_peer("studio-a", "node-2", "mesh-a", 42002);
        p2.observed_at = t0;

        // Distinct node_ids sharing an instance_name cannot overwrite each other.
        assert!(cache.upsert(p1));
        assert!(cache.upsert(p2));
        assert_eq!(cache.len(), 2);

        // Attacker with empty node_id claiming the same instance_name is rejected (normal + goodbye).
        let mut spoof_no_node = sample_peer("STUDIO-A", "", "mesh-a", 55555);
        spoof_no_node.observed_at = t0 + Duration::from_secs(1);
        assert!(!cache.upsert(spoof_no_node.clone()));

        spoof_no_node.ttl = Duration::ZERO;
        assert!(!cache.upsert(spoof_no_node));
        assert!(!cache.take_requery_needed());
        assert_eq!(cache.len(), 2);

        // Conflicting mesh_id for an existing node_id is rejected (normal + goodbye).
        let mut wrong_mesh = sample_peer("studio-a", "node-1", "mesh-evil", 42001);
        wrong_mesh.observed_at = t0 + Duration::from_secs(2);
        assert!(!cache.upsert(wrong_mesh.clone()));

        wrong_mesh.ttl = Duration::ZERO;
        assert!(!cache.upsert(wrong_mesh));
        assert!(!cache.take_requery_needed());

        let active = cache.peers(t0 + Duration::from_secs(3), Some("mesh-a"));
        assert_eq!(active.len(), 2);

        // remove_instance removes all entries matching instance_name case-insensitively.
        assert!(cache.remove_instance("STUDIO-A"));
        assert!(cache.is_empty());
    }

    #[tokio::test]
    async fn goodbye_hold_requeries_and_survives_spoofed_goodbye_on_refresh() {
        // Spoofed goodbye triggers a verification re-query, and a refresh cancels the pending goodbye.
        let p1 = sample_peer("studio-a", "node-a", "mesh-1", 51820);
        let transport_spoofed = MockTransport::new(vec![
            encode_announcement(&p1, MDNS_SERVICE_TYPE, 120).unwrap(),
            encode_announcement(&p1, MDNS_SERVICE_TYPE, 0).unwrap(),
            encode_announcement(&p1, MDNS_SERVICE_TYPE, 120).unwrap(),
        ]);
        let mut cache = DiscoveryCache::new();
        let peers = discover_peers_into_cache(
            &transport_spoofed,
            &mut cache,
            Duration::from_millis(60),
            Some("mesh-1"),
        )
        .await
        .unwrap();
        assert_eq!(transport_spoofed.sent.lock().unwrap().len(), 2);
        assert_eq!(peers.len(), 1);
        // Peer survives past GOODBYE_HOLD_DURATION because the refresh cancelled the spoofed goodbye.
        let later = cache.peers(
            Instant::now() + GOODBYE_HOLD_DURATION + Duration::from_secs(5),
            Some("mesh-1"),
        );
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].node_id, "node-a");

        // Genuine goodbye (no refresh): triggers re-query, holds for 1s, then evicts.
        let transport_genuine = MockTransport::new(vec![
            encode_announcement(&p1, MDNS_SERVICE_TYPE, 120).unwrap(),
            encode_announcement(&p1, MDNS_SERVICE_TYPE, 0).unwrap(),
        ]);
        let mut genuine_cache = DiscoveryCache::new();
        let before_hold_end = discover_peers_into_cache(
            &transport_genuine,
            &mut genuine_cache,
            Duration::from_millis(60),
            Some("mesh-1"),
        )
        .await
        .unwrap();
        assert_eq!(transport_genuine.sent.lock().unwrap().len(), 2);
        assert_eq!(before_hold_end.len(), 1);

        let after_hold_end = genuine_cache.peers(
            Instant::now() + GOODBYE_HOLD_DURATION + Duration::from_millis(10),
            Some("mesh-1"),
        );
        assert!(after_hold_end.is_empty());
    }

    #[test]
    fn clamps_excessive_ttl_to_max_ttl_secs() {
        let t0 = Instant::now();
        let mut peer = sample_peer("long-ttl", "node-ttl", "mesh-a", 42420);
        peer.observed_at = t0;
        peer.ttl = Duration::from_secs(u64::from(u32::MAX));

        // 1. decode_response clamps u32::MAX TTL to MAX_TTL_SECS (240s).
        let pkt = encode_announcement(&peer, MDNS_SERVICE_TYPE, u32::MAX).unwrap();
        let decoded = decode_response(&pkt, MDNS_SERVICE_TYPE, t0).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].ttl, Duration::from_secs(u64::from(MAX_TTL_SECS)));

        // 2. DiscoveryCache::upsert also clamps programmatic u32::MAX TTL and expires at t0 + 240s.
        let mut cache = DiscoveryCache::new();
        assert!(cache.upsert(peer));
        let active = cache.peers(
            t0 + Duration::from_secs(u64::from(MAX_TTL_SECS) - 1),
            Some("mesh-a"),
        );
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].ttl, Duration::from_secs(u64::from(MAX_TTL_SECS)));

        let expired = cache.peers(
            t0 + Duration::from_secs(u64::from(MAX_TTL_SECS)),
            Some("mesh-a"),
        );
        assert!(expired.is_empty());
        assert!(cache.is_empty());
    }

    #[test]
    fn insert_time_mesh_filter_blocks_foreign_mesh_flood() {
        let t0 = Instant::now();
        let mut cache = DiscoveryCache::with_mesh_filter("mesh-a");

        // 300 foreign-mesh flood peers (> MAX_CACHED_PEERS) are rejected before capacity checks.
        for i in 0..300 {
            let mut foreign = sample_peer(
                &format!("foreign-{i}"),
                &format!("node-foreign-{i:04}"),
                "mesh-evil",
                40000 + (i as u16),
            );
            foreign.observed_at = t0;
            assert!(!cache.upsert(foreign));
        }
        assert!(cache.is_empty());

        // Valid mesh-a peer is still admitted cleanly.
        let mut good = sample_peer("studio-a", "node-good", "mesh-a", 42420);
        good.observed_at = t0;
        assert!(cache.upsert(good));
        assert_eq!(cache.len(), 1);

        // set_mesh_filter evicts entries that no longer match the new filter.
        cache.set_mesh_filter(Some("mesh-b".to_owned()));
        assert!(cache.is_empty());
    }

    #[test]
    fn response_source_validation_rejects_off_link_and_invalid_sources() {
        let rejected: &[&str] = &[
            "8.8.8.8",
            "203.0.113.5",
            "0.0.0.0",
            "0.1.2.3",
            "224.0.0.251",
            "255.255.255.255",
            "169.254.169.254",
            "::ffff:8.8.8.8",
            "::ffff:169.254.169.254",
            "2001:db8::1",
            "fd00:ec2::254",
            "ff02::1",
            "::",
        ];
        for raw in rejected {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(
                !is_valid_response_source(ip),
                "expected source {raw} to be rejected"
            );
        }

        let accepted: &[&str] = &[
            "192.168.1.50",
            "10.0.0.5",
            "172.16.0.1",
            "100.64.1.2",
            "169.254.1.2",
            "fe80::1",
            "fd00::1",
            "127.0.0.1",
            "::1",
            "::ffff:192.168.1.50",
        ];
        for raw in accepted {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(
                is_valid_response_source(ip),
                "expected source {raw} to be accepted"
            );
        }
    }
}
