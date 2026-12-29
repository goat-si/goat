//! Async mobile Pen 2 WebSocket client (`PenClientSocket`):
//!
//! Layers (matching the Go phone client and its `socket.go` bridge, deleted in mobile Pen L3-B):
//! 1. Outer WebSocket transport to relay (`wss://.../v1/client/<nodeId>?channel=control`, using
//!    Apple system trust or rustls with WebPKI roots) or direct listener
//!    (`ws://<validated_ip:port>/v1/client/<nodeId>`, no proxies/redirects/credentials), with
//!    30s `ping`/`pong` keepalive, 60s inbound silence watchdog, 64 KiB cumulative `a:<bytes>`
//!    acknowledgements, and 1 MiB -> 16 MiB receive-queue caps (`4408` overflow).
//! 2. `PathRace` across direct candidates and relays (`100ms`/`150ms`/`250ms` head starts,
//!    `RelayWinnerCache`, closing losers `1000` before `Confirm()`, retrying relay-only on direct
//!    confirm failure).
//! 3. Noise IK handshake (`kind=0x01`, `PQMode::Prefer` ML-KEM-768 + `rekey:65536`, `refusal:1`)
//!    with authenticated explained-refusal detection (`unlisted` / `unregistered`).
//! 4. Inner Pen encrypted stream (`DATA`/`FIN`/`CREDIT` with 512 KiB window and 64 KiB credits)
//!    bridged to an `AsyncRead + AsyncWrite` `DuplexStream`.
//! 5. Inner HTTP/1.1 WebSocket upgrade (`GET <path> HTTP/1.1`, `Host: <nodeId>`) over the encrypted
//!    Pen stream, natively supporting BOTH UTF-8 text and binary frames (SchemaBinary `GSB1` + S2
//!    ACKs, Speech PCM16, and a Stage 1-aligned `InboundBinaryProcessor` hook for `client_ws.zstd/1`
//!    `Z1` frames — fail-closed `1003` on unnegotiated binary).

use crate::frame::MAX_DECODED_BYTES;
use crate::pen::noise::PqMode;
use crate::pen::wire::{ChannelTag, close_code};
use crate::svc::tunnel_v2::TunnelError;
#[cfg(not(target_vendor = "apple"))]
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio_tungstenite::Connector;

mod outer;
pub use outer::{OuterLink, failback_probe_url, probe_relay};
use outer::{OuterWrite, dial_direct_ws, dial_outer_ws};
mod dial;
pub use dial::{
    CachedHints, DialLegs, PenDialed, dial_pen_session, dial_pen_session_cached,
    dial_pen_session_cached_over, dial_pen_session_with_hints, dial_session, dial_session_over,
    dial_session_with, fetch_direct_answer, listed_session, refresh_direct_addrs,
};
use dial::{HandshakeParams, bounded_dial, run_initiator_handshake};
mod race;
mod turns;
use race::{RaceInternalError, RelayLegs, run_race_once};
mod splice;
pub use splice::{PenIo, splice_pen_stream};
mod negotiation;
pub use negotiation::SocketNegotiationState;
mod inner_ws;
pub use inner_ws::{
    BoundedOutboundQueue, OutboundWsFrame, send_inner_ws_message, upgrade_inner_websocket,
    upgrade_inner_websocket_with_cancel,
};
mod magicdns;
pub use magicdns::{parse_magicdns_hint, resolve_magicdns_quad100};

pub const MAX_WS_FRAME_BYTES: usize = MAX_DECODED_BYTES; // 8 MiB
/// Strictly bounded outbound frame ceiling per Pen socket. Sized for mobile 20+ machine hub bursts
/// (`subscribe_*` + `mark_read` + S2 ACKs + pings) while remaining bounded alongside
/// [`MAX_OUTBOUND_QUEUE_BYTES`].
pub const MAX_OUTBOUND_QUEUE_FRAMES: usize = 512;
const INITIAL_OUTBOUND_QUEUE_CAPACITY: usize = 64;
pub const MAX_OUTBOUND_QUEUE_BYTES: usize = 8 * 1024 * 1024;
/// Bound for one outer WebSocket write (`dial_outer_ws`), matching `TunnelConfig::default().write_timeout`.
/// Strictly shorter than [`DEFAULT_WRITE_TIMEOUT`] so a wedged outer socket trips `4408` before the
/// inner outbound queue wedges behind it.
pub const OUTER_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
pub const CLOSE_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(250);

pub const CLIENT_WS_ZSTD_CAP: &str = "client_ws.zstd/1";
pub const CLIENT_WS_ZSTD_DICT_PREFIX: &str = "dict:";
pub const CLIENT_WS_ZSTD_DICT_CAP: &str = "dict:09b78446ef28d6cc";
pub const Z1_MAGIC: [u8; 2] = *b"Z1";

/// Negotiated `client_ws.zstd/1` mode per socket (aligned with Stage 1 `zstd_bridge::ClientWsZstdMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZstdGrantMode {
    #[default]
    Off,
    Raw,
    Dict,
}

/// Outcome returned by an [`InboundBinaryProcessor`] (aligned with Stage 1's locked
/// `goat2_client_ffi::zstd_bridge::decode_z1(&[u8], mode) -> Result<String, BridgeError>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundBinaryOutcome {
    DecodedText(String),
    PassThroughBinary(Vec<u8>),
    Reject { close_code: u16, reason: String },
}

/// Pluggable binary/Z1 processor hook. Once Stage 1 merges `zstd_bridge.rs`, a 5-line adapter
/// implements this trait over `decode_z1(&[u8], mode)` with zero changes to `PenClientSocket`.
pub trait InboundBinaryProcessor: Send + Sync {
    /// Whether this processor can decode `client_ws.zstd/1` (`Z1`) frames.
    fn supports_zstd(&self) -> bool {
        false
    }

    fn process(&self, socket_id: &str, mode: ZstdGrantMode, payload: &[u8])
    -> InboundBinaryOutcome;
}

/// Default processor when no Z1 decoder is installed: refuses Z1 (never advertised) and passes
/// through speech/explicitly-allowed raw binary frames.
#[derive(Debug, Default)]
pub struct PassThroughBinaryProcessor;

impl InboundBinaryProcessor for PassThroughBinaryProcessor {
    fn supports_zstd(&self) -> bool {
        false
    }

    fn process(
        &self,
        _socket_id: &str,
        _mode: ZstdGrantMode,
        payload: &[u8],
    ) -> InboundBinaryOutcome {
        InboundBinaryOutcome::PassThroughBinary(payload.to_vec())
    }
}

/// Winning path kind of a Pen connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinningPathKind {
    Direct,
    Relay,
}

/// Dial configuration for opening one mobile Pen WebSocket session.
#[derive(Clone)]
pub struct PenDialOptions {
    pub channel: ChannelTag,
    pub node_id: String,
    pub remote_noise_pub: [u8; 32],
    pub relays: Vec<String>,
    pub direct: Vec<String>,
    pub service: String,
    pub ws_path: String,
    pub pq_mode: PqMode,
    pub offer_rekey: bool,
    pub ask_refusal: bool,
    pub timeout: Duration,
    /// Only enabled by loopback/interop tests (`127.0.0.1` / `::1`). Production keeps this `false`.
    pub allow_loopback_direct: bool,
    /// When true (production default), filters `relays` against `channel`'s compiled allowlist
    /// (`pen/internal/relays/{release,dev}.txt`) and appends compiled fallback relays.
    pub enforce_relay_allowlist: bool,
    /// Optional explicit fallback relays (tests); when `enforce_relay_allowlist` is true, compiled
    /// channel fallback relays are computed automatically via `fallback_relays_for`.
    pub fallback_relays: Vec<String>,
}

#[derive(Debug, Clone, Error)]
pub enum PenClientError {
    #[error("pen client: canceled")]
    Canceled,
    #[error("pen client: timeout (4408)")]
    Timeout,
    #[error("pen client: refused ({code}): {reason}")]
    Refused {
        code: u16,
        reason: String,
        authenticated_reason: Option<String>,
    },
    #[error("pen client: relay auth refused (4403): {0}")]
    RelayAuth(String),
    #[error("pen client: over cap (4430)")]
    OverCap,
    #[error("pen client: node offline (4404)")]
    Offline,
    #[error("pen client: no direct path answered")]
    DirectFailed,
    #[error("pen client: backpressure: outbound queue full")]
    Backpressure,
    #[error("pen client: message exceeds 8 MiB")]
    MessageTooLarge,
    #[error("pen client: socket closed (code {code}): {reason}")]
    Closed { code: u16, reason: String },
    #[error("pen client: {0}")]
    Transport(String),
}

impl PenClientError {
    pub fn close_code(&self) -> Option<u16> {
        match self {
            Self::Timeout => Some(close_code::TIMEOUT),
            Self::Refused { code, .. } => Some(*code),
            Self::RelayAuth(_) => Some(close_code::RELAY_AUTH),
            Self::OverCap => Some(close_code::OVER_CAP),
            Self::Offline => Some(close_code::OFFLINE),
            Self::Closed { code, .. } => Some(*code),
            _ => None,
        }
    }
}

/// Go's words for a 4429 (the deleted Go phone client's `explain`): the app reads "(4429)" as busy (`penPaths.ts`).
pub const BUSY_MESSAGE: &str = "the node is busy (4429): a relay or node cap, such as this phone's session slots, is full; try again";

/// The error of a relay session that ended with the (effective) close code `code`. A relay's close reason text is
/// never kept: an untrusted relay must not spoof an authenticated refusal (Go `pen/internal/relay/socket.go:164-174`).
fn relay_close_error(code: u16) -> PenClientError {
    match code {
        close_code::RELAY_AUTH => PenClientError::RelayAuth("relay auth refused".into()),
        close_code::OVER_CAP => PenClientError::OverCap,
        close_code::OFFLINE => PenClientError::Offline,
        close_code::NOT_ADMITTED | close_code::CRYPTO => PenClientError::Refused {
            code,
            reason: format!("closed {code}"),
            authenticated_reason: None,
        },
        close_code::CAPS => PenClientError::Closed {
            code,
            reason: BUSY_MESSAGE.into(),
        },
        other => PenClientError::Closed {
            code: other,
            reason: format!("closed {other}"),
        },
    }
}

/// A relay session's error from `svc::tunnel_v2` as the race reads one from its own socket.
fn relay_conn_error(e: &TunnelError) -> PenClientError {
    match e {
        TunnelError::Closed(code) => relay_close_error(*code),
        TunnelError::Canceled => PenClientError::Canceled,
        TunnelError::MessageTooLarge => PenClientError::Closed {
            code: close_code::MESSAGE_TOO_BIG,
            reason: "relay message too large".into(),
        },
        TunnelError::Unsupported => PenClientError::Transport("relay offers no tunnel".into()),
        TunnelError::Transport(t) => PenClientError::Transport(t.clone()),
    }
}

// Use the platform trust store and hostname validation on Apple. This keeps
// ring assembly out of the dead-strippable static library linked by the app.
#[cfg(target_vendor = "apple")]
fn apple_tls_builder() -> native_tls::TlsConnectorBuilder {
    let mut builder = native_tls::TlsConnector::builder();
    builder.min_protocol_version(Some(native_tls::Protocol::Tlsv12));
    builder
}

#[cfg(target_vendor = "apple")]
fn relay_connector() -> Result<Connector, PenClientError> {
    apple_tls_builder()
        .build()
        .map(Connector::NativeTls)
        .map_err(|e| PenClientError::Transport(format!("Apple TLS: {e}")))
}

#[cfg(not(target_vendor = "apple"))]
fn relay_connector() -> Result<Connector, PenClientError> {
    let build = || {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        rustls_config(roots)
    };
    #[cfg(target_os = "android")]
    let config = {
        static TLS: std::sync::OnceLock<Result<Arc<rustls::ClientConfig>, PenClientError>> =
            std::sync::OnceLock::new();
        TLS.get_or_init(build).clone()?
    };
    #[cfg(not(target_os = "android"))]
    let config = build()?;
    Ok(Connector::Rustls(config))
}

#[cfg(not(target_vendor = "apple"))]
fn rustls_config(
    roots: rustls::RootCertStore,
) -> Result<Arc<rustls::ClientConfig>, PenClientError> {
    #[allow(deprecated)]
    // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| PenClientError::Transport(format!("rustls versions: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Opens a leg's link in tests: gets the leg's WebSocket URL.
#[cfg(test)]
pub(super) type TestConnect = std::sync::Arc<
    dyn Fn(String) -> futures_util::future::BoxFuture<'static, Result<OuterLink, PenClientError>>
        + Send
        + Sync,
>;

#[cfg(test)]
mod direct_link_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod standby_tests;
