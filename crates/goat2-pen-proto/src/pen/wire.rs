//! Pen 2 relay wire framing, close codes, relay origin canonicalization, cumulative ACKs,
//! v2 tunnel SID/state helpers, and Pairing QR v1/v2 binary codec.

use crate::pen::identity::encode_b64url;
use data_encoding::BASE32_NOPAD;
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use thiserror::Error;
use url::Url;

/// Pen 2 protocol close codes (`pen/internal/wire/wire.go:14-36`).
pub mod close_code {
    pub const NORMAL: u16 = 1000;
    pub const UNSUPPORTED_DATA: u16 = 1003;
    pub const ABNORMAL: u16 = 1006;
    pub const MESSAGE_TOO_BIG: u16 = 1009;
    pub const INTERNAL_ERROR: u16 = 1011;
    pub const CRYPTO: u16 = 4400;
    pub const NOT_ADMITTED: u16 = 4401;
    pub const RELAY_PROTOCOL: u16 = 4402;
    pub const RELAY_AUTH: u16 = 4403;
    pub const OFFLINE: u16 = 4404;
    pub const TIMEOUT: u16 = 4408;
    pub const REPLACED: u16 = 4409;
    pub const CAPS: u16 = 4429;
    pub const OVER_CAP: u16 = 4430;
    pub const NOT_KEPT: u16 = 4507;
    pub const MESH_FULL: u16 = 4508;
    pub const EPOCH: u16 = 4509;
}

pub const CHANNEL_PARAM: &str = "channel";
pub const CHANNEL_CONTROL: &str = "control";

pub const FRAME_OPEN: u8 = 1;
pub const FRAME_DATA: u8 = 2;
pub const FRAME_CLOSE: u8 = 3;

pub const HEADER_LEN: usize = 5;
pub const MAX_RELAY_MESSAGE: usize = 1 << 20;
pub const ACK_EVERY: u64 = 64 << 10;
pub const MAX_ACK: u64 = (1u64 << 53) - 1;

pub const CHALLENGE_PREFIX: &[u8] = b"pen-relay-v1";

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DIAL_RACE_TIMEOUT: Duration = Duration::from_secs(15);
pub const PING_INTERVAL: Duration = Duration::from_secs(30);
pub const INBOUND_SILENCE_WATCHDOG: Duration = Duration::from_secs(60);
pub const TUNNEL_IDLE_CLOSE: Duration = Duration::from_secs(30);

/// Header of a direct upgrade. A phone sends it to ask for adaptive pings, and a node that has them answers with the same
/// one. An older node ignores it, and without it a node pings as it always did.
pub const DIRECT_KEEPALIVE_HEADER: &str = "pen-direct-keepalive";
pub const DIRECT_KEEPALIVE_ADAPTIVE: &str = "adaptive/1";
/// Text messages of a phone on a socket where both sides sent the header: whether a turn or a request runs on it. Such a
/// socket starts active. An older node closes a socket with a text it does not know, so nobody sends them without the header.
pub const DIRECT_LINK_ACTIVE: &str = "active";
pub const DIRECT_LINK_IDLE: &str = "idle";

/// Pre-confirmation Pen link receive queue cap (1 MiB) and post-confirmation cap (16 MiB).
pub const PRE_CONFIRM_RECV_QUEUE_BYTES: usize = 1 << 20;
pub const POST_CONFIRM_RECV_QUEUE_BYTES: usize = 16 << 20;

/// Control services exempt from relay metering (`pen/internal/pathrace/pathrace.go:564-577`).
pub fn is_control_stream(stream: &str, name: &str) -> bool {
    match stream {
        "mesh" | "join" | "account" | "account-phone" | "account-room-key" | "service-pair"
        | "addrs" => true,
        "service" => matches!(name, "goat2" | "goat2-raft"),
        _ => false,
    }
}

/// Map a relay WebSocket close code + reason text: a relay's own refusal sends 4401 with a non-empty
/// reason text, which clients map to 4403 so races continue across other relays (`CONTRACT.md:400`).
pub fn effective_relay_close_code(raw_code: u16, reason: &str) -> u16 {
    if raw_code == close_code::NOT_ADMITTED && !reason.is_empty() {
        close_code::RELAY_AUTH
    } else {
        raw_code
    }
}

/// Build-channel tag (`goat2-pen` release vs `goat2-dev-pen` Dev).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelTag {
    Release,
    Dev,
}

impl ChannelTag {
    pub const fn proto(self) -> &'static str {
        match self {
            Self::Release => "goat2-pen",
            Self::Dev => "goat2-dev-pen",
        }
    }

    pub fn prologue_prefix(self) -> String {
        format!("{}/1", self.proto())
    }

    pub fn join_invite_label(self) -> String {
        format!("{}/1 invite", self.proto())
    }

    pub fn join_psk_label(self) -> String {
        format!("{}/1 join psk", self.proto())
    }

    pub fn service_invite_label(self) -> String {
        format!("{}/1 service invite", self.proto())
    }

    pub fn service_psk_label(self) -> String {
        format!("{}/1 service psk", self.proto())
    }

    pub fn hybrid_pq_label(self) -> String {
        format!("{}/1 pq mlkem768", self.proto())
    }

    /// Compiled relay allowlist for this build channel (`pen/internal/relays/release.txt`).
    pub const fn allowed_relays(self) -> &'static [&'static str] {
        match self {
            Self::Release | Self::Dev => &[
                "https://158-180-76-7.sslip.io",
                "https://goat2-pen-relay.pos090001.workers.dev",
                "https://pen-relay.pos090001.workers.dev",
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WireError {
    #[error("wire: short frame")]
    ShortFrame,
    #[error("wire: OPEN with payload")]
    OpenWithPayload,
    #[error("wire: CLOSE payload must be 2 bytes")]
    CloseBadPayload,
    #[error("wire: reserved frame type {0}")]
    ReservedFrameType(u8),
    #[error("wire: unknown frame type {0}")]
    UnknownFrameType(u8),
    #[error("wire: invalid relay URL: {0}")]
    InvalidRelayUrl(String),
    #[error("wire: invalid ack value")]
    InvalidAck,
    #[error("wire: protocol violation (close {0}): {1}")]
    Protocol(u16, String),
}

/// One 5-byte-header uplink or v2-tunnel mux frame (`type(u8) || sid(u32 LE) || payload`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuxFrame {
    pub frame_type: u8,
    pub sid: u32,
    pub payload: Vec<u8>,
}

impl MuxFrame {
    pub fn open(sid: u32) -> Self {
        Self {
            frame_type: FRAME_OPEN,
            sid,
            payload: Vec::new(),
        }
    }

    pub fn data(sid: u32, payload: Vec<u8>) -> Self {
        Self {
            frame_type: FRAME_DATA,
            sid,
            payload,
        }
    }

    pub fn close(sid: u32, code: u16) -> Self {
        Self {
            frame_type: FRAME_CLOSE,
            sid,
            payload: code.to_le_bytes().to_vec(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len());
        out.push(self.frame_type);
        out.extend_from_slice(&self.sid.to_le_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() < HEADER_LEN {
            return Err(WireError::ShortFrame);
        }
        let frame_type = bytes[0];
        let sid = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        let payload = bytes[HEADER_LEN..].to_vec();
        match frame_type {
            FRAME_OPEN => {
                if !payload.is_empty() {
                    return Err(WireError::OpenWithPayload);
                }
            }
            FRAME_DATA => {}
            FRAME_CLOSE => {
                if payload.len() != 2 {
                    return Err(WireError::CloseBadPayload);
                }
            }
            4..=7 => return Err(WireError::ReservedFrameType(frame_type)),
            other => return Err(WireError::UnknownFrameType(other)),
        }
        Ok(Self {
            frame_type,
            sid,
            payload,
        })
    }

    pub fn close_code(&self) -> Option<u16> {
        if self.frame_type == FRAME_CLOSE && self.payload.len() == 2 {
            Some(u16::from_le_bytes([self.payload[0], self.payload[1]]))
        } else {
            None
        }
    }
}

/// Build the uplink authentication challenge message:
/// `"pen-relay-v1" || relayOrigin || nodeId || challenge`.
pub fn challenge_message(relay_origin: &str, node_id: &str, challenge: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        CHALLENGE_PREFIX.len() + relay_origin.len() + node_id.len() + challenge.len(),
    );
    out.extend_from_slice(CHALLENGE_PREFIX);
    out.extend_from_slice(relay_origin.as_bytes());
    out.extend_from_slice(node_id.as_bytes());
    out.extend_from_slice(challenge);
    out
}

/// Canonical relay origin (`wss://` or `ws://` + lowercased WHATWG host, default port omitted).
pub fn relay_origin(raw: &str) -> Result<String, WireError> {
    let parsed = Url::parse(raw).map_err(|e| WireError::InvalidRelayUrl(e.to_string()))?;
    let (scheme, def_port) = match parsed.scheme().to_ascii_lowercase().as_str() {
        "https" | "wss" => ("wss://", 443u16),
        "http" | "ws" => ("ws://", 80u16),
        other => {
            return Err(WireError::InvalidRelayUrl(format!(
                "unsupported scheme {other:?}"
            )));
        }
    };
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| WireError::InvalidRelayUrl("missing host".into()))?
        .to_ascii_lowercase();
    let host_formatted = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    match parsed.port() {
        Some(p) if p != def_port => Ok(format!("{scheme}{host_formatted}:{p}")),
        _ => Ok(format!("{scheme}{host_formatted}")),
    }
}

/// Build the WebSocket URL for a relay base URL and path (`pen/internal/wire/wire.go:155-171`).
pub fn websocket_url(relay_url: &str, path: &str) -> Result<String, WireError> {
    let mut parsed =
        Url::parse(relay_url).map_err(|e| WireError::InvalidRelayUrl(e.to_string()))?;
    let new_scheme = match parsed.scheme().to_ascii_lowercase().as_str() {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        other => {
            return Err(WireError::InvalidRelayUrl(format!(
                "unsupported scheme {other:?}"
            )));
        }
    };
    parsed
        .set_scheme(new_scheme)
        .map_err(|_| WireError::InvalidRelayUrl("scheme set failed".into()))?;
    let base_path = parsed.path().trim_end_matches('/').to_owned();
    parsed.set_path(&format!("{base_path}{path}"));
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

/// Deduplication key for relay URLs (`pen/internal/wire/wire.go:196-201`).
pub fn relay_key(raw: &str) -> String {
    relay_origin(raw).unwrap_or_else(|_| raw.trim().trim_end_matches('/').to_owned())
}

/// Format a cumulative ACK text message (`a:<total>`).
pub fn format_ack(total: u64) -> String {
    format!("a:{total}")
}

/// Parse `a:<decimal>` (no sign, no leading zeros except `a:0`, at most `2^53 - 1`).
pub fn parse_ack(s: &str) -> Option<u64> {
    let rest = s.strip_prefix("a:")?;
    if rest.is_empty() || (rest.len() > 1 && rest.starts_with('0')) {
        return None;
    }
    if !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val: u64 = rest.parse().ok()?;
    (val <= MAX_ACK).then_some(val)
}

/// Cumulative binary byte acknowledgement tracker (`AckEvery = 64 KiB`).
/// Used on both relay-client receive sockets (generating `a:<total>`) and relay-server validation.
#[derive(Debug, Default, Clone)]
pub struct RelayAckTracker {
    received_total: u64,
    last_acked: u64,
    peer_acked: u64,
    sent_total: u64,
}

impl RelayAckTracker {
    /// Record `bytes` of binary payload (including 5-byte mux header on tunnels/uplinks) received;
    /// returns `Some("a:<total>")` whenever unacked received bytes reach `ACK_EVERY` (64 KiB).
    pub fn on_binary_received(&mut self, bytes: u64) -> Option<String> {
        self.received_total = self.received_total.saturating_add(bytes);
        if self.received_total.saturating_sub(self.last_acked) >= ACK_EVERY {
            self.last_acked = self.received_total;
            Some(format_ack(self.last_acked))
        } else {
            None
        }
    }

    pub fn on_binary_sent(&mut self, bytes: u64) {
        self.sent_total = self.sent_total.saturating_add(bytes);
    }

    /// Validate a peer's cumulative `a:<total>` against bytes sent (relay-server rule: decreasing or
    /// exceeding `sent_total` closes with `4402`).
    pub fn validate_peer_ack(&mut self, text: &str) -> Result<u64, WireError> {
        let val = parse_ack(text).ok_or_else(|| {
            WireError::Protocol(close_code::RELAY_PROTOCOL, "bad ack syntax".into())
        })?;
        if val < self.peer_acked || val > self.sent_total {
            return Err(WireError::Protocol(
                close_code::RELAY_PROTOCOL,
                "ack out of monotonic bounds".into(),
            ));
        }
        self.peer_acked = val;
        Ok(val)
    }

    pub fn received_total(&self) -> u64 {
        self.received_total
    }

    pub fn unacked_sent(&self) -> u64 {
        self.sent_total.saturating_sub(self.peer_acked)
    }
}

/// Pure state machine for a v2 multiplexed client tunnel (`GET /v2/tunnel/<nodeId>`):
/// tracks client SID allocation (1..=u32::MAX wrap skipping 0 and live SIDs), per-stream isolation,
/// duplicate/zero SID rejection (`4402`), and stale retirement.
#[derive(Debug, Default)]
pub struct TunnelMuxState {
    next_sid: u32,
    live_sids: BTreeSet<u32>,
    retired: bool,
    pub ack: RelayAckTracker,
}

impl TunnelMuxState {
    pub fn allocate_sid(&mut self) -> Result<u32, WireError> {
        if self.retired {
            return Err(WireError::Protocol(
                close_code::OFFLINE,
                "tunnel retired".into(),
            ));
        }
        for _ in 0..=self.live_sids.len() {
            self.next_sid = self.next_sid.wrapping_add(1);
            if self.next_sid == 0 {
                self.next_sid = 1;
            }
            if self.live_sids.insert(self.next_sid) {
                return Ok(self.next_sid);
            }
        }
        Err(WireError::Protocol(
            close_code::CAPS,
            "no free tunnel sid".into(),
        ))
    }

    pub fn accept_open(&mut self, sid: u32) -> Result<(), WireError> {
        if sid == 0 || !self.live_sids.insert(sid) {
            return Err(WireError::Protocol(
                close_code::RELAY_PROTOCOL,
                "zero or duplicate tunnel sid".into(),
            ));
        }
        Ok(())
    }

    pub fn close_stream(&mut self, sid: u32) -> bool {
        self.live_sids.remove(&sid)
    }

    pub fn retire(&mut self) {
        self.retired = true;
    }

    pub fn is_retired(&self) -> bool {
        self.retired
    }

    pub fn live_count(&self) -> usize {
        self.live_sids.len()
    }
}

// ---- Pairing QR v1 & v2 codec (matches CONTRACT.md + packages/pen-protocol/src/client/pairing.ts) ----

pub const PAIR_QR_VERSION_V1: u8 = 1;
pub const PAIR_QR_VERSION_V2: u8 = 2;
pub const PAIR_QR_MIN_BYTES: usize = 88;
pub const PAIR_QR_V1_MAX_BYTES: usize = 216;
pub const PAIR_QR_V2_MAX_BYTES: usize = 293;
pub const PAIR_QR_MAX_DIRECT: usize = 4;
pub const PAIR_QR_SKEW_SECONDS: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingQr {
    pub version: u8,
    pub node_id: String,
    pub server_noise_pub: [u8; 32],
    pub secret: [u8; 32],
    pub expires_at: u32,
    pub relays: Vec<String>,
    pub direct: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PairingQrError {
    #[error("{code}: {message}")]
    Rejected {
        code: &'static str,
        message: &'static str,
    },
}

fn qr_err(code: &'static str, message: &'static str) -> PairingQrError {
    PairingQrError::Rejected { code, message }
}

/// Private/Tailscale IP check matching `packages/pen-protocol/src/client/pairing.ts` (`directAddressAllowed`).
/// Allows RFC 1918 (`10/8`, `172.16/12`, `192.168/16`), CGNAT/Tailscale (`100.64/10`), and IPv6 ULA (`fc00::/7`).
/// Rejects loopback, link-local, public, multicast, and IPv4-mapped IPv6.
pub fn is_allowed_qr_direct_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 10
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 100 && (64..=127).contains(&b))
        }
        IpAddr::V6(v6) => {
            if v6.to_ipv4_mapped().is_some() {
                return false;
            }
            let seg0 = v6.segments()[0];
            (seg0 & 0xfe00) == 0xfc00
        }
    }
}

/// Normalize a Pairing QR relay URL (strict: `https` or `wss`, port 443 or omitted, no path/query/userinfo).
fn normalize_qr_relay_origin(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "https" && scheme != "wss" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    if parsed.path() != "" && parsed.path() != "/" {
        return None;
    }
    if let Some(p) = parsed.port()
        && p != 443
    {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let formatted = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    Some(format!("wss://{formatted}"))
}

/// Decode and validate a raw Pairing QR binary payload against `compiled_relays` and `now_seconds`.
pub fn decode_pairing_qr(
    bytes: &[u8],
    compiled_relays: &[&str],
    now_seconds: u64,
) -> Result<PairingQr, PairingQrError> {
    if bytes.len() < PAIR_QR_MIN_BYTES || bytes.len() > PAIR_QR_V2_MAX_BYTES {
        return Err(qr_err("length", "a pairing QR is 88 to 293 bytes"));
    }
    let version = bytes[0];
    if version != PAIR_QR_VERSION_V1 && version != PAIR_QR_VERSION_V2 {
        return Err(qr_err("version", "unknown pairing QR version"));
    }
    if version == PAIR_QR_VERSION_V1 && bytes.len() > PAIR_QR_V1_MAX_BYTES {
        return Err(qr_err(
            "length",
            "a version 1 pairing QR is 88 to 216 bytes",
        ));
    }
    let node_id = BASE32_NOPAD.encode(&bytes[1..17]).to_ascii_lowercase();
    let mut server_noise_pub = [0u8; 32];
    server_noise_pub.copy_from_slice(&bytes[17..49]);
    if server_noise_pub.iter().all(|&b| b == 0) {
        return Err(qr_err("server-key", "server key is zero"));
    }
    let mut secret = [0u8; 32];
    secret.copy_from_slice(&bytes[49..81]);
    let expires_at = u32::from_be_bytes([bytes[81], bytes[82], bytes[83], bytes[84]]);
    let relay_count = bytes[85] as usize;
    if relay_count > 2 || (version == PAIR_QR_VERSION_V1 && relay_count < 1) {
        return Err(qr_err(
            "relay-count",
            "a pairing QR names one or two relays, or none beside a direct address",
        ));
    }
    let allowed: BTreeSet<String> = compiled_relays
        .iter()
        .filter_map(|u| normalize_qr_relay_origin(u))
        .collect();
    let mut relays = Vec::with_capacity(relay_count);
    let mut at = 86usize;
    for _ in 0..relay_count {
        let len = *bytes
            .get(at)
            .ok_or_else(|| qr_err("length", "truncated relay"))? as usize;
        if !(1..=64).contains(&len) {
            return Err(qr_err("relay-length", "a relay URL is 1 to 64 bytes"));
        }
        if at + 1 + len > bytes.len() {
            return Err(qr_err("length", "QR ends inside a relay URL"));
        }
        let raw = &bytes[at + 1..at + 1 + len];
        at += 1 + len;
        if !raw.iter().all(|&b| (0x21..=0x7e).contains(&b)) {
            return Err(qr_err("relay-url", "non-printable relay URL"));
        }
        let text = std::str::from_utf8(raw).map_err(|_| qr_err("relay-url", "invalid UTF-8"))?;
        let origin = normalize_qr_relay_origin(text)
            .ok_or_else(|| qr_err("relay-url", "relay URL must be https or wss on port 443"))?;
        if relays.contains(&origin) {
            return Err(qr_err("relay-duplicate", "a relay is named twice"));
        }
        if !allowed.contains(&origin) {
            return Err(qr_err(
                "relay-not-allowed",
                "a relay is not on the allowlist",
            ));
        }
        relays.push(origin);
    }
    let mut direct = Vec::new();
    if version == PAIR_QR_VERSION_V2 {
        let n = *bytes
            .get(at)
            .ok_or_else(|| qr_err("length", "QR ends before direct address count"))?
            as usize;
        at += 1;
        if n > PAIR_QR_MAX_DIRECT {
            return Err(qr_err("direct-count", "at most four direct addresses"));
        }
        if relays.is_empty() && n == 0 {
            return Err(qr_err(
                "relay-count",
                "a pairing QR must name at least one relay or direct address",
            ));
        }
        for _ in 0..n {
            let family = *bytes
                .get(at)
                .ok_or_else(|| qr_err("length", "QR ends inside direct address"))?;
            let size = match family {
                4 => 4usize,
                6 => 16usize,
                _ => return Err(qr_err("direct-family", "direct family must be 4 or 6")),
            };
            if at + 1 + size + 2 > bytes.len() {
                return Err(qr_err("length", "QR ends inside direct address"));
            }
            let ip: IpAddr = if family == 4 {
                let b: [u8; 4] = bytes[at + 1..at + 5]
                    .try_into()
                    .map_err(|_| qr_err("length", "QR ends inside direct address"))?;
                IpAddr::V4(Ipv4Addr::from(b))
            } else {
                let b: [u8; 16] = bytes[at + 1..at + 17]
                    .try_into()
                    .map_err(|_| qr_err("length", "QR ends inside direct address"))?;
                IpAddr::V6(Ipv6Addr::from(b))
            };
            let port = u16::from_be_bytes([bytes[at + 1 + size], bytes[at + 2 + size]]);
            at += 1 + size + 2;
            if !is_allowed_qr_direct_ip(ip) {
                return Err(qr_err(
                    "direct-address",
                    "direct address must be private or Tailscale",
                ));
            }
            if port == 0 {
                return Err(qr_err("direct-port", "direct port must be 1..=65535"));
            }
            let text = SocketAddr::new(ip, port).to_string();
            if direct.contains(&text) {
                return Err(qr_err(
                    "direct-duplicate",
                    "a direct address is named twice",
                ));
            }
            direct.push(text);
        }
    }
    if at != bytes.len() {
        return Err(qr_err("trailing", "trailing bytes after QR payload"));
    }
    if now_seconds > u64::from(expires_at) + PAIR_QR_SKEW_SECONDS {
        return Err(qr_err("expired", "the pairing QR expired"));
    }
    Ok(PairingQr {
        version,
        node_id,
        server_noise_pub,
        secret,
        expires_at,
        relays,
        direct,
    })
}

// ---- Compiled channel relay allowlists (relays/release.txt, relays/dev.txt) ----

const COMPILED_RELEASE_RELAYS: &str = include_str!("relays/release.txt");
const COMPILED_DEV_RELAYS: &str = include_str!("relays/dev.txt");

fn parse_relay_list_file(text: &str) -> Vec<String> {
    text.lines()
        // As Go's relays.Parse: everything from the first '#' is a comment, then trim and skip empty lines.
        .map(|line| line.split_once('#').map_or(line, |(kept, _)| kept).trim())
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Checked-in Pen 2 relay allowlist for `channel` (`pen/internal/relays/relays.go:List`).
pub fn compiled_relays(channel: ChannelTag) -> Vec<String> {
    match channel {
        ChannelTag::Release => parse_relay_list_file(COMPILED_RELEASE_RELAYS),
        ChannelTag::Dev => parse_relay_list_file(COMPILED_DEV_RELAYS),
    }
}

/// The relay roles `channel`'s compiled list names.
pub fn compiled_relay_roles(channel: ChannelTag) -> crate::relay_roles::RelayRoles {
    crate::relay_roles::RelayRoles::from_list_file(match channel {
        ChannelTag::Release => COMPILED_RELEASE_RELAYS,
        ChannelTag::Dev => COMPILED_DEV_RELAYS,
    })
}

/// Filters `offered` to URLs present on `channel`'s compiled allowlist, preserving offered order
/// and canonical spelling (`pen/internal/relays/relays.go:Allowed`).
pub fn allowed_relays(channel: ChannelTag, offered: &[String]) -> Vec<String> {
    let mut listed = std::collections::HashMap::<String, String>::new();
    for s in compiled_relays(channel) {
        if let Ok(origin) = relay_origin(&s) {
            listed.insert(origin, s);
        }
    }
    let mut seen = std::collections::HashSet::<String>::new();
    let mut out = Vec::new();
    for s in offered {
        let Ok(origin) = relay_origin(s) else {
            continue;
        };
        let https = format!("https://{}", origin.trim_start_matches("wss://"));
        // At most one trailing slash, as Go's relays.Allowed (strings.TrimSuffix).
        let trimmed = s.strip_suffix('/').unwrap_or(s);
        if trimmed != origin && trimmed != https {
            continue;
        }
        if let Some(canonical) = listed.get(&origin)
            && seen.insert(origin)
        {
            out.push(canonical.clone());
        }
    }
    out
}

/// Computes fallback relays from `channel`'s compiled allowlist (ported from the deleted Go phone client's `fallbackFor`).
/// Returns empty unless at least one `saved` relay is already on `channel`'s allowlist (so a
/// relay-less machine stays on its direct addresses, and a node on custom relays is not searched on
/// unrelated compiled relays).
pub fn fallback_relays_for(
    channel: ChannelTag,
    direct: &[String],
    saved: &[String],
) -> Vec<String> {
    let allowed = compiled_relays(channel);
    let on_list: std::collections::HashSet<String> = allowed.iter().map(|u| relay_key(u)).collect();
    if !saved.iter().any(|u| on_list.contains(&relay_key(u))) {
        return Vec::new();
    }
    let mut already: std::collections::HashSet<String> =
        saved.iter().map(|u| relay_key(u)).collect();
    for d in direct {
        already.insert(relay_key(d));
    }
    allowed
        .into_iter()
        .filter(|u| already.insert(relay_key(u)))
        .collect()
}

/// Encode a pairing QR payload into a `<scheme>://pair?pen=<b64>` link.
pub fn format_pairing_link(scheme: &str, payload: &[u8]) -> String {
    format!("{scheme}://pair?pen={}", encode_b64url(payload))
}

#[cfg(test)]
mod compiled_relay_list_tests {
    use super::{ChannelTag, compiled_relays, parse_relay_list_file};

    #[test]
    fn parses_like_go_relays_parse() {
        let text = "# header\nhttps://a.example  # trailing note\n\n   \n  https://b.example\n#https://c.example\n";
        assert_eq!(
            parse_relay_list_file(text),
            vec![
                "https://a.example".to_string(),
                "https://b.example".to_string()
            ]
        );
    }

    /// Every listed relay passes the phone's pairing QR rules, so a host never offers one the phone refuses.
    #[test]
    fn every_listed_relay_fits_a_pairing_qr() {
        for channel in [ChannelTag::Release, ChannelTag::Dev] {
            let list = compiled_relays(channel);
            let mut hosts = std::collections::HashSet::new();
            for url in &list {
                let host = url.strip_prefix("https://").unwrap_or_default();
                let labels = host.split('.').all(|l| {
                    (1..=63).contains(&l.len())
                        && !l.starts_with('-')
                        && !l.ends_with('-')
                        && l.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                });
                assert!(labels && url.len() <= 64, "{channel:?}: {url}");
                assert!(hosts.insert(host), "{channel:?} names {host} twice");
            }
            assert_eq!(
                list.first().map(String::as_str),
                Some("https://158-180-76-7.sslip.io"),
                "the dedicated relay stays the default primary"
            );
        }
    }

    /// The phone takes its channel from its bundle id (a Dev build uses `Dev`). Both channels list the same relays
    /// today; this pins that, so a change that splits them is a deliberate one.
    #[test]
    fn dev_and_release_list_the_same_relays() {
        assert_eq!(
            compiled_relays(ChannelTag::Dev),
            compiled_relays(ChannelTag::Release)
        );
        assert!(!compiled_relays(ChannelTag::Release).is_empty());
    }
}
