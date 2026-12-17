//! The mDNS DNS-SD packet codec (`pen/internal/mdns/wire.go`): names with RFC 1035 compression on decode and none on
//! encode, TXT, SRV, A and AAAA, the PTR query, announcements, goodbyes and RFC 6762 §6.7 legacy unicast replies.
//!
//! Decoded names keep Go's bytes, read as text the way Go's `strings.ToLower` would see them (an invalid UTF-8 byte
//! is one U+FFFD), so every comparison after `normalize_name` equals Go's. TXT entries stay raw bytes because their
//! byte lengths count against the TXT caps.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};

use super::record::Record;
use crate::directaddrs::{go_to_lower, lossy};

/// The DNS-SD service name of Pen 2 LAN peers.
pub const SERVICE_TYPE: &str = "_pen._tcp.local.";
/// The IPv4 mDNS multicast group.
pub const MULTICAST_IPV4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// The mDNS UDP port.
pub const PORT: u16 = 5353;
/// The IPv4 mDNS multicast endpoint.
pub const MULTICAST_ADDR_V4: SocketAddr = SocketAddr::V4(SocketAddrV4::new(MULTICAST_IPV4, PORT));
/// The default record TTL in seconds.
pub const DEFAULT_TTL: u32 = 120;
/// The most questions of one query an advertiser looks at, and echoes in a legacy reply.
pub const MAX_QUESTIONS_PER_PACKET: usize = 8;
/// The most TXT strings kept from one record.
pub const MAX_TXT_RECORDS: usize = 32;
/// The most TXT bytes kept from one record.
pub const MAX_TXT_BYTES: usize = 2048;
/// The largest TTL of an RFC 6762 §6.7 legacy unicast reply.
pub const LEGACY_UNICAST_MAX_TTL: u32 = 10;

/// DNS type A.
pub const TYPE_A: u16 = 1;
/// DNS type PTR.
pub const TYPE_PTR: u16 = 12;
/// DNS type TXT.
pub const TYPE_TXT: u16 = 16;
/// DNS type AAAA.
pub const TYPE_AAAA: u16 = 28;
/// DNS type SRV.
pub const TYPE_SRV: u16 = 33;
/// DNS class IN.
pub const CLASS_IN: u16 = 1;
/// Class IN with the mDNS cache-flush bit.
pub const CLASS_CACHE_FLUSH: u16 = 0x8001;
/// The QR bit.
pub const FLAG_RESPONSE: u16 = 0x8000;
/// The AA bit.
pub const FLAG_AUTH: u16 = 0x0400;

const DNS_HEADER_SIZE: usize = 12;
const MAX_LABEL_LEN: usize = 63;
const MAX_NAME_LEN: usize = 255;
const MAX_POINTER_JUMPS: usize = 16;
const MAX_RECORDS: usize = 128;

/// Why a packet or name could not be encoded or decoded (Go's `Err*` values in `wire.go:53`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error("mdns: packet too short")]
    PacketTooShort,
    #[error("mdns: invalid DNS name")]
    InvalidName,
    #[error("mdns: DNS label exceeds 63 bytes")]
    LabelTooLong,
    #[error("mdns: DNS name exceeds 255 bytes")]
    NameTooLong,
    #[error("mdns: DNS compression pointer loop")]
    CompressionLoop,
    #[error("mdns: DNS compression pointer out of bounds")]
    CompressionBounds,
    #[error("mdns: malformed resource record: {0}")]
    MalformedRecord(&'static str),
    #[error("mdns: too many DNS records in packet")]
    RecordCountTooHigh,
}

impl WireError {
    /// The name of Go's sentinel error (`ErrPacketTooShort` and so on), as the vectors write it.
    pub fn go_name(&self) -> &'static str {
        match self {
            WireError::PacketTooShort => "ErrPacketTooShort",
            WireError::InvalidName => "ErrInvalidName",
            WireError::LabelTooLong => "ErrLabelTooLong",
            WireError::NameTooLong => "ErrNameTooLong",
            WireError::CompressionLoop => "ErrCompressionLoop",
            WireError::CompressionBounds => "ErrCompressionBounds",
            WireError::MalformedRecord(_) => "ErrMalformedRecord",
            WireError::RecordCountTooHigh => "ErrRecordCountTooHigh",
        }
    }
}

/// The 12-byte DNS header.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Header {
    pub id: u16,
    pub flags: u16,
    pub qd_count: u16,
    pub an_count: u16,
    pub ns_count: u16,
    pub ar_count: u16,
}

/// A question entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    pub qtype: u16,
    pub class: u16,
}

/// SRV RDATA.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SrvData {
    pub priority: u16,
    pub weight: u16,
    pub port: u16,
    pub target: String,
}

/// A resource record. On encode, a non-empty `rdata` is written as is; otherwise the typed field of `rtype` is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceRecord {
    pub name: String,
    pub rtype: u16,
    pub class: u16,
    pub ttl: u32,
    pub rdata: Vec<u8>,
    /// PTR target.
    pub target: String,
    pub srv: Option<SrvData>,
    /// TXT strings, raw.
    pub txt: Vec<Vec<u8>>,
    /// A or AAAA address.
    pub addr: Option<IpAddr>,
}

/// A decoded mDNS packet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub header: Header,
    pub questions: Vec<Question>,
    pub answers: Vec<ResourceRecord>,
    pub authorities: Vec<ResourceRecord>,
    pub additionals: Vec<ResourceRecord>,
}

impl Message {
    /// Whether the QR bit is set.
    pub fn is_response(&self) -> bool {
        self.header.flags & FLAG_RESPONSE != 0
    }
}

/// Lowercases a DNS name and ensures a trailing dot (`wire.go:118`).
pub fn normalize_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." {
        return ".".to_owned();
    }
    let mut out = go_to_lower(trimmed);
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

/// `<instance>.<service>` in canonical form (`wire.go:131`). The instance keeps its case unless it already ends in
/// the service.
pub fn full_instance_name(instance: &str, service: &str) -> String {
    let svc = normalize_name(service);
    let inst = instance.trim();
    if inst.is_empty() {
        return svc;
    }
    let lower = go_to_lower(inst);
    let suffix = format!(".{svc}");
    if lower.ends_with(&suffix) || format!("{lower}.").ends_with(&suffix) {
        return normalize_name(inst);
    }
    format!("{}.{svc}", inst.strip_suffix('.').unwrap_or(inst))
}

/// Encodes a name into wire labels without compression (`wire.go:146`).
pub fn encode_name(name: &str) -> Result<Vec<u8>, WireError> {
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    if trimmed.is_empty() {
        return Ok(vec![0]);
    }
    let mut out = Vec::with_capacity(trimmed.len() + 2);
    for label in trimmed.split('.') {
        if label.is_empty() {
            return Err(WireError::InvalidName);
        }
        if label.len() > MAX_LABEL_LEN {
            return Err(WireError::LabelTooLong);
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    if out.len() > MAX_NAME_LEN {
        return Err(WireError::NameTooLong);
    }
    Ok(out)
}

/// Decodes a name at offset with RFC 1035 compression pointers, strict bounds and cycle checks (`wire.go:176`).
/// Returns the name (labels joined by dots, with the trailing dot) and the offset after it.
pub fn decode_name(pkt: &[u8], offset: usize) -> Result<(String, usize), WireError> {
    if offset >= pkt.len() {
        return Err(WireError::PacketTooShort);
    }
    let mut labels: Vec<&[u8]> = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut pos = offset;
    let mut next_pos = 0;
    let mut jumped = false;
    let mut jumps = 0;
    let mut total = 0usize;
    loop {
        let Some(&len) = pkt.get(pos) else {
            return Err(WireError::PacketTooShort);
        };
        let len = len as usize;
        if len == 0 {
            if !jumped {
                next_pos = pos + 1;
            }
            total += 1;
            if total > MAX_NAME_LEN {
                return Err(WireError::NameTooLong);
            }
            break;
        }
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= pkt.len() {
                return Err(WireError::PacketTooShort);
            }
            let ptr = ((len & 0x3F) << 8) | pkt[pos + 1] as usize;
            if ptr >= pkt.len() {
                return Err(WireError::CompressionBounds);
            }
            if !visited.insert(pos) || ptr == pos {
                return Err(WireError::CompressionLoop);
            }
            jumps += 1;
            if jumps > MAX_POINTER_JUMPS {
                return Err(WireError::CompressionLoop);
            }
            if !jumped {
                next_pos = pos + 2;
                jumped = true;
            }
            pos = ptr;
            continue;
        }
        if len & 0xC0 != 0 {
            return Err(WireError::InvalidName);
        }
        if pos + 1 + len > pkt.len() {
            return Err(WireError::PacketTooShort);
        }
        if !visited.insert(pos) {
            return Err(WireError::CompressionLoop);
        }
        labels.push(&pkt[pos + 1..pos + 1 + len]);
        total += 1 + len;
        if total > MAX_NAME_LEN {
            return Err(WireError::NameTooLong);
        }
        pos += 1 + len;
    }
    if labels.is_empty() {
        return Ok((".".to_owned(), next_pos));
    }
    let mut raw = labels.join(&b"."[..]);
    raw.push(b'.');
    Ok((lossy(&raw), next_pos))
}

/// Encodes TXT strings as length-prefixed character-strings; no entries is one empty string (`wire.go:265`).
pub fn encode_txt<E: AsRef<[u8]>>(entries: &[E]) -> Result<Vec<u8>, WireError> {
    if entries.is_empty() {
        return Ok(vec![0]);
    }
    let mut out = Vec::new();
    for e in entries {
        let e = e.as_ref();
        if e.len() > 255 {
            return Err(WireError::MalformedRecord("TXT entry exceeds 255 bytes"));
        }
        out.push(e.len() as u8);
        out.extend_from_slice(e);
    }
    Ok(out)
}

/// Decodes TXT RDATA, skipping empty strings and stopping silently at `MAX_TXT_RECORDS` or `MAX_TXT_BYTES`
/// (`wire.go:281`).
pub fn decode_txt(rdata: &[u8]) -> Result<Vec<Vec<u8>>, WireError> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut total = 0;
    while pos < rdata.len() {
        let n = rdata[pos] as usize;
        pos += 1;
        if pos + n > rdata.len() {
            return Err(WireError::MalformedRecord("truncated TXT entry"));
        }
        if n > 0 {
            if out.len() >= MAX_TXT_RECORDS || total + n > MAX_TXT_BYTES {
                break;
            }
            out.push(rdata[pos..pos + n].to_vec());
            total += n;
        }
        pos += n;
        if pos > MAX_TXT_BYTES + MAX_TXT_RECORDS {
            break;
        }
    }
    Ok(out)
}

/// Encodes SRV RDATA (`wire.go:312`).
pub fn encode_srv(srv: &SrvData) -> Result<Vec<u8>, WireError> {
    let target = encode_name(&srv.target)?;
    let mut out = Vec::with_capacity(6 + target.len());
    out.extend_from_slice(&srv.priority.to_be_bytes());
    out.extend_from_slice(&srv.weight.to_be_bytes());
    out.extend_from_slice(&srv.port.to_be_bytes());
    out.extend_from_slice(&target);
    Ok(out)
}

fn write_rr(buf: &mut Vec<u8>, rr: &ResourceRecord) -> Result<(), WireError> {
    let name = encode_name(&rr.name)?;
    let rdata = if rr.rdata.is_empty() {
        match rr.rtype {
            TYPE_PTR => encode_name(&rr.target)?,
            TYPE_SRV => encode_srv(
                rr.srv
                    .as_ref()
                    .ok_or(WireError::MalformedRecord("missing SRV payload"))?,
            )?,
            TYPE_TXT => encode_txt(&rr.txt)?,
            TYPE_A => match rr.addr {
                Some(IpAddr::V4(a)) => a.octets().to_vec(),
                _ => return Err(WireError::MalformedRecord("invalid A record address")),
            },
            TYPE_AAAA => match rr.addr {
                Some(IpAddr::V6(a)) => a.octets().to_vec(),
                _ => return Err(WireError::MalformedRecord("invalid AAAA record address")),
            },
            _ => Vec::new(),
        }
    } else {
        rr.rdata.clone()
    };
    if rdata.len() > 0xFFFF {
        return Err(WireError::MalformedRecord("RDATA exceeds 65535 bytes"));
    }
    buf.extend_from_slice(&name);
    buf.extend_from_slice(&rr.rtype.to_be_bytes());
    buf.extend_from_slice(&rr.class.to_be_bytes());
    buf.extend_from_slice(&rr.ttl.to_be_bytes());
    buf.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    buf.extend_from_slice(&rdata);
    Ok(())
}

/// Serializes a message (`wire.go:326`). The header counts are the section lengths, whatever `header` says.
pub fn encode_message(msg: &Message) -> Result<Vec<u8>, WireError> {
    let mut buf = Vec::with_capacity(512);
    for v in [
        msg.header.id,
        msg.header.flags,
        msg.questions.len() as u16,
        msg.answers.len() as u16,
        msg.authorities.len() as u16,
        msg.additionals.len() as u16,
    ] {
        buf.extend_from_slice(&v.to_be_bytes());
    }
    for q in &msg.questions {
        buf.extend_from_slice(&encode_name(&q.name)?);
        buf.extend_from_slice(&q.qtype.to_be_bytes());
        buf.extend_from_slice(&q.class.to_be_bytes());
    }
    for rr in msg
        .answers
        .iter()
        .chain(&msg.authorities)
        .chain(&msg.additionals)
    {
        write_rr(&mut buf, rr)?;
    }
    Ok(buf)
}

fn u16_at(pkt: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([pkt[at], pkt[at + 1]])
}

/// Parses a packet with strict bounds checks (`wire.go:428`).
pub fn decode_message(pkt: &[u8]) -> Result<Message, WireError> {
    if pkt.len() < DNS_HEADER_SIZE {
        return Err(WireError::PacketTooShort);
    }
    let header = Header {
        id: u16_at(pkt, 0),
        flags: u16_at(pkt, 2),
        qd_count: u16_at(pkt, 4),
        an_count: u16_at(pkt, 6),
        ns_count: u16_at(pkt, 8),
        ar_count: u16_at(pkt, 10),
    };
    let total = header.qd_count as usize
        + header.an_count as usize
        + header.ns_count as usize
        + header.ar_count as usize;
    if total > MAX_RECORDS {
        return Err(WireError::RecordCountTooHigh);
    }
    let mut msg = Message {
        header,
        ..Default::default()
    };
    let mut pos = DNS_HEADER_SIZE;
    for _ in 0..header.qd_count {
        let (name, next) = decode_name(pkt, pos)?;
        if next + 4 > pkt.len() {
            return Err(WireError::PacketTooShort);
        }
        msg.questions.push(Question {
            name,
            qtype: u16_at(pkt, next),
            class: u16_at(pkt, next + 2),
        });
        pos = next + 4;
    }
    msg.answers = decode_section(pkt, &mut pos, header.an_count)?;
    msg.authorities = decode_section(pkt, &mut pos, header.ns_count)?;
    msg.additionals = decode_section(pkt, &mut pos, header.ar_count)?;
    Ok(msg)
}

fn decode_section(
    pkt: &[u8],
    pos: &mut usize,
    count: u16,
) -> Result<Vec<ResourceRecord>, WireError> {
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let (name, next) = decode_name(pkt, *pos)?;
        if next + 10 > pkt.len() {
            return Err(WireError::PacketTooShort);
        }
        let rtype = u16_at(pkt, next);
        let class = u16_at(pkt, next + 2);
        let ttl = u32::from_be_bytes([pkt[next + 4], pkt[next + 5], pkt[next + 6], pkt[next + 7]]);
        let rd_len = u16_at(pkt, next + 8) as usize;
        let start = next + 10;
        let end = start + rd_len;
        if end > pkt.len() {
            return Err(WireError::PacketTooShort);
        }
        let mut rr = ResourceRecord {
            name,
            rtype,
            class,
            ttl,
            rdata: pkt[start..end].to_vec(),
            ..Default::default()
        };
        match rtype {
            TYPE_PTR => {
                let (target, consumed) = decode_name(pkt, start)?;
                if consumed != end {
                    return Err(WireError::MalformedRecord("trailing bytes in PTR RDATA"));
                }
                rr.target = target;
            }
            TYPE_SRV => {
                if rd_len < 7 {
                    return Err(WireError::MalformedRecord("SRV RDATA too short"));
                }
                let (target, consumed) = decode_name(pkt, start + 6)?;
                if consumed != end {
                    return Err(WireError::MalformedRecord("trailing bytes in SRV RDATA"));
                }
                rr.srv = Some(SrvData {
                    priority: u16_at(pkt, start),
                    weight: u16_at(pkt, start + 2),
                    port: u16_at(pkt, start + 4),
                    target,
                });
            }
            TYPE_TXT => rr.txt = decode_txt(&rr.rdata)?,
            TYPE_A => {
                if rd_len != 4 {
                    return Err(WireError::MalformedRecord("A record length != 4"));
                }
                let b = &rr.rdata;
                rr.addr = Some(IpAddr::V4(Ipv4Addr::new(b[0], b[1], b[2], b[3])));
            }
            TYPE_AAAA => {
                if rd_len != 16 {
                    return Err(WireError::MalformedRecord("AAAA record length != 16"));
                }
                let mut a = [0u8; 16];
                a.copy_from_slice(&rr.rdata);
                rr.addr = Some(IpAddr::V6(a.into()));
            }
            _ => {}
        }
        out.push(rr);
        *pos = end;
    }
    Ok(out)
}

/// The standard PTR query for service (`SERVICE_TYPE` when blank) (`wire.go:573`).
pub fn build_query(service: &str) -> Result<Vec<u8>, WireError> {
    let service = if service.trim().is_empty() {
        SERVICE_TYPE
    } else {
        service
    };
    encode_message(&Message {
        questions: vec![Question {
            name: normalize_name(service),
            qtype: TYPE_PTR,
            class: CLASS_IN,
        }],
        ..Default::default()
    })
}

/// A DNS-SD response with PTR, SRV, TXT and A/AAAA records for rec; ttl 0 is a goodbye (`wire.go:598`).
pub fn build_announcement(rec: &Record, service: &str, ttl: u32) -> Result<Vec<u8>, WireError> {
    build_response(0, &[], rec, service, ttl, true)
}

/// An RFC 6762 §6.7 legacy unicast reply: the query id and at most `MAX_QUESTIONS_PER_PACKET` questions echoed,
/// cache-flush bits cleared, TTL capped at 10 s (`wire.go:605`).
pub fn build_legacy_unicast_reply(
    query_id: u16,
    questions: &[Question],
    rec: &Record,
    service: &str,
    ttl: u32,
) -> Result<Vec<u8>, WireError> {
    let ttl = if ttl == 0 || ttl > LEGACY_UNICAST_MAX_TTL {
        LEGACY_UNICAST_MAX_TTL
    } else {
        ttl
    };
    let questions = &questions[..questions.len().min(MAX_QUESTIONS_PER_PACKET)];
    build_response(query_id, questions, rec, service, ttl, false)
}

/// A TTL 0 announcement signalling departure (RFC 6762 §10.1).
pub fn build_goodbye(rec: &Record, service: &str) -> Result<Vec<u8>, WireError> {
    build_announcement(rec, service, 0)
}

fn build_response(
    query_id: u16,
    questions: &[Question],
    rec: &Record,
    service: &str,
    ttl: u32,
    cache_flush: bool,
) -> Result<Vec<u8>, WireError> {
    let service = if service.trim().is_empty() {
        SERVICE_TYPE
    } else {
        service
    };
    let svc = normalize_name(service);
    let mut instance = rec.instance.as_str();
    if instance.trim().is_empty() {
        instance = &rec.node_id;
    }
    if instance.trim().is_empty() {
        return Err(WireError::MalformedRecord(
            "record missing Instance and NodeID",
        ));
    }
    let full = full_instance_name(instance, &svc);
    let mut host = normalize_name(&rec.host_name);
    if host == "." {
        host = normalize_name(&format!("{instance}.local."));
    }
    let class = if cache_flush {
        CLASS_CACHE_FLUSH
    } else {
        CLASS_IN
    };
    let answers = vec![ResourceRecord {
        name: svc.clone(),
        rtype: TYPE_PTR,
        class: CLASS_IN,
        ttl,
        target: full.clone(),
        ..Default::default()
    }];
    let mut additionals = vec![
        ResourceRecord {
            name: full.clone(),
            rtype: TYPE_SRV,
            class,
            ttl,
            srv: Some(SrvData {
                priority: 0,
                weight: 0,
                port: rec.port,
                target: host.clone(),
            }),
            ..Default::default()
        },
        ResourceRecord {
            name: full,
            rtype: TYPE_TXT,
            class,
            ttl,
            txt: record_to_txt(rec)
                .into_iter()
                .map(String::into_bytes)
                .collect(),
            ..Default::default()
        },
    ];
    for addr in &rec.addresses {
        let addr = addr.to_canonical();
        let rtype = if addr.is_ipv4() { TYPE_A } else { TYPE_AAAA };
        additionals.push(ResourceRecord {
            name: host.clone(),
            rtype,
            class,
            ttl,
            addr: Some(addr),
            ..Default::default()
        });
    }
    let questions = questions
        .iter()
        .take(MAX_QUESTIONS_PER_PACKET)
        .map(|q| Question {
            name: normalize_name(&q.name),
            qtype: q.qtype,
            class: q.class & 0x7FFF,
        })
        .collect();
    encode_message(&Message {
        header: Header {
            id: query_id,
            flags: FLAG_RESPONSE | FLAG_AUTH,
            ..Default::default()
        },
        questions,
        answers,
        additionals,
        ..Default::default()
    })
}

/// The TXT strings of rec: its TXT map with `node`, `mesh`, `ver` and `caps` set from the typed fields when
/// those are non-empty, sorted by key, each `k=v` (`wire.go:719`).
pub fn record_to_txt(rec: &Record) -> Vec<String> {
    let mut kv: std::collections::BTreeMap<&str, String> = rec
        .txt
        .iter()
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    if !rec.node_id.is_empty() {
        kv.insert("node", rec.node_id.clone());
    }
    if !rec.mesh_id.is_empty() {
        kv.insert("mesh", rec.mesh_id.clone());
    }
    if !rec.version.is_empty() {
        kv.insert("ver", rec.version.clone());
    }
    if !rec.caps.is_empty() {
        kv.insert("caps", rec.caps.join(","));
    }
    kv.into_iter().map(|(k, v)| format!("{k}={v}")).collect()
}
