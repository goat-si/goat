//! Stage 4 Mobile Pen Client Transport FFI (`goat2-client-ffi`).
//!
//! Single-library invariant: this module joins `goat2-client-ffi` alongside `ClientCoreEngine` and
//! `ConversationCache` so mobile builds link exactly one Rust library with zero async UniFFI
//! exports. All network I/O runs on a lazy internal 2-thread Tokio runtime (`"goat-pen-rs"`),
//! while `PenSocketListener` callbacks offload onto Tokio's bounded blocking pool so slow
//! foreign/ingest callbacks never starve the 2 I/O worker threads across 20+ hosts.
//!
//! Invariants:
//! - Every `#[uniffi::export]` function/method is strictly synchronous (`!swift.contains(" async ")`,
//!   `!kotlin.contains("suspend fun")`).
//! - Every FFI entrypoint and callback invocation is wrapped in `catch_unwind` and poison-safe locks.
//! - Zero locks are ever held across any `PenSocketListener` callback.
//! - Every accepted `open_socket` delivers `on_close` **at most once** (and guarantees terminal
//!   delivery on pre-open failure, cancel, callback error/panic `1011`, task panic `1011`, or
//!   `shutdown()`), retaining `Arc<dyn PenSocketListener>` until `on_close` completes.
//! - Outbound frames are strictly bounded by BOTH `MAX_OUTBOUND_QUEUE_FRAMES` (64) and
//!   `MAX_OUTBOUND_QUEUE_BYTES` (8 MiB aggregate).
//! - Per-socket binary grants (`SchemaBinary` GSB1 and Stage 1 `client_ws.zstd/1`) are observed
//!   synchronously in the reader loop before reading the next WebSocket frame; ungranted binary
//!   frames fail closed with `1003`.

use crate::error::strip_url_query;
use goat2_mobile_transport::pen::client::WinningPathKind;
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_b64url, encode_b64url, node_id as derive_node_id,
    x25519_public_from_private,
};
use goat2_mobile_transport::pen::noise::PqMode;
use goat2_mobile_transport::pen::pathrace::forget_paths;
use goat2_mobile_transport::pen::wire::ChannelTag;
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

#[path = "../pen_direct_hints_ffi.rs"]
mod direct_hints;
pub use direct_hints::{PenDirectHintCache, PenHintStoreError, pen_direct_hint_cache_open};

mod callback_dispatch;
mod codec;
pub(crate) mod device_stream_binary;
mod device_stream_codec;
mod lifecycle;
mod link_health;
mod manager;
mod progress;
mod session_work;
mod terminal_binary;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_device_stream_binary;
#[cfg(test)]
mod tests_dispatch;
#[cfg(test)]
mod tests_link_health;
#[cfg(test)]
mod tests_progress;
#[cfg(test)]
mod tests_terminal_binary;

pub use codec::{Z1Processor, is_device_stream_route, is_live_voice_v2_route, is_speech_route};
pub use device_stream_binary::{
    FfiDeviceStreamBinaryFrame, FfiDeviceStreamButton, FfiDeviceStreamImageFormat,
    FfiDeviceStreamInput, FfiDeviceStreamTouchPhase, pen_decode_device_stream_frame,
    pen_encode_device_stream_frame, pen_encode_device_stream_input_json,
    pen_is_device_stream_binary_frame, pen_is_device_stream_route, pen_is_live_voice_v2_route,
    pen_normalize_device_stream_ws_path, pen_validate_live_voice_pcm16,
};
pub use link_health::{FfiPenSocketLinkHealth, FfiStaleTunnelReport, pen_retire_stale_tunnels};
use manager::{ManagerInner, guard_ffi};
pub use progress::{PenCompression, PenInboundProgress};

pub const DEFAULT_MAX_ACTIVE_SOCKETS: u32 = 64;
pub const DEFAULT_MAX_PENDING_OPENS: u32 = 64;
pub const MAX_CONFIG_SOCKETS: u32 = 256;
pub const DEFAULT_OPEN_TIMEOUT_MS: u64 = 15_000;
const MIN_OPEN_TIMEOUT_MS: u64 = 100;
const MAX_OPEN_TIMEOUT_MS: u64 = 120_000;
const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);
const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_millis(250);

// ---- UniFFI Records, Enums, Errors, Listener ----
// All `#[uniffi::export]` / `#[derive(uniffi::...)]` definitions remain in this module so
// `module_path!()` stays `goat2_client_ffi::pen_transport_ffi` for UniFFI checksum invariance.

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PenChannel {
    Release,
    Dev,
}

impl From<PenChannel> for ChannelTag {
    fn from(value: PenChannel) -> Self {
        match value {
            PenChannel::Release => ChannelTag::Release,
            PenChannel::Dev => ChannelTag::Dev,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PenPqMode {
    Prefer,
    Require,
    Off,
}

impl From<PenPqMode> for PqMode {
    fn from(value: PenPqMode) -> Self {
        match value {
            PenPqMode::Prefer => PqMode::Prefer,
            PenPqMode::Require => PqMode::Require,
            PenPqMode::Off => PqMode::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PenPathKind {
    Direct,
    Relay,
    Unknown,
}

impl From<WinningPathKind> for PenPathKind {
    fn from(value: WinningPathKind) -> Self {
        match value {
            WinningPathKind::Direct => PenPathKind::Direct,
            WinningPathKind::Relay => PenPathKind::Relay,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenTransportConfig {
    pub channel: PenChannel,
    pub pq_mode: PenPqMode,
    /// An optional tighter application limit. Pending and active sockets share a hard ceiling of 16.
    // Note: hard ceiling is MAX_CONFIG_SOCKETS (256); docstring kept byte-for-byte for UniFFI checksum invariance.
    pub enforce_socket_cap: bool,
    pub max_active_sockets: u32,
    pub max_pending_opens: u32,
    /// Test-only escape hatch allowing `127.0.0.1` / `::1` direct candidates. Must be `false` in production.
    pub allow_loopback_direct: bool,
    /// When true (production default), enforces `channel`'s compiled relay allowlist and fallback list.
    pub enforce_relay_allowlist: bool,
    /// Optional path to the persistent Pen direct-hint cache file (`goat-pen-direct-addrs.json`).
    /// When set, `PenTransportManager::new` opens the shared process hint cache so learned LAN and
    /// Tailnet direct endpoints survive cold starts.
    #[uniffi(default = None)]
    pub direct_hints_path: Option<String>,
}

impl Default for PenTransportConfig {
    fn default() -> Self {
        Self {
            channel: PenChannel::Release,
            pq_mode: PenPqMode::Prefer,
            enforce_socket_cap: true,
            max_active_sockets: DEFAULT_MAX_ACTIVE_SOCKETS,
            max_pending_opens: DEFAULT_MAX_PENDING_OPENS,
            allow_loopback_direct: false,
            enforce_relay_allowlist: true,
            direct_hints_path: None,
        }
    }
}

impl PenTransportConfig {
    pub(crate) fn validate(&self) -> Result<(), PenTransportError> {
        if !(1..=MAX_CONFIG_SOCKETS).contains(&self.max_active_sockets) {
            return Err(PenTransportError::InvalidArgument {
                reason: format!("max_active_sockets must be 1..={MAX_CONFIG_SOCKETS}"),
            });
        }
        if !(1..=MAX_CONFIG_SOCKETS).contains(&self.max_pending_opens) {
            return Err(PenTransportError::InvalidArgument {
                reason: format!("max_pending_opens must be 1..={MAX_CONFIG_SOCKETS}"),
            });
        }
        if let Some(ref path) = self.direct_hints_path
            && path.trim().is_empty()
        {
            return Err(PenTransportError::InvalidArgument {
                reason: "direct_hints_path must not be empty".into(),
            });
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenIdentityKeys {
    pub node_id: String,
    pub noise_pub_b64: String,
    pub noise_key_b64: String,
    pub sign_pub_b64: String,
    pub sign_key_b64: String,
}

impl std::fmt::Debug for PenIdentityKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenIdentityKeys")
            .field("node_id", &self.node_id)
            .field("noise_pub_b64", &self.noise_pub_b64)
            .field("noise_key_b64", &"<redacted>")
            .field("sign_pub_b64", &self.sign_pub_b64)
            .field("sign_key_b64", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenOpenOptions {
    pub socket_id: String,
    pub generation: u64,
    pub node_id: String,
    pub remote_noise_pub_b64: String,
    pub local_noise_key_b64: String,
    pub local_sign_key_b64: String,
    pub relays: Vec<String>,
    pub fallback_relays: Vec<String>,
    pub direct: Vec<String>,
    pub service: String,
    pub ws_path: String,
    pub timeout_ms: u64,
}

impl std::fmt::Debug for PenOpenOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenOpenOptions")
            .field("socket_id", &self.socket_id)
            .field("generation", &self.generation)
            .field("node_id", &self.node_id)
            .field("remote_noise_pub_b64", &self.remote_noise_pub_b64)
            .field("local_noise_key_b64", &"<redacted>")
            .field("local_sign_key_b64", &"<redacted>")
            .field("relays_len", &self.relays.len())
            .field("fallback_relays_len", &self.fallback_relays.len())
            .field("direct_len", &self.direct.len())
            .field("service", &self.service)
            .field("ws_path", &strip_url_query(&self.ws_path))
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenCloseEvent {
    pub socket_id: String,
    pub generation: u64,
    pub code: u16,
    pub reason: String,
    pub clean: bool,
    /// Populated ONLY from an authenticated Noise Message 2 `Refusal` (e.g. `"unlisted"`,
    /// `"unregistered"`). Never synthesized from unauthenticated WebSocket close reasons.
    pub refusal_reason: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalBinaryOutputFrame {
    pub sub_id: String,
    pub terminal_id: String,
    pub epoch: u64,
    pub position: u64,
    pub gap: bool,
    pub reset: bool,
    /// Raw untouched PTY bytes (no lossy UTF-8 conversion).
    pub data: Vec<u8>,
}

impl From<goat2_client_core::domains::terminal::DecodedTerminalOutput>
    for FfiTerminalBinaryOutputFrame
{
    fn from(v: goat2_client_core::domains::terminal::DecodedTerminalOutput) -> Self {
        Self {
            sub_id: v.sub_id,
            terminal_id: v.terminal_id,
            epoch: v.epoch,
            position: v.position,
            gap: v.gap,
            reset: v.reset,
            data: v.data,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenTransportStats {
    pub active_sockets: u64,
    pub pending_opens: u64,
    pub total_opened: u64,
    pub total_closed: u64,
    pub total_text_frames_in: u64,
    pub total_binary_frames_in: u64,
    pub total_frames_out: u64,
    pub listener_failures: u64,
    pub panics_caught: u64,
    pub direct_hint_cache: bool,
    pub runtime_started: bool,
    pub shutdown: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenTransportError {
    #[error("invalid argument: {reason}")]
    InvalidArgument { reason: String },
    #[error("socket already exists: {socket_id}")]
    SocketAlreadyExists { socket_id: String },
    #[error("socket not found: {socket_id}")]
    SocketNotFound { socket_id: String },
    #[error("socket cap exceeded: {reason}")]
    CapExceeded { reason: String },
    #[error("outbound queue full: {reason}")]
    QueueFull { reason: String },
    #[error("binary capability not negotiated: {reason}")]
    NotNegotiated { reason: String },
    #[error("transport manager state poisoned")]
    Poisoned,
    #[error("transport manager has shut down")]
    ShutDown,
    #[error("internal transport error: {reason}")]
    Internal { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenListenerError {
    #[error("pen listener failed: {reason}")]
    Failed { reason: String },
}

const SAFE_PEN_LISTENER_FAILURE_REASON: &str =
    "foreign pen listener raised an unexpected exception";

impl From<uniffi::UnexpectedUniFFICallbackError> for PenListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        // Never forward raw foreign exception payloads into Rust/FFI error strings.
        Self::Failed {
            reason: SAFE_PEN_LISTENER_FAILURE_REASON.to_owned(),
        }
    }
}

/// Foreign listener implemented by Swift (`GoatPenTransportBridge.swift`) and Kotlin
/// (`GoatPenTransportBridge.kt`).
///
/// Calls arrive from the internal `"goat-pen-rs"` Tokio runtime with ZERO manager locks held.
/// Keep callbacks short and non-blocking (never block on main/JS thread). Any error or panic
/// returned by `on_open`, `on_text_frame`, or `on_binary_frame` closes the socket with `1011` and
/// delivers one terminal `on_close`.
#[uniffi::export(foreign)]
pub trait PenSocketListener: Send + Sync {
    fn on_open(
        &self,
        socket_id: String,
        generation: u64,
        path: PenPathKind,
    ) -> Result<(), PenListenerError>;

    fn on_text_frame(
        &self,
        socket_id: String,
        generation: u64,
        text: String,
    ) -> Result<(), PenListenerError>;

    fn on_binary_frame(
        &self,
        socket_id: String,
        generation: u64,
        data: Vec<u8>,
    ) -> Result<(), PenListenerError>;

    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError>;
}

// ---- Exported pure functions ----

#[uniffi::export]
pub fn default_pen_transport_config() -> PenTransportConfig {
    PenTransportConfig::default()
}

/// The relays compiled into this build for `channel` (`pen/internal/relays/{release,dev}.txt`, the files Go's
/// `relays.List` embeds), in file order. The phone's machine socket path reads them here instead of from the Go
/// module (mobile Pen L1-E).
#[uniffi::export]
pub fn pen_compiled_relays(channel: PenChannel) -> Vec<String> {
    goat2_mobile_transport::pen::wire::compiled_relays(channel.into())
}

#[uniffi::export]
pub fn pen_new_identity() -> Result<PenIdentityKeys, PenTransportError> {
    guard_ffi(None, || {
        let id = PenIdentity::generate().map_err(|e| PenTransportError::Internal {
            reason: e.to_string(),
        })?;
        Ok(PenIdentityKeys {
            node_id: id.node_id(),
            noise_pub_b64: encode_b64url(id.noise_pub()),
            noise_key_b64: encode_b64url(id.noise_priv()),
            sign_pub_b64: encode_b64url(id.sign_pub()),
            sign_key_b64: encode_b64url(id.sign_seed()),
        })
    })
}

pub fn pen_noise_pub_from_key(noise_key_b64: String) -> Result<String, PenTransportError> {
    let noise_key_b64 = Zeroizing::new(noise_key_b64);
    guard_ffi(None, || {
        let raw = Zeroizing::new(decode_b64url(&noise_key_b64).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid noise_key_b64".into(),
            }
        })?);
        if raw.len() != 32 {
            return Err(PenTransportError::InvalidArgument {
                reason: "noise_key_b64 must decode to 32 bytes".into(),
            });
        }
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&raw);
        let pub_key = x25519_public_from_private(&key);
        Ok(encode_b64url(&pub_key))
    })
}

pub fn pen_sign_pub_from_key(sign_key_b64: String) -> Result<String, PenTransportError> {
    let sign_key_b64 = Zeroizing::new(sign_key_b64);
    guard_ffi(None, || {
        let raw = Zeroizing::new(decode_b64url(&sign_key_b64).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid sign_key_b64".into(),
            }
        })?);
        if raw.len() != 32 {
            return Err(PenTransportError::InvalidArgument {
                reason: "sign_key_b64 must decode to 32 bytes".into(),
            });
        }
        let mut seed = Zeroizing::new([0u8; 32]);
        seed.copy_from_slice(&raw);
        let id = PenIdentity::from_seeds(*seed, [1u8; 32]).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid sign_key_b64".into(),
            }
        })?;
        Ok(encode_b64url(id.sign_pub()))
    })
}

pub fn pen_node_id_from_sign_pub(sign_pub_b64: String) -> Result<String, PenTransportError> {
    guard_ffi(None, || {
        let raw = decode_b64url(&sign_pub_b64).map_err(|e| PenTransportError::InvalidArgument {
            reason: format!("invalid sign_pub_b64: {e}"),
        })?;
        let pub_key: [u8; 32] = raw
            .try_into()
            .map_err(|_| PenTransportError::InvalidArgument {
                reason: "sign_pub_b64 must decode to 32 bytes".into(),
            })?;
        Ok(derive_node_id(&pub_key))
    })
}

/// Returns `true` when `data` begins with the 2-byte `T1` magic (`terminal_ws.binary/1`).
#[uniffi::export]
pub fn pen_is_terminal_binary_frame(data: Vec<u8>) -> bool {
    goat2_client_core::domains::terminal::is_terminal_binary_frame(&data)
}

/// Decodes one `T1` (`terminal_ws.binary/1`) binary PTY output frame into raw bytes without lossy UTF-8 conversion.
#[uniffi::export]
pub fn pen_decode_terminal_binary_frame(
    data: Vec<u8>,
) -> Result<FfiTerminalBinaryOutputFrame, PenTransportError> {
    guard_ffi(None, || {
        goat2_client_core::domains::terminal::decode_terminal_output(&data)
            .map(Into::into)
            .map_err(|e| PenTransportError::InvalidArgument {
                reason: e.to_string(),
            })
    })
}

/// Encodes one `T1` (`terminal_ws.binary/1`) binary PTY output frame (round-trip / test harness support).
#[uniffi::export]
pub fn pen_encode_terminal_binary_frame(
    sub_id: String,
    terminal_id: String,
    epoch: u64,
    position: u64,
    gap: bool,
    reset: bool,
    data: Vec<u8>,
) -> Result<Vec<u8>, PenTransportError> {
    guard_ffi(None, || {
        goat2_client_core::domains::terminal::encode_terminal_output(
            &sub_id,
            &terminal_id,
            epoch,
            position,
            gap,
            reset,
            &data,
        )
        .map_err(|e| PenTransportError::InvalidArgument {
            reason: e.to_string(),
        })
    })
}

/// Decodes a legacy JSON `HostFrame::TerminalOutput` frame when `terminal_ws.binary/1` was not granted.
#[uniffi::export]
pub fn pen_decode_terminal_output_json_fallback(
    json: String,
) -> Result<FfiTerminalBinaryOutputFrame, PenTransportError> {
    guard_ffi(None, || {
        goat2_client_core::domains::terminal::decode_legacy_terminal_output_json(&json)
            .map(Into::into)
            .map_err(|e| PenTransportError::InvalidArgument {
                reason: e.to_string(),
            })
    })
}

/// Encodes a client-to-host `ClientFrame::TerminalInput` JSON frame (`T1` is host-to-client only).
#[uniffi::export]
pub fn pen_encode_terminal_input_frame(
    terminal_id: String,
    data: String,
    thread_id: Option<String>,
    machine_node_id: Option<String>,
    machine_name: Option<String>,
) -> Result<String, PenTransportError> {
    guard_ffi(None, || {
        let machine = match (machine_node_id, machine_name) {
            (Some(node_id), Some(name)) => {
                Some(goat2_client_core::routing::WireMachineRef { node_id, name })
            }
            (None, None) => None,
            _ => {
                return Err(PenTransportError::InvalidArgument {
                    reason: "machine_node_id and machine_name must both be set or both omitted"
                        .into(),
                });
            }
        };
        goat2_client_core::domains::terminal::encode_terminal_input_json(
            &terminal_id,
            &data,
            thread_id.as_deref(),
            machine.as_ref(),
        )
        .map_err(|e| PenTransportError::InvalidArgument {
            reason: e.to_string(),
        })
    })
}

/// After a network path change: every Rust dialer of the process forgets its relay winners and every resolved MagicDNS
/// name is dropped (Go `mobile.ForgetRelayWinners`). Open sockets and tunnels are untouched. Needs no transport.
#[uniffi::export]
pub fn pen_forget_paths() {
    let _ = std::panic::catch_unwind(forget_paths);
}

/// After a transport change or a return from the background: no open relay tunnel of the process (WebSocket and HTTP
/// services alike) takes a new session; each ends with its last one (Go `mobile.RetireTunnels`). In the foreground every
/// link also has to answer within 10 s, so a dead one ends with its sessions. Needs no service.
/// Returns how many tunnel sets were reached.
#[uniffi::export]
pub fn pen_retire_tunnels() -> u32 {
    std::panic::catch_unwind(link_health::retire_tunnels)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        .unwrap_or(0)
}

/// Sync-only UniFFI manager for mobile Rust Pen sockets.
#[derive(uniffi::Object)]
pub struct PenTransportManager {
    inner: Arc<ManagerInner>,
}

#[uniffi::export]
impl PenTransportManager {
    #[uniffi::constructor]
    pub fn new(config: PenTransportConfig) -> Result<Arc<Self>, PenTransportError> {
        Self::new_inner(config)
    }

    /// Use the process cache while retaining this manager's independent
    /// admission fence for opens already in flight.
    #[uniffi::constructor]
    pub fn new_with_direct_hint_cache(
        config: PenTransportConfig,
        cache: Arc<PenDirectHintCache>,
    ) -> Result<Arc<Self>, PenTransportError> {
        Self::new_with_direct_hint_cache_inner(config, cache)
    }

    /// Synchronously validates options, reserves a pending slot, lazily boots the internal Tokio
    /// runtime, and spawns the Pen dial + inner WebSocket task.
    pub fn open_socket(
        &self,
        options: PenOpenOptions,
        listener: Arc<dyn PenSocketListener>,
    ) -> Result<(), PenTransportError> {
        self.open_socket_inner(options, listener)
    }

    /// Cancels an in-flight `open_socket` (or active socket) matching `(socket_id, generation)`.
    /// When `generation == 0`, matches whichever slot currently occupies `socket_id`.
    pub fn cancel_open(
        &self,
        socket_id: String,
        generation: u64,
    ) -> Result<bool, PenTransportError> {
        self.cancel_open_inner(socket_id, generation)
    }

    /// Enqueues a UTF-8 text frame onto an open socket's bounded FIFO queue (64 frames / 8 MiB).
    pub fn send_text(&self, socket_id: String, text: String) -> Result<(), PenTransportError> {
        self.send_text_inner(socket_id, text)
    }

    /// Enqueues a PCM16 chunk on a speech socket. Machine traffic uses negotiated SchemaBinary.
    pub fn send_binary(&self, socket_id: String, data: Vec<u8>) -> Result<(), PenTransportError> {
        self.send_binary_inner(socket_id, data)
    }

    /// Offers SchemaBinary (`codec.schema_binary/1` + `flow.credit_window/1`) on an open socket
    /// Offers `client_ws.zstd/1` with the pinned dictionary (and SchemaBinary + credit window when
    /// `include_schema_binary`) on an open socket and queues the `transport_negotiate` frame. Once the host grants it,
    /// `Z1` frames arrive as their JSON text (`on_text_frame`).
    pub fn offer_client_ws_zstd(
        &self,
        socket_id: String,
        req_id: String,
        include_schema_binary: bool,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            self.offer_zstd_for_socket(&socket_id, req_id, include_schema_binary)
        })
    }

    /// Offers SchemaBinary (`codec.schema_binary/1` + `flow.credit_window/1`) on an open socket
    /// and queues the `transport_negotiate` JSON frame.
    pub fn offer_schema_binary(
        &self,
        socket_id: String,
        req_id: String,
    ) -> Result<(), PenTransportError> {
        self.offer_schema_binary_inner(socket_id, req_id)
    }

    /// Offers `terminal_ws.binary/1` (raw `T1` PTY output framing) on an open socket and queues
    /// the `transport_negotiate` JSON frame. Falls back cleanly to legacy JSON `terminal_output`
    /// when the host does not grant `terminal_ws.binary/1`.
    pub fn offer_terminal_binary(
        &self,
        socket_id: String,
        req_id: String,
    ) -> Result<(), PenTransportError> {
        self.offer_transport_capabilities_inner(socket_id, req_id, false, false, true, false)
    }

    /// Sends one combined `transport_negotiate` offer (`client_ws.zstd/1`, SchemaBinary, and/or
    /// `terminal_ws.binary/1`) on an open socket. Because hosts latch on the first valid offer,
    /// callers wanting both `Z1` and `T1` should call this once on socket open.
    pub fn offer_transport_capabilities(
        &self,
        socket_id: String,
        req_id: String,
        include_zstd: bool,
        include_schema_binary: bool,
        include_terminal_binary: bool,
    ) -> Result<(), PenTransportError> {
        self.offer_transport_capabilities_inner(
            socket_id,
            req_id,
            include_zstd,
            include_schema_binary,
            include_terminal_binary,
            false,
        )
    }

    /// Returns `true` iff the host granted `terminal_ws.binary/1` (`T1`) on `socket_id`.
    pub fn is_terminal_binary_granted(&self, socket_id: String) -> bool {
        self.is_terminal_binary_granted_inner(socket_id)
    }

    /// Encodes and queues one client-to-host `ClientFrame::TerminalInput` text frame on `socket_id`.
    pub fn send_terminal_input(
        &self,
        socket_id: String,
        terminal_id: String,
        data: String,
        thread_id: Option<String>,
        machine_node_id: Option<String>,
        machine_name: Option<String>,
    ) -> Result<(), PenTransportError> {
        self.send_terminal_input_inner(
            socket_id,
            terminal_id,
            data,
            thread_id,
            machine_node_id,
            machine_name,
        )
    }

    /// Encodes and queues one simulator/emulator input JSON frame on an active `/ws/device-stream` socket.
    pub fn send_device_stream_input(
        &self,
        socket_id: String,
        input: FfiDeviceStreamInput,
    ) -> Result<(), PenTransportError> {
        self.send_device_stream_input_inner(socket_id, input)
    }

    /// Queues one tagged binary input frame (`0x03`/`0x04`/`0x06`/`0x07`) on an active `/ws/device-stream` socket.
    pub fn send_device_stream_binary(
        &self,
        socket_id: String,
        data: Vec<u8>,
    ) -> Result<(), PenTransportError> {
        self.send_device_stream_binary_inner(socket_id, data)
    }

    /// Validates and chunks PCM16 audio uplink (`<= 64 KiB`) into `<= 16 KiB` binary frames on `/ws/speech/*`.
    pub fn send_live_voice_pcm16(
        &self,
        socket_id: String,
        pcm16: Vec<u8>,
    ) -> Result<u32, PenTransportError> {
        self.send_live_voice_pcm16_inner(socket_id, pcm16)
    }

    /// Validates and queues a JSON control/barge-in frame (`<= 32 KiB`) on `/ws/speech/*`.
    pub fn send_live_voice_control(
        &self,
        socket_id: String,
        control_json: String,
    ) -> Result<(), PenTransportError> {
        self.send_live_voice_control_inner(socket_id, control_json)
    }

    /// Encodes `text` as a SchemaBinary S0 Control frame (GSB1) after SchemaBinary was granted
    /// on `socket_id`, and queues it on the bounded outbound FIFO.
    pub fn send_schema_binary(
        &self,
        socket_id: String,
        text: String,
    ) -> Result<(), PenTransportError> {
        self.send_schema_binary_inner(socket_id, text)
    }

    /// Initiates a clean close of `socket_id` with `(code, reason)`.
    pub fn close_socket(
        &self,
        socket_id: String,
        code: u16,
        reason: String,
    ) -> Result<bool, PenTransportError> {
        self.close_socket_inner(socket_id, code, reason)
    }

    /// Returns the winning path (`Direct` / `Relay` / `Unknown`) for `socket_id`.
    pub fn socket_path(&self, socket_id: String) -> PenPathKind {
        self.socket_path_inner(socket_id)
    }

    pub fn forget_relay_winners(&self) {
        let _ = guard_ffi(Some(&self.inner.panics_caught), || {
            // This manager's winners only; a network path change also calls `pen_forget_paths` (every Rust dialer and
            // the MagicDNS names), once, from the native module.
            self.inner.winners.forget_all();
            Ok(())
        });
    }

    pub fn forget_node_relay_winner(&self, node_id: String) {
        let _ = guard_ffi(Some(&self.inner.panics_caught), || {
            self.inner.winners.forget_node(&node_id);
            Ok(())
        });
    }

    pub fn forget_direct_addrs(&self, node_id: String) {
        let _ = guard_ffi(Some(&self.inner.panics_caught), || {
            self.inner.direct_cache.forget_node(&node_id);
            Ok(())
        });
    }

    pub fn clear_direct_addrs(&self) {
        let _ = guard_ffi(Some(&self.inner.panics_caught), || {
            self.inner.direct_cache.clear_all();
            Ok(())
        });
    }

    /// Returns the shared persistent `PenDirectHintCache` wired into this manager, if any, so
    /// mobile callers can invoke `forget_nodes`, `clear`, or `note_network_changed` directly.
    pub fn direct_hint_cache(&self) -> Option<Arc<PenDirectHintCache>> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            Ok(self.inner.hint_store.clone())
        })
        .ok()
        .flatten()
    }

    pub fn stats(&self) -> PenTransportStats {
        self.stats_inner()
    }

    /// Idempotent teardown: delivers `on_close(1001)` to every live/pending socket outside all
    /// locks and shuts down the internal Tokio runtime with a bounded 500ms timeout (offloading
    /// off Tokio worker threads if called reentrantly from a listener callback).
    pub fn shutdown(&self) {
        self.shutdown_inner();
    }
}
