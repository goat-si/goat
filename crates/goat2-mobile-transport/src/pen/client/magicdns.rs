//! Quad100 MagicDNS resolver (ported from the deleted Go phone client's `magicnames.go`).

use crate::pen::pathrace::validate_magicdns_answer;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

// ---- Quad100 MagicDNS resolver (ported from the deleted Go phone client's magicnames.go) ----

/// Parses a `<name>.<tailnet>.ts.net:<port>` MagicDNS hint into `(hostname, port)`.
pub fn parse_magicdns_hint(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    let (host, port_str) = trimmed.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;
    if port == 0 || port.to_string() != port_str {
        return None;
    }
    let host_clean = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if !host_clean.ends_with(".ts.net")
        || host_clean.len() > 253
        || host_clean.split('.').count() < 4
    {
        return None;
    }
    if host_clean.split('.').any(|label| {
        label.is_empty()
            || label.starts_with('-')
            || label.ends_with('-')
            || label.len() > 63
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return None;
    }
    Some((host_clean, port))
}

pub(super) fn build_dns_query(tx_id: u16, host: &str, qtype: u16) -> Option<Vec<u8>> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&tx_id.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // standard recursive query
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0); // root label
    pkt.extend_from_slice(&qtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
    Some(pkt)
}

// Return the expanded wire name and advance past the encoded name only. Restrict
// compression pointers to earlier data and bound both traversal and expanded size.
pub(super) fn dns_name(pkt: &[u8], off: &mut usize) -> Option<Vec<u8>> {
    let mut pos = *off;
    let mut end = None;
    let mut name = Vec::new();
    for _ in 0..=255 {
        let len = usize::from(*pkt.get(pos)?);
        if len & 0xc0 == 0xc0 {
            let target = ((len & 63) << 8) | usize::from(*pkt.get(pos + 1)?);
            if !(12..pos).contains(&target) {
                return None;
            }
            end.get_or_insert(pos + 2);
            pos = target;
            continue;
        }
        if len > 63 || name.len() + len + 1 > 255 {
            return None;
        }
        name.extend_from_slice(pkt.get(pos..pos + 1 + len)?);
        pos += 1 + len;
        if len == 0 {
            *off = end.unwrap_or(pos);
            return Some(name);
        }
    }
    None
}

pub(super) fn dns_question_end(pkt: &[u8], query: &[u8]) -> Option<usize> {
    if pkt.len() < 12 || pkt[..2] != query[..2] || pkt[2] & 0xf8 != 0x80 || pkt[4..6] != [0, 1] {
        return None;
    }
    let mut off = 12;
    let name = dns_name(pkt, &mut off)?;
    let split = query.len() - 4;
    if !name.eq_ignore_ascii_case(&query[12..split]) || pkt.get(off..off + 4)? != &query[split..] {
        return None;
    }
    Some(off + 4)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DnsAnswer {
    Addresses(Vec<IpAddr>),
    OutsideTailnet,
}

pub(super) fn parse_dns_response_ips(pkt: &[u8], query: &[u8]) -> Option<DnsAnswer> {
    let mut off = dns_question_end(pkt, query)?;
    if pkt[2] & 2 != 0 || pkt[3] & 15 != 0 {
        return None;
    }
    let mut ips = Vec::new();
    let mut class_mismatch = false;
    let split = query.len() - 4;
    for _ in 0..u16::from_be_bytes([pkt[6], pkt[7]]) {
        let owner = dns_name(pkt, &mut off)?;
        let hdr = pkt.get(off..off + 10)?;
        off += 10;
        let len = usize::from(u16::from_be_bytes([hdr[8], hdr[9]]));
        let data = pkt.get(off..off + len)?;
        off += len;
        let ip = match u16::from_be_bytes([hdr[0], hdr[1]]) {
            1 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?)),
            28 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(data).ok()?)),
            _ => continue,
        };
        // Even an unrelated address poisons the whole result if outside the tailnet.
        if !crate::pen::pathrace::is_tailscale_ip(ip) {
            return Some(DnsAnswer::OutsideTailnet);
        }
        if hdr[2..4] != [0, 1] {
            class_mismatch = true;
            continue;
        }
        if owner.eq_ignore_ascii_case(&query[12..split]) && hdr[..2] == query[split..split + 2] {
            ips.push(ip);
        }
    }
    if class_mismatch {
        return None;
    }
    Some(DnsAnswer::Addresses(ips))
}

pub(super) async fn query_dns_once(
    server: SocketAddr,
    host: &str,
    qtype: u16,
) -> Option<DnsAnswer> {
    let mut id = [0; 2];
    crate::pen::identity::fill_random(&mut id).ok()?;
    let query = build_dns_query(u16::from_be_bytes(id), host, qtype)?;
    let bind_addr = if server.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let sock = UdpSocket::bind(bind_addr).await.ok()?;
    sock.connect(server).await.ok()?;
    sock.send(&query).await.ok()?;
    let mut buf = vec![0u8; 65535];
    let n = sock.recv(&mut buf).await.ok()?;
    buf.truncate(n);
    dns_question_end(&buf, &query)?;
    if buf[2] & 2 != 0 {
        // Retry only a matching truncated response, over TCP to the same Quad100 endpoint.
        let mut tcp = TcpStream::connect(server).await.ok()?;
        tcp.write_u16(u16::try_from(query.len()).ok()?).await.ok()?;
        tcp.write_all(&query).await.ok()?;
        let len = tcp.read_u16().await.ok()?;
        buf.resize(usize::from(len), 0);
        tcp.read_exact(&mut buf).await.ok()?;
    }
    parse_dns_response_ips(&buf, &query)
}

/// Resolves a MagicDNS hostname exclusively against `dns_server` (`100.100.100.100:53` in
/// production) and validates EVERY returned IP with `validate_magicdns_answer`. If ANY IP falls
/// outside Tailscale `100.64.0.0/10` or `fd7a:115c:a1e0::/48`, the entire answer is rejected.
pub async fn resolve_magicdns_quad100(
    host: &str,
    dns_server: SocketAddr,
    timeout: Duration,
) -> Option<Vec<IpAddr>> {
    // A missing family (including a silent resolver) cannot erase its sibling.
    // A concrete non-tailnet address still invalidates the entire answer.
    let deadline = tokio::time::Instant::now() + timeout;
    let query = |kind| tokio::time::timeout_at(deadline, query_dns_once(dns_server, host, kind));
    let (v4, v6) = tokio::join!(query(1), query(28));
    let mut ips = Vec::new();
    for answer in [v4, v6].into_iter().filter_map(|a| a.ok().flatten()) {
        match answer {
            DnsAnswer::Addresses(family) => ips.extend(family),
            DnsAnswer::OutsideTailnet => return None,
        }
    }
    validate_magicdns_answer(&ips)
}
