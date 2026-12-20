//! Stage 4 Mobile Pen Client Transport FFI (`goat2-client-ffi`).
//!
//! Single-library invariant: this module joins `goat2-client-ffi` alongside `ClientCoreEngine` and
//! `ConversationCache` so mobile builds link exactly one Rust library with zero async UniFFI
//! exports. All network I/O runs on a lazy internal 2-thread Tokio runtime (`"goat-pen-rs"`).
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

use crate::error::{redact_error_message, strip_url_query};
use futures_util::StreamExt;
use goat2_mobile_transport::pen::client::{
    BUSY_MESSAGE, BoundedOutboundQueue, DEFAULT_WRITE_TIMEOUT, DialLegs, InboundBinaryOutcome,
    InboundBinaryProcessor, MAX_WS_FRAME_BYTES, OutboundWsFrame, PassThroughBinaryProcessor,
    PenClientError, PenDialOptions, PenDialed, SocketNegotiationState, WinningPathKind,
    ZstdGrantMode, dial_pen_session_cached_over, dial_session_over, listed_session,
    refresh_direct_addrs, send_inner_ws_message, splice_pen_stream,
    upgrade_inner_websocket_with_cancel,
};
use goat2_mobile_transport::pen::failback::{
    FailbackClock, FailbackScheduler, FailbackWatch, MoveFn, REDIAL_CLOSE_CODE, REDIAL_REASON,
    RelayProber,
};
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_b64url, encode_b64url, node_id as derive_node_id,
    x25519_public_from_private,
};
use goat2_mobile_transport::pen::noise::PqMode;
use goat2_mobile_transport::pen::pathrace::{
    DirectAddrCache, RelayWinnerCache, forget_paths, path_generation,
};
use goat2_mobile_transport::pen::wire::{ChannelTag, close_code};
use goat2_mobile_transport::svc::http_pool::close_idle_everywhere;
use goat2_mobile_transport::svc::tunnel_v2::{TunnelStats, Tunnels, retire_process_tunnels};
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime};
use tokio::sync::{Notify, watch};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use zeroize::Zeroizing;

#[path = "pen_direct_hints_ffi.rs"]
mod direct_hints;
use direct_hints::CachedDial;
pub use direct_hints::{PenDirectHintCache, PenHintStoreError, pen_direct_hint_cache_open};

pub const DEFAULT_MAX_ACTIVE_SOCKETS: u32 = 64;
pub const DEFAULT_MAX_PENDING_OPENS: u32 = 64;
pub const MAX_CONFIG_SOCKETS: u32 = 256;
pub const DEFAULT_OPEN_TIMEOUT_MS: u64 = 15_000;
const MIN_OPEN_TIMEOUT_MS: u64 = 100;
const MAX_OPEN_TIMEOUT_MS: u64 = 120_000;
const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);
const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_millis(250);

// ---- UniFFI Records, Enums, Errors, Listener ----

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

#[uniffi::export]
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

#[uniffi::export]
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

#[uniffi::export]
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

// ---- Manager internals ----

/// After a network path change: every Rust dialer of the process forgets its relay winners and every resolved MagicDNS
/// name is dropped (Go `mobile.ForgetRelayWinners`). Open sockets and tunnels are untouched. Needs no transport.
#[uniffi::export]
pub fn pen_forget_paths() {
    let _ = std::panic::catch_unwind(forget_paths);
}

/// After a transport change or a return from the background: no open relay tunnel of the process (WebSocket and HTTP
/// services alike) takes a new session; each ends with its last one (Go `mobile.RetireTunnels`). Needs no service.
/// Returns how many tunnel sets were reached.
#[uniffi::export]
pub fn pen_retire_tunnels() -> u32 {
    std::panic::catch_unwind(retire_process_tunnels)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        .unwrap_or(0)
}

/// Whether `ws_path` is a speech route, read as Go reads it (`socket.go:335-352`: the request path, percent-decoded,
/// without its query or fragment): only there may the app send raw PCM16, and inbound binary passes to the app.
pub fn is_speech_route(ws_path: &str) -> bool {
    let path = ws_path.split(['?', '#']).next().unwrap_or_default();
    // A malformed escape makes Go's parse fail (no socket at all); here it is simply no speech route.
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            decoded.push(b);
            continue;
        }
        let hex = |c: Option<u8>| c.and_then(|c| (c as char).to_digit(16));
        match (hex(bytes.next()), hex(bytes.next())) {
            (Some(h), Some(l)) => decoded.push((h * 16 + l) as u8),
            _ => return false,
        }
    }
    decoded.starts_with(b"/ws/speech/")
}

/// The production `client_ws.zstd/1` decoder of Rust Pen sockets ([crate::zstd_bridge::decode_z1]): a granted `Z1`
/// frame reaches the app as its JSON text; a bad one closes the socket with the host's code (1002, 1003, 1007, 1009).
/// Without a grant on the socket the transport refuses every `Z1` frame (1003) before this runs.
pub struct Z1Processor;

impl InboundBinaryProcessor for Z1Processor {
    fn supports_zstd(&self) -> bool {
        true
    }

    fn process(
        &self,
        _socket_id: &str,
        mode: ZstdGrantMode,
        payload: &[u8],
    ) -> InboundBinaryOutcome {
        use crate::zstd_bridge::{BridgeError, ClientWsZstdMode, decode_z1};
        let mode = match mode {
            ZstdGrantMode::Off => ClientWsZstdMode::Off,
            ZstdGrantMode::Raw => ClientWsZstdMode::Raw,
            ZstdGrantMode::Dict => ClientWsZstdMode::Dict,
        };
        match decode_z1(payload, mode) {
            Ok(text) => InboundBinaryOutcome::DecodedText(text),
            Err(BridgeError::Refused { close_code, reason }) => {
                InboundBinaryOutcome::Reject { close_code, reason }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotPhase {
    Pending,
    Active,
    Closed,
}

#[derive(Default)]
struct CallbackOrderGate {
    /// Count of currently executing non-terminal listener callbacks (`on_open`, `on_text_frame`,
    /// `on_binary_frame`). While > 0, any concurrent `finish_socket_once` defers `on_close` until
    /// the in-flight callback returns, ensuring strict ordering without holding locks across FFI.
    in_flight: usize,
    /// Set to `true` once `finish_socket_once` has claimed terminal close. Once true, NO further
    /// `on_text_frame` or `on_binary_frame` callback may start.
    terminal: bool,
    deferred_close: Option<PenCloseEvent>,
}

struct SocketSlot {
    socket_id: String,
    generation: u64,
    is_speech: bool,
    listener: Arc<dyn PenSocketListener>,
    phase: Mutex<SlotPhase>,
    path_kind: Mutex<PenPathKind>,
    callback_gate: Mutex<CallbackOrderGate>,
    closed: AtomicBool,
    cancel: Arc<Notify>,
    canceled_flag: Arc<AtomicBool>,
    /// Level-triggered cancellation channel so `reader_task` and pre-dial waits never miss a
    /// pre-cancelled or mid-callback wakeup.
    cancel_tx: watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
    outbound: Arc<BoundedOutboundQueue>,
    negotiation: Arc<Mutex<SocketNegotiationState>>,
    /// The relay that carries the socket (`None` before it opened or on a direct path).
    relay: Mutex<Option<String>>,
    /// Level-triggered signal set once a failback move claimed this socket (terminal close 4000).
    redial_tx: watch::Sender<bool>,
    redial_rx: watch::Receiver<bool>,
    /// The socket's terminal cause once something claimed it ahead of its close (a failback move). First wins:
    /// every finish path reports it (finish_socket_once), whichever path finishes the socket.
    terminal: Mutex<Option<(u16, String)>>,
}

impl SocketSlot {
    fn trigger_cancel(&self) {
        self.canceled_flag.store(true, Ordering::Release);
        let _ = self.cancel_tx.send(true);
        self.cancel.notify_waiters();
    }
}

async fn wait_watch_true(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

/// Claim permission to invoke a non-terminal frame callback (`on_text_frame` / `on_binary_frame`).
/// Returns `false` if the socket is already terminal/closed so frames can NEVER fire after `on_close`.
fn try_enter_frame_callback(slot: &SocketSlot) -> bool {
    let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
    if gate.terminal || slot.closed.load(Ordering::Acquire) {
        return false;
    }
    gate.in_flight += 1;
    true
}

/// Release an in-flight non-terminal callback and return any `on_close` deferred while it ran.
fn leave_callback_and_take_deferred(slot: &SocketSlot) -> Option<PenCloseEvent> {
    let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
    gate.in_flight = gate.in_flight.saturating_sub(1);
    if gate.in_flight == 0 {
        gate.deferred_close.take()
    } else {
        None
    }
}

enum FrameDelivery {
    /// Callback ran and succeeded; socket remains open.
    Delivered,
    /// Socket is already terminal/closed (or a deferred `on_close` was delivered right after this
    /// frame returned); `reader_task` must exit immediately without firing further callbacks.
    Closed,
    /// Listener returned an error or panicked; `reader_task` must send `1011` and close.
    ListenerFailed(String),
}

fn deliver_frame_with_gate<F>(inner: &ManagerInner, slot: &SocketSlot, invoke: F) -> FrameDelivery
where
    F: FnOnce() -> Result<(), PenListenerError>,
{
    if !try_enter_frame_callback(slot) {
        return FrameDelivery::Closed;
    }
    let res = invoke_listener_fallible(inner, invoke);
    if let Some(close_ev) = leave_callback_and_take_deferred(slot) {
        let _ = invoke_listener_fallible(inner, || slot.listener.on_close(close_ev));
        return FrameDelivery::Closed;
    }
    match res {
        Ok(()) => FrameDelivery::Delivered,
        Err(err_msg) => FrameDelivery::ListenerFailed(err_msg),
    }
}

struct ManagerState {
    slots: HashMap<String, Arc<SocketSlot>>,
    pending_opens: u64,
    active_sockets: u64,
    total_opened: u64,
    total_closed: u64,
    shutdown: bool,
    runtime: Option<Runtime>,
}

struct ManagerInner {
    config: PenTransportConfig,
    state: Mutex<ManagerState>,
    winners: RelayWinnerCache,
    /// Per-node admission generations (and, without a hint store, the in-memory hints).
    direct_cache: Arc<DirectAddrCache>,
    /// Shared process cache, when Rust owns the hint file this launch.
    hint_store: Option<Arc<PenDirectHintCache>>,
    binary_processor: Option<Arc<dyn InboundBinaryProcessor>>,
    /// Moves sockets that landed on a relay other than the node's primary back to it.
    failback: FailbackScheduler,
    failback_paused: AtomicBool,
    /// The relay tunnels this manager's dials share (one per relay, node and channel); retired process-wide.
    tunnels: Tunnels,
    total_text_frames_in: AtomicU64,
    total_binary_frames_in: AtomicU64,
    total_frames_out: AtomicU64,
    listener_failures: AtomicU64,
    panics_caught: AtomicU64,
}

impl ManagerInner {
    // Only terminal cleanup may recover the guard to drain listeners and the runtime.
    fn checked_state(&self) -> Result<std::sync::MutexGuard<'_, ManagerState>, PenTransportError> {
        self.state.lock().map_err(|_| PenTransportError::Poisoned)
    }

    fn ensure_runtime_handle(&self) -> Result<Handle, PenTransportError> {
        let mut guard = self.checked_state()?;
        if guard.shutdown {
            return Err(PenTransportError::ShutDown);
        }
        if let Some(ref rt) = guard.runtime {
            return Ok(rt.handle().clone());
        }
        let rt = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("goat-pen-rs")
            .enable_all()
            .build()
            .map_err(|e| PenTransportError::Internal {
                reason: format!("failed to build tokio runtime: {e}"),
            })?;
        let handle = rt.handle().clone();
        guard.runtime = Some(rt);
        Ok(handle)
    }

    fn record_listener_failure(&self, panicked: bool) {
        self.listener_failures.fetch_add(1, Ordering::Relaxed);
        if panicked {
            self.panics_caught.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn build(
        config: PenTransportConfig,
        binary_processor: Option<Arc<dyn InboundBinaryProcessor>>,
        hint_store: Option<Arc<PenDirectHintCache>>,
    ) -> Self {
        Self::build_with_failback(
            config,
            binary_processor,
            hint_store,
            FailbackScheduler::system(),
        )
    }

    fn build_with_failback(
        config: PenTransportConfig,
        binary_processor: Option<Arc<dyn InboundBinaryProcessor>>,
        hint_store: Option<Arc<PenDirectHintCache>>,
        failback: FailbackScheduler,
    ) -> Self {
        Self {
            config,
            state: Mutex::new(ManagerState {
                slots: HashMap::new(),
                pending_opens: 0,
                active_sockets: 0,
                total_opened: 0,
                total_closed: 0,
                shutdown: false,
                runtime: None,
            }),
            winners: RelayWinnerCache::new(),
            direct_cache: Arc::new(DirectAddrCache::new()),
            hint_store,
            binary_processor,
            failback,
            failback_paused: AtomicBool::new(false),
            tunnels: Tunnels::default(),
            total_text_frames_in: AtomicU64::new(0),
            total_binary_frames_in: AtomicU64::new(0),
            total_frames_out: AtomicU64::new(0),
            listener_failures: AtomicU64::new(0),
            panics_caught: AtomicU64::new(0),
        }
    }
}

/// Sync-only UniFFI manager for mobile Rust Pen sockets.
#[derive(uniffi::Object)]
pub struct PenTransportManager {
    inner: Arc<ManagerInner>,
}

impl PenTransportManager {
    /// Rust-only constructor allowing a custom `InboundBinaryProcessor` (e.g. bridging Stage 1's
    /// `goat2_client_ffi::zstd_bridge::decode_z1` once merged, or test processors).
    pub fn with_binary_processor(
        config: PenTransportConfig,
        processor: Arc<dyn InboundBinaryProcessor>,
    ) -> Result<Arc<Self>, PenTransportError> {
        config.validate()?;
        Ok(Arc::new(Self {
            inner: Arc::new(ManagerInner::build(config, Some(processor), None)),
        }))
    }

    /// Rust-only helper to negotiate `client_ws.zstd/1` (plus optional SchemaBinary) on an open
    /// socket ONLY when an `InboundBinaryProcessor` with `supports_zstd() == true` is installed.
    pub fn offer_zstd_for_socket(
        &self,
        socket_id: &str,
        req_id: String,
        include_schema_binary: bool,
    ) -> Result<(), PenTransportError> {
        let supports = self
            .inner
            .binary_processor
            .as_ref()
            .is_some_and(|p| p.supports_zstd());
        if !supports {
            return Err(PenTransportError::NotNegotiated {
                reason: "zstd binary processor is not installed".into(),
            });
        }
        let slot = self.lookup_active_slot(socket_id)?;
        let frame = {
            let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
            neg.record_zstd_offer(req_id.clone(), include_schema_binary)
                .map_err(|e| PenTransportError::InvalidArgument {
                    reason: e.to_string(),
                })?
        };
        if let Err(e) = slot.outbound.try_push(OutboundWsFrame::Text(frame)) {
            // The offer never left: take it back so the socket can offer again.
            slot.negotiation
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .withdraw_offer(&req_id);
            return Err(PenTransportError::QueueFull {
                reason: e.to_string(),
            });
        }
        self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Rust-only: counters of this manager's relay tunnels (tests and diagnostics).
    pub fn tunnel_stats(&self) -> TunnelStats {
        self.inner.tunnels.stats()
    }

    /// Rust-only: whether this manager's probe found that `relay_url` offers tunnels (its pong came back).
    pub fn relay_tunnel_supported(&self, relay_url: &str) -> bool {
        self.inner.tunnels.supported(relay_url)
    }

    /// Rust-only: whether a relay won this manager's last race with direct candidates to `node_id` (tests).
    pub fn relay_won_last(&self, node_id: &str) -> bool {
        self.inner.winners.relay_won_last(node_id)
    }

    /// Rust-only constructor with an injected failback clock and relay prober (tests drive a manual clock; the
    /// UniFFI constructors use the system clock and the WebSocket prober).
    pub fn with_failback(
        config: PenTransportConfig,
        clock: Arc<dyn FailbackClock>,
        prober: Arc<dyn RelayProber>,
    ) -> Result<Arc<Self>, PenTransportError> {
        config.validate()?;
        Ok(Arc::new(Self {
            inner: Arc::new(ManagerInner::build_with_failback(
                config,
                None,
                None,
                FailbackScheduler::new(clock, prober),
            )),
        }))
    }

    /// Rust-only: the relay that carries an open socket (`None` when unknown, direct or closed).
    pub fn socket_relay(&self, socket_id: &str) -> Option<String> {
        let slot = self.lookup_active_slot(socket_id).ok()?;
        slot.relay.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Rust-only hook for the app's background quiesce: pausing stops every failback timer and probe; resuming
    /// starts them again.
    pub fn set_failback_paused(&self, paused: bool) {
        self.inner.failback_paused.store(paused, Ordering::Release);
        self.inner.failback.set_paused(paused);
    }

    /// Rust-only diagnostic for tests/lifecycle: whether background quiesce has paused failback.
    #[doc(hidden)]
    pub fn is_failback_paused(&self) -> bool {
        self.inner.failback_paused.load(Ordering::Acquire)
    }

    /// Rust-only: nodes with a failback schedule now (sockets on a relay other than the node's primary).
    pub fn failback_watched_nodes(&self) -> usize {
        self.inner.failback.watched_nodes()
    }

    fn lookup_active_slot(&self, socket_id: &str) -> Result<Arc<SocketSlot>, PenTransportError> {
        let guard = self.inner.checked_state()?;
        if guard.shutdown {
            return Err(PenTransportError::ShutDown);
        }
        let slot = guard.slots.get(socket_id).cloned().ok_or_else(|| {
            PenTransportError::SocketNotFound {
                socket_id: socket_id.to_owned(),
            }
        })?;
        drop(guard);
        let phase = *slot.phase.lock().unwrap_or_else(|e| e.into_inner());
        if phase != SlotPhase::Active {
            return Err(PenTransportError::SocketNotFound {
                socket_id: socket_id.to_owned(),
            });
        }
        Ok(slot)
    }
}

#[uniffi::export]
impl PenTransportManager {
    #[uniffi::constructor]
    pub fn new(config: PenTransportConfig) -> Result<Arc<Self>, PenTransportError> {
        guard_ffi(None, || {
            config.validate()?;
            let hint_store = match config.direct_hints_path.as_deref() {
                Some(path) => {
                    let cache = pen_direct_hint_cache_open(path.to_owned(), config.channel)
                        .map_err(|e| PenTransportError::InvalidArgument {
                            reason: redact_error_message(&e.to_string()),
                        })?;
                    crate::pen_http_media_ffi::set_shared_direct_hint_cache(
                        config.channel,
                        Arc::clone(&cache),
                    );
                    Some(cache)
                }
                None => None,
            };
            Ok(Arc::new(Self {
                inner: Arc::new(ManagerInner::build(
                    config,
                    Some(Arc::new(Z1Processor)),
                    hint_store,
                )),
            }))
        })
    }

    /// Use the process cache while retaining this manager's independent
    /// admission fence for opens already in flight.
    #[uniffi::constructor]
    pub fn new_with_direct_hint_cache(
        config: PenTransportConfig,
        cache: Arc<PenDirectHintCache>,
    ) -> Result<Arc<Self>, PenTransportError> {
        guard_ffi(None, || {
            config.validate()?;
            Ok(Arc::new(Self {
                inner: Arc::new(ManagerInner::build(
                    config,
                    Some(Arc::new(Z1Processor)),
                    Some(cache),
                )),
            }))
        })
    }

    /// Synchronously validates options, reserves a pending slot, lazily boots the internal Tokio
    /// runtime, and spawns the Pen dial + inner WebSocket task.
    pub fn open_socket(
        &self,
        mut options: PenOpenOptions,
        listener: Arc<dyn PenSocketListener>,
    ) -> Result<(), PenTransportError> {
        let local_noise_key_b64 = Zeroizing::new(std::mem::take(&mut options.local_noise_key_b64));
        let local_sign_key_b64 = Zeroizing::new(std::mem::take(&mut options.local_sign_key_b64));
        guard_ffi(Some(&self.inner.panics_caught), || {
            let epoch = self.inner.direct_cache.current_epoch(&options.node_id);
            let admission = self
                .inner
                .hint_store
                .as_ref()
                .map(|cache| cache.admit(&options.node_id));
            let (dial_opts, identity) = parse_open_options(
                &options,
                &local_noise_key_b64,
                &local_sign_key_b64,
                &self.inner.config,
                &self.inner.direct_cache,
                admission.is_some(),
            )?;
            let shared = admission.map(|(cache, token)| {
                CachedDial::begin(cache, token, epoch, &dial_opts, &identity)
            });
            let handle = self.inner.ensure_runtime_handle()?;

            let is_speech = is_speech_route(&options.ws_path);
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let (redial_tx, redial_rx) = watch::channel(false);
            let slot = Arc::new(SocketSlot {
                socket_id: options.socket_id.clone(),
                generation: options.generation,
                is_speech,
                listener,
                phase: Mutex::new(SlotPhase::Pending),
                path_kind: Mutex::new(PenPathKind::Unknown),
                callback_gate: Mutex::new(CallbackOrderGate::default()),
                closed: AtomicBool::new(false),
                cancel: Arc::new(Notify::new()),
                canceled_flag: Arc::new(AtomicBool::new(false)),
                cancel_tx,
                cancel_rx,
                outbound: Arc::new(BoundedOutboundQueue::new()),
                negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
                relay: Mutex::new(None),
                redial_tx,
                redial_rx,
                terminal: Mutex::new(None),
            });

            {
                let mut guard = self.inner.checked_state()?;
                if guard.shutdown {
                    return Err(PenTransportError::ShutDown);
                }
                if guard.slots.contains_key(&options.socket_id) {
                    return Err(PenTransportError::SocketAlreadyExists {
                        socket_id: options.socket_id,
                    });
                }
                let max_total_sockets = if self.inner.config.enforce_socket_cap {
                    (self.inner.config.max_active_sockets as usize).min(MAX_CONFIG_SOCKETS as usize)
                } else {
                    MAX_CONFIG_SOCKETS as usize
                };
                if guard.slots.len() >= max_total_sockets {
                    return Err(PenTransportError::CapExceeded {
                        reason: format!("total socket limit ({max_total_sockets}) reached"),
                    });
                }
                if guard.pending_opens >= self.inner.config.max_pending_opens as u64 {
                    return Err(PenTransportError::CapExceeded {
                        reason: format!(
                            "pending opens cap ({}) reached",
                            self.inner.config.max_pending_opens
                        ),
                    });
                }
                if self.inner.config.enforce_socket_cap
                    && (guard.active_sockets + guard.pending_opens)
                        >= self.inner.config.max_active_sockets as u64
                {
                    return Err(PenTransportError::CapExceeded {
                        reason: format!(
                            "active socket cap ({}) reached",
                            self.inner.config.max_active_sockets
                        ),
                    });
                }
                guard
                    .slots
                    .insert(options.socket_id.clone(), Arc::clone(&slot));
                guard.pending_opens += 1;
            }

            let inner = Arc::clone(&self.inner);
            let slot_for_worker = Arc::clone(&slot);
            let inner_for_sup = Arc::clone(&self.inner);
            let slot_for_sup = Arc::clone(&slot);

            let worker_handle = handle.spawn(async move {
                run_socket_lifecycle(inner, slot_for_worker, dial_opts, identity, epoch, shared)
                    .await;
            });

            // Supervise the worker task so any unexpected panic still settles `on_close(1011)` and
            // decrements counters instead of leaking a pending/active socket forever.
            handle.spawn(async move {
                if let Err(join_err) = worker_handle.await
                    && join_err.is_panic()
                {
                    inner_for_sup.panics_caught.fetch_add(1, Ordering::Relaxed);
                    finish_socket_once(
                        &inner_for_sup,
                        &slot_for_sup,
                        1011,
                        "internal transport panic".into(),
                        false,
                        None,
                        Some("internal transport task panicked".into()),
                    );
                }
            });

            Ok(())
        })
    }

    /// Cancels an in-flight `open_socket` (or active socket) matching `(socket_id, generation)`.
    /// When `generation == 0`, matches whichever slot currently occupies `socket_id`.
    pub fn cancel_open(
        &self,
        socket_id: String,
        generation: u64,
    ) -> Result<bool, PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = {
                let guard = self.inner.checked_state()?;
                guard.slots.get(&socket_id).cloned()
            };
            let Some(slot) = slot else {
                return Ok(false);
            };
            if generation != 0 && slot.generation != generation {
                return Ok(false);
            }
            finish_socket_once(
                &self.inner,
                &slot,
                close_code::NORMAL,
                "canceled".into(),
                true,
                None,
                None,
            );
            Ok(true)
        })
    }

    /// Enqueues a UTF-8 text frame onto an open socket's bounded FIFO queue (64 frames / 8 MiB).
    pub fn send_text(&self, socket_id: String, text: String) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            if text.len() > MAX_WS_FRAME_BYTES {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!("text frame exceeds {MAX_WS_FRAME_BYTES} bytes"),
                });
            }
            let slot = self.lookup_active_slot(&socket_id)?;
            slot.outbound
                .try_push(OutboundWsFrame::Text(text))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    /// Enqueues a PCM16 chunk on a speech socket. Machine traffic uses negotiated SchemaBinary.
    pub fn send_binary(&self, socket_id: String, data: Vec<u8>) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            // Match GoatPen SendSpeech. Machine frames must use the negotiated schema path.
            const MAX_PCM_BYTES: usize = 16 * 1024;
            let slot = self.lookup_active_slot(&socket_id)?;
            if !slot.is_speech
                || data.is_empty()
                || data.len() > MAX_PCM_BYTES
                || !data.len().is_multiple_of(2)
            {
                return Err(PenTransportError::InvalidArgument {
                    reason: "invalid PCM16 speech frame".into(),
                });
            }
            slot.outbound
                .try_push(OutboundWsFrame::Binary(data))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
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
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            let frame = {
                let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                neg.record_schema_binary_offer(req_id).map_err(|e| {
                    PenTransportError::InvalidArgument {
                        reason: e.to_string(),
                    }
                })?
            };
            slot.outbound
                .try_push(OutboundWsFrame::Text(frame))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    /// Encodes `text` as a SchemaBinary S0 Control frame (GSB1) after SchemaBinary was granted
    /// on `socket_id`, and queues it on the bounded outbound FIFO.
    pub fn send_schema_binary(
        &self,
        socket_id: String,
        text: String,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            let encoded = {
                let neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                neg.encode_schema_binary_control(text).map_err(|e| {
                    PenTransportError::NotNegotiated {
                        reason: e.to_string(),
                    }
                })?
            };
            slot.outbound
                .try_push(OutboundWsFrame::Binary(encoded))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    /// Initiates a clean close of `socket_id` with `(code, reason)`.
    pub fn close_socket(
        &self,
        socket_id: String,
        code: u16,
        reason: String,
    ) -> Result<bool, PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = {
                let guard = self.inner.checked_state()?;
                guard.slots.get(&socket_id).cloned()
            };
            let Some(slot) = slot else {
                return Ok(false);
            };
            let close_code_val = if code == 0 { close_code::NORMAL } else { code };
            let phase = *slot.phase.lock().unwrap_or_else(|e| e.into_inner());
            if phase == SlotPhase::Pending {
                finish_socket_once(
                    &self.inner,
                    &slot,
                    close_code_val,
                    reason,
                    close_code_val == close_code::NORMAL,
                    None,
                    None,
                );
                return Ok(true);
            }
            // Active socket: best-effort enqueue Close frame; if queue full, force-close immediately.
            let push_res = slot.outbound.try_push(OutboundWsFrame::Close {
                code: close_code_val,
                reason: reason.clone(),
            });
            if push_res.is_err() {
                finish_socket_once(
                    &self.inner,
                    &slot,
                    close_code_val,
                    reason,
                    close_code_val == close_code::NORMAL,
                    None,
                    None,
                );
            }
            Ok(true)
        })
    }

    /// Returns the winning path (`Direct` / `Relay` / `Unknown`) for `socket_id`.
    pub fn socket_path(&self, socket_id: String) -> PenPathKind {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = {
                let guard = self.inner.checked_state()?;
                guard.slots.get(&socket_id).cloned()
            };
            Ok(slot
                .map(|s| *s.path_kind.lock().unwrap_or_else(|e| e.into_inner()))
                .unwrap_or(PenPathKind::Unknown))
        })
        .unwrap_or(PenPathKind::Unknown)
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
        guard_ffi(Some(&self.inner.panics_caught), || {
            let guard = self.inner.checked_state()?;
            Ok(PenTransportStats {
                active_sockets: guard.active_sockets,
                pending_opens: guard.pending_opens,
                total_opened: guard.total_opened,
                total_closed: guard.total_closed,
                total_text_frames_in: self.inner.total_text_frames_in.load(Ordering::Relaxed),
                total_binary_frames_in: self.inner.total_binary_frames_in.load(Ordering::Relaxed),
                total_frames_out: self.inner.total_frames_out.load(Ordering::Relaxed),
                listener_failures: self.inner.listener_failures.load(Ordering::Relaxed),
                panics_caught: self.inner.panics_caught.load(Ordering::Relaxed),
                direct_hint_cache: self.inner.hint_store.is_some(),
                runtime_started: guard.runtime.is_some(),
                shutdown: guard.shutdown,
            })
        })
        .unwrap_or(PenTransportStats {
            active_sockets: 0,
            pending_opens: 0,
            total_opened: 0,
            total_closed: 0,
            total_text_frames_in: 0,
            total_binary_frames_in: 0,
            total_frames_out: 0,
            listener_failures: 0,
            panics_caught: 1,
            direct_hint_cache: self.inner.hint_store.is_some(),
            runtime_started: false,
            shutdown: true,
        })
    }

    /// Idempotent teardown: delivers `on_close(1001)` to every live/pending socket outside all
    /// locks and shuts down the internal Tokio runtime with a bounded 500ms timeout (offloading
    /// off Tokio worker threads if called reentrantly from a listener callback).
    pub fn shutdown(&self) {
        let _ = guard_ffi(Some(&self.inner.panics_caught), || {
            let (drained_slots, runtime) = {
                let mut guard = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                guard.shutdown = true;
                let slots: Vec<Arc<SocketSlot>> = guard.slots.values().cloned().collect();
                let rt = guard.runtime.take();
                (slots, rt)
            };

            for slot in drained_slots {
                finish_socket_once(
                    &self.inner,
                    &slot,
                    1001,
                    "transport shutdown".into(),
                    false,
                    None,
                    None,
                );
            }

            if let Some(rt) = runtime {
                shutdown_runtime_safely(rt);
            }
            Ok(())
        });
    }
}

impl Drop for PenTransportManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn shutdown_runtime_safely(rt: Runtime) {
    if Handle::try_current().is_ok() {
        // Never call `Runtime::shutdown_timeout` from inside a Tokio worker thread (Tokio panics).
        let slot = Arc::new(Mutex::new(Some(rt)));
        let worker_slot = Arc::clone(&slot);
        if std::thread::Builder::new()
            .name("goat-pen-rs-drop".into())
            .spawn(move || {
                if let Some(rt) = worker_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
                }
            })
            .is_err()
            && let Some(rt) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            rt.shutdown_background();
        }
    } else {
        rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    }
}

fn guard_ffi<T, F>(panics: Option<&AtomicU64>, f: F) -> Result<T, PenTransportError>
where
    F: FnOnce() -> Result<T, PenTransportError>,
{
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        Err(_) => {
            if let Some(counter) = panics {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Err(PenTransportError::Internal {
                reason: "panic caught at FFI boundary".into(),
            })
        }
    }
}

fn parse_open_options(
    options: &PenOpenOptions,
    local_noise_key_b64: &str,
    local_sign_key_b64: &str,
    config: &PenTransportConfig,
    direct_cache: &DirectAddrCache,
    cache_owned_elsewhere: bool,
) -> Result<(PenDialOptions, PenIdentity), PenTransportError> {
    if options.socket_id.is_empty() || options.socket_id.len() > 128 {
        return Err(PenTransportError::InvalidArgument {
            reason: "socket_id must be 1..=128 bytes".into(),
        });
    }
    if options.node_id.is_empty() || options.node_id.len() > 128 {
        return Err(PenTransportError::InvalidArgument {
            reason: "node_id must be 1..=128 bytes".into(),
        });
    }
    if !options.ws_path.starts_with('/') || options.ws_path.starts_with("//") {
        return Err(PenTransportError::InvalidArgument {
            reason: "ws_path must start with single '/'".into(),
        });
    }
    let remote_pub_vec = decode_b64url(&options.remote_noise_pub_b64).map_err(|_| {
        PenTransportError::InvalidArgument {
            reason: "invalid remote_noise_pub_b64".into(),
        }
    })?;
    let remote_noise_pub: [u8; 32] =
        remote_pub_vec
            .try_into()
            .map_err(|_| PenTransportError::InvalidArgument {
                reason: "remote_noise_pub_b64 must decode to 32 bytes".into(),
            })?;
    // Shared routes are read on the blocking pool. A cache-only dial that
    // finds none closes asynchronously with "relay: no relays".
    if !cache_owned_elsewhere
        && options.relays.is_empty()
        && options.direct.is_empty()
        && direct_cache
            .hints(&options.node_id, remote_noise_pub)
            .0
            .is_empty()
    {
        return Err(PenTransportError::InvalidArgument {
            reason: "at least one relay or direct address is required".into(),
        });
    }

    let local_noise_vec = Zeroizing::new(decode_b64url(local_noise_key_b64).map_err(|_| {
        PenTransportError::InvalidArgument {
            reason: "invalid local_noise_key_b64".into(),
        }
    })?);
    if local_noise_vec.len() != 32 {
        return Err(PenTransportError::InvalidArgument {
            reason: "local_noise_key_b64 must decode to 32 bytes".into(),
        });
    }
    let mut local_noise_priv = Zeroizing::new([0u8; 32]);
    local_noise_priv.copy_from_slice(&local_noise_vec);

    let identity = if local_sign_key_b64.is_empty() {
        PenIdentity::from_phone_noise_key(*local_noise_priv).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid local noise key".into(),
            }
        })?
    } else {
        let local_sign_vec = Zeroizing::new(decode_b64url(local_sign_key_b64).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid local_sign_key_b64".into(),
            }
        })?);
        if local_sign_vec.len() != 32 {
            return Err(PenTransportError::InvalidArgument {
                reason: "local_sign_key_b64 must decode to 32 bytes".into(),
            });
        }
        let mut local_sign_seed = Zeroizing::new([0u8; 32]);
        local_sign_seed.copy_from_slice(&local_sign_vec);

        PenIdentity::from_seeds(*local_sign_seed, *local_noise_priv).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid local identity keys".into(),
            }
        })?
    };

    let timeout_ms = if options.timeout_ms == 0 {
        DEFAULT_OPEN_TIMEOUT_MS
    } else {
        options
            .timeout_ms
            .clamp(MIN_OPEN_TIMEOUT_MS, MAX_OPEN_TIMEOUT_MS)
    };

    let dial_opts = PenDialOptions {
        channel: config.channel.into(),
        node_id: options.node_id.clone(),
        remote_noise_pub,
        relays: options.relays.clone(),
        direct: options.direct.clone(),
        service: options.service.clone(),
        ws_path: options.ws_path.clone(),
        pq_mode: config.pq_mode.into(),
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_millis(timeout_ms),
        allow_loopback_direct: config.allow_loopback_direct,
        enforce_relay_allowlist: config.enforce_relay_allowlist,
        fallback_relays: options.fallback_relays.clone(),
    };
    Ok((dial_opts, identity))
}

fn invoke_listener_fallible<F>(inner: &ManagerInner, f: F) -> Result<(), String>
where
    F: FnOnce() -> Result<(), PenListenerError>,
{
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            inner.record_listener_failure(false);
            Err(redact_error_message(&e.to_string()))
        }
        Err(_) => {
            inner.record_listener_failure(true);
            Err("listener callback panicked".into())
        }
    }
}

// discipline-allow: suppression-reason terminal close carries wire code, reason, clean flag, refusal, and error
#[allow(clippy::too_many_arguments)]
fn finish_socket_once(
    inner: &Arc<ManagerInner>,
    slot: &Arc<SocketSlot>,
    code: u16,
    reason: String,
    clean: bool,
    refusal_reason: Option<String>,
    error: Option<String>,
) {
    if slot.closed.swap(true, Ordering::AcqRel) {
        return;
    }
    // A cause claimed before this finish (under the same lock the claim checked closed with) wins over the
    // caller's: a cancel, an app close, a shutdown or the reader racing a failback move still report 4000.
    let claimed = slot
        .terminal
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let (code, reason, clean, refusal_reason, error) = match claimed {
        Some((code, reason)) => (code, reason, false, None, None),
        None => (
            code,
            redact_error_message(&reason),
            clean,
            refusal_reason,
            error.map(|e| redact_error_message(&e)),
        ),
    };
    slot.trigger_cancel();
    slot.outbound.close_now();

    let prev_phase = {
        let mut phase_guard = slot.phase.lock().unwrap_or_else(|e| e.into_inner());
        let prev = *phase_guard;
        *phase_guard = SlotPhase::Closed;
        prev
    };

    {
        let mut guard = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let removed = match guard.slots.get(&slot.socket_id) {
            Some(existing) if Arc::ptr_eq(existing, slot) => {
                guard.slots.remove(&slot.socket_id);
                true
            }
            _ => false,
        };
        if removed {
            match prev_phase {
                SlotPhase::Pending => {
                    guard.pending_opens = guard.pending_opens.saturating_sub(1);
                }
                SlotPhase::Active => {
                    guard.active_sockets = guard.active_sockets.saturating_sub(1);
                }
                SlotPhase::Closed => {}
            }
            guard.total_closed += 1;
        }
    }

    let event = PenCloseEvent {
        socket_id: slot.socket_id.clone(),
        generation: slot.generation,
        code,
        reason,
        clean,
        refusal_reason,
        error,
    };
    // Serialize terminal `on_close` strictly after any in-progress `on_open` or frame callback,
    // and mark the gate terminal so no future `on_text_frame` / `on_binary_frame` can EVER fire
    // after `on_close` — without ever holding a lock across a foreign callback.
    let emit_now = {
        let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
        gate.terminal = true;
        if gate.in_flight > 0 {
            gate.deferred_close = Some(event);
            None
        } else {
            Some(event)
        }
    };
    if let Some(event) = emit_now {
        let _ = invoke_listener_fallible(inner, || slot.listener.on_close(event));
    }
}

async fn run_socket_lifecycle(
    inner: Arc<ManagerInner>,
    slot: Arc<SocketSlot>,
    dial_opts: PenDialOptions,
    identity: PenIdentity,
    epoch: (u64, u64),
    mut shared: Option<CachedDial>,
) {
    let deadline_start = std::time::Instant::now();
    if let Some(dial) = &mut shared {
        dial.snapshot(&inner.direct_cache).await;
    }
    // The socket needs a phone slot of its own: this key's idle HTTP sessions at the node give theirs back first (Go
    // `tunnelPool.closeIdleForNode`, `socket.go:293`), bounded, and never past a cancellation of the open.
    {
        let mut cancel_rx = slot.cancel_rx.clone();
        let phone_key = identity.noise_pub_b64();
        tokio::select! {
            biased;
            _ = wait_watch_true(&mut cancel_rx) => {}
            _ = close_idle_everywhere(&phone_key, &dial_opts.node_id) => {}
        }
    }
    let dial_res = match &shared {
        Some(dial) => {
            dial_session_over(
                &dial_opts,
                &listed_session(&dial_opts),
                &identity,
                &inner.winners,
                &dial.hints,
                &slot.cancel,
                &slot.canceled_flag,
                DialLegs {
                    tunnels: Some(&inner.tunnels),
                    live: Some(slot_live(&slot)),
                },
            )
            .await
        }
        // Without a hint store the in-memory cache already dropped the raced endpoints.
        None => dial_pen_session_cached_over(
            &dial_opts,
            &identity,
            &inner.winners,
            Some(&inner.direct_cache),
            &slot.cancel,
            &slot.canceled_flag,
            DialLegs {
                tunnels: Some(&inner.tunnels),
                live: Some(slot_live(&slot)),
            },
        )
        .await
        .map(|dialed| PenDialed {
            raced: Vec::new(),
            ..dialed
        }),
    };

    let PenDialed {
        link: outer_link,
        session,
        path: winning_path,
        relay: winning_relay,
        primary: primary_relay,
        raced,
        generation: dial_generation,
    } = match dial_res {
        Ok(ok) => ok,
        Err(err) => {
            let (code, refusal_reason, reason) = map_client_error(&err);
            if code == close_code::NOT_ADMITTED && refusal_reason.as_deref() != Some("unregistered")
            {
                match shared.take() {
                    Some(dial) => {
                        dial.report_refusal(&inner.direct_cache);
                    }
                    None => inner.direct_cache.forget_node(&dial_opts.node_id),
                }
            }
            finish_socket_once(
                &inner,
                &slot,
                code,
                reason.clone(),
                false,
                refusal_reason,
                Some(reason),
            );
            return;
        }
    };

    if slot.closed.load(Ordering::Acquire) {
        return;
    }

    let (duplex, mut outer_close_rx) = splice_pen_stream(outer_link, session);
    let upgrade_timeout = dial_opts
        .timeout
        .saturating_sub(deadline_start.elapsed())
        .max(Duration::from_millis(250));
    let ws = match upgrade_inner_websocket_with_cancel(
        duplex,
        &dial_opts.node_id,
        &dial_opts.ws_path,
        upgrade_timeout,
        &slot.cancel,
        &slot.canceled_flag,
    )
    .await
    {
        Ok(ws) => ws,
        Err(err) => {
            // A confirmed session the node or relay closed (a 4429 when the phone's slots filled meanwhile) fails the
            // upgrade with a stream error: report the close the splice saw instead.
            let err = match err {
                PenClientError::Canceled | PenClientError::Timeout => err,
                other => match tokio::time::timeout(CLOSE_FLUSH_TIMEOUT, &mut outer_close_rx).await
                {
                    Ok(Ok(Some(code))) if is_relay_answer(code) => relay_answer_error(code),
                    _ => other,
                },
            };
            let (code, refusal_reason, reason) = map_client_error(&err);
            finish_socket_once(
                &inner,
                &slot,
                code,
                reason.clone(),
                false,
                refusal_reason,
                Some(reason),
            );
            return;
        }
    };

    if slot.closed.load(Ordering::Acquire) {
        return;
    }

    let dial_opts_node_id = dial_opts.node_id.clone();
    let cache = Arc::clone(&inner.direct_cache);
    let winners = inner.winners.clone();
    match shared.take() {
        // A race from before a network path change teaches the hint store nothing about the new path.
        Some(_) if dial_generation != path_generation() => {}
        Some(dial) => {
            tokio::spawn(dial.report_session(
                cache,
                dial_opts,
                identity,
                winning_path,
                raced,
                winners,
            ));
        }
        None => {
            tokio::spawn(async move {
                refresh_direct_addrs(
                    &cache,
                    epoch,
                    &dial_opts,
                    &identity,
                    winning_path,
                    &winners,
                    dial_generation,
                )
                .await;
            });
        }
    }
    let path_kind: PenPathKind = winning_path.into();
    *slot.path_kind.lock().unwrap_or_else(|e| e.into_inner()) = path_kind;
    *slot.relay.lock().unwrap_or_else(|e| e.into_inner()) = winning_relay.clone();

    // Transition Pending -> Active and arm `open_in_progress` BEFORE releasing locks so a
    // concurrent `cancel_open`/`shutdown` can NEVER deliver `on_close` before `on_open`.
    {
        let Ok(mut guard) = inner.checked_state() else {
            finish_socket_once(
                &inner,
                &slot,
                1011,
                "transport state poisoned".into(),
                false,
                None,
                None,
            );
            return;
        };
        if guard.shutdown || slot.closed.load(Ordering::Acquire) {
            drop(guard);
            finish_socket_once(
                &inner,
                &slot,
                1001,
                "transport shutdown".into(),
                false,
                None,
                None,
            );
            return;
        }
        let mut phase_guard = slot.phase.lock().unwrap_or_else(|e| e.into_inner());
        if *phase_guard != SlotPhase::Pending {
            return;
        }
        let mut gate = slot.callback_gate.lock().unwrap_or_else(|e| e.into_inner());
        if gate.terminal || slot.closed.load(Ordering::Acquire) {
            return;
        }
        gate.in_flight += 1;
        *phase_guard = SlotPhase::Active;
        guard.pending_opens = guard.pending_opens.saturating_sub(1);
        guard.active_sockets += 1;
        guard.total_opened += 1;
    }

    // Invoke `on_open` outside all locks.
    let open_res = invoke_listener_fallible(&inner, || {
        slot.listener
            .on_open(slot.socket_id.clone(), slot.generation, path_kind)
    });

    // Clear `in_flight` and check if a concurrent `finish_socket_once` deferred `on_close`.
    let deferred_close = leave_callback_and_take_deferred(&slot);
    if let Some(close_ev) = deferred_close {
        let close_code = close_ev.code;
        let close_reason = close_ev.reason.clone();
        // Deliver terminal `on_close` synchronously BEFORE awaiting the best-effort close frame
        // flush so runtime shutdown cancelling the pending send can never drop `on_close`.
        let _ = invoke_listener_fallible(&inner, || slot.listener.on_close(close_ev));
        let (mut sink, _stream) = ws.split();
        let _ = send_inner_ws_message(
            &mut sink,
            WsMessage::Close(Some(CloseFrame {
                code: CloseCode::from(close_code),
                reason: close_reason.into(),
            })),
            CLOSE_FLUSH_TIMEOUT,
        )
        .await;
        return;
    }

    if let Err(err_msg) = open_res {
        let (mut sink, _stream) = ws.split();
        let _ = send_inner_ws_message(
            &mut sink,
            WsMessage::Close(Some(CloseFrame {
                code: CloseCode::Error,
                reason: "listener failure".into(),
            })),
            CLOSE_FLUSH_TIMEOUT,
        )
        .await;
        finish_socket_once(
            &inner,
            &slot,
            1011,
            "listener failure".into(),
            false,
            None,
            Some(err_msg),
        );
        return;
    }

    // A socket on a relay other than the node's primary is watched until it ends (the watch drops with this
    // task); a move closes it 4000 so the app dials again and lands on the primary.
    let _failback: Option<FailbackWatch> = match (&winning_relay, &primary_relay) {
        (Some(used), Some(primary)) => inner.failback.watch(
            &tokio::runtime::Handle::current(),
            &dial_opts_node_id,
            primary,
            used,
            redial_on_move(&slot),
        ),
        _ => None,
    };

    let (mut ws_sink, mut ws_stream) = ws.split();
    let outbound = Arc::clone(&slot.outbound);
    let (close_tx, mut close_rx) = watch::channel(false);

    // Writer loop: drains BoundedOutboundQueue with DEFAULT_WRITE_TIMEOUT (15s).
    let writer_task = async move {
        loop {
            let Some(frame) = outbound.pop().await else {
                return (close_code::NORMAL, String::new(), true, None);
            };
            match frame {
                OutboundWsFrame::Text(t) => {
                    if let Err(e) = send_inner_ws_message(
                        &mut ws_sink,
                        WsMessage::Text(t.into()),
                        DEFAULT_WRITE_TIMEOUT,
                    )
                    .await
                    {
                        let _ = close_tx.send(true);
                        let msg = redact_error_message(&e.to_string());
                        return (close_code::ABNORMAL, msg.clone(), false, Some(msg));
                    }
                }
                OutboundWsFrame::Binary(b) => {
                    if let Err(e) = send_inner_ws_message(
                        &mut ws_sink,
                        WsMessage::Binary(b.into()),
                        DEFAULT_WRITE_TIMEOUT,
                    )
                    .await
                    {
                        let _ = close_tx.send(true);
                        let msg = redact_error_message(&e.to_string());
                        return (close_code::ABNORMAL, msg.clone(), false, Some(msg));
                    }
                }
                OutboundWsFrame::Close { code, reason } => {
                    let frame = CloseFrame {
                        code: CloseCode::from(code),
                        reason: reason.clone().into(),
                    };
                    let _ = send_inner_ws_message(
                        &mut ws_sink,
                        WsMessage::Close(Some(frame)),
                        CLOSE_FLUSH_TIMEOUT,
                    )
                    .await;
                    let _ = close_tx.send(true);
                    return (code, reason, code == close_code::NORMAL, None);
                }
            }
        }
    };

    // Reader loop: observes per-socket binary grants synchronously before reading the next frame.
    // Level-triggered cancellation + strict terminal gate guarantee zero lost wakeups and zero
    // frames delivered after `on_close`.
    let inner_r = Arc::clone(&inner);
    let slot_r = Arc::clone(&slot);
    let mut reader_cancel_rx = slot.cancel_rx.clone();
    let reader_task = async move {
        loop {
            let next = tokio::select! {
                biased;
                _ = wait_watch_true(&mut reader_cancel_rx) => return None,
                _ = wait_watch_true(&mut close_rx) => return None,
                msg = ws_stream.next() => msg,
            };
            let Some(item) = next else {
                return Some((close_code::NORMAL, String::new(), true, None));
            };
            let msg = match item {
                Ok(m) => m,
                Err(e) => {
                    let msg = redact_error_message(&e.to_string());
                    return Some((close_code::ABNORMAL, msg.clone(), false, Some(msg)));
                }
            };
            match msg {
                WsMessage::Text(text_utf8) => {
                    let text = text_utf8.to_string();
                    inner_r.total_text_frames_in.fetch_add(1, Ordering::Relaxed);
                    // Apply any `transport_negotiated` grant synchronously BEFORE reading the next frame.
                    {
                        let mut neg = slot_r.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                        neg.observe_text_grant(&text);
                    }
                    match deliver_frame_with_gate(&inner_r, &slot_r, || {
                        slot_r.listener.on_text_frame(
                            slot_r.socket_id.clone(),
                            slot_r.generation,
                            text,
                        )
                    }) {
                        FrameDelivery::Delivered => {}
                        FrameDelivery::Closed => return None,
                        FrameDelivery::ListenerFailed(err_msg) => {
                            let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                code: 1011,
                                reason: "listener failure".into(),
                            });
                            return Some((1011, "listener failure".into(), false, Some(err_msg)));
                        }
                    }
                }
                WsMessage::Binary(bin) => {
                    let data = bin.to_vec();
                    inner_r
                        .total_binary_frames_in
                        .fetch_add(1, Ordering::Relaxed);
                    let default_proc = PassThroughBinaryProcessor;
                    let proc_ref: &dyn InboundBinaryProcessor =
                        inner_r.binary_processor.as_deref().unwrap_or(&default_proc);
                    let (outcome, ack_frame) = {
                        let mut neg = slot_r.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                        neg.decode_inbound_binary(
                            &slot_r.socket_id,
                            slot_r.is_speech,
                            &data,
                            proc_ref,
                        )
                    };
                    if let Some(ack_bytes) = ack_frame
                        && let Err(e) = slot_r.outbound.try_push(OutboundWsFrame::Binary(ack_bytes))
                    {
                        let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                            code: 1011,
                            reason: "s2 ack queue full".into(),
                        });
                        return Some((
                            1011,
                            "s2 ack queue full".into(),
                            false,
                            Some(redact_error_message(&e.to_string())),
                        ));
                    }
                    match outcome {
                        InboundBinaryOutcome::DecodedText(text) => {
                            match deliver_frame_with_gate(&inner_r, &slot_r, || {
                                slot_r.listener.on_text_frame(
                                    slot_r.socket_id.clone(),
                                    slot_r.generation,
                                    text,
                                )
                            }) {
                                FrameDelivery::Delivered => {}
                                FrameDelivery::Closed => return None,
                                FrameDelivery::ListenerFailed(err_msg) => {
                                    let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                        code: 1011,
                                        reason: "listener failure".into(),
                                    });
                                    return Some((
                                        1011,
                                        "listener failure".into(),
                                        false,
                                        Some(err_msg),
                                    ));
                                }
                            }
                        }
                        InboundBinaryOutcome::PassThroughBinary(bytes) => {
                            match deliver_frame_with_gate(&inner_r, &slot_r, || {
                                slot_r.listener.on_binary_frame(
                                    slot_r.socket_id.clone(),
                                    slot_r.generation,
                                    bytes,
                                )
                            }) {
                                FrameDelivery::Delivered => {}
                                FrameDelivery::Closed => return None,
                                FrameDelivery::ListenerFailed(err_msg) => {
                                    let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                        code: 1011,
                                        reason: "listener failure".into(),
                                    });
                                    return Some((
                                        1011,
                                        "listener failure".into(),
                                        false,
                                        Some(err_msg),
                                    ));
                                }
                            }
                        }
                        InboundBinaryOutcome::Reject { close_code, reason } => {
                            let _ = slot_r.outbound.try_push(OutboundWsFrame::Close {
                                code: close_code,
                                reason: reason.clone(),
                            });
                            return Some((close_code, reason.clone(), false, Some(reason)));
                        }
                    }
                }
                WsMessage::Close(frame) => {
                    let (code, reason) = match frame {
                        Some(f) => (u16::from(f.code), f.reason.to_string()),
                        None => (close_code::NORMAL, String::new()),
                    };
                    let clean = code == close_code::NORMAL;
                    return Some((code, reason, clean, None));
                }
                WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
            }
        }
    };

    tokio::pin!(writer_task);
    let mut redial_rx = slot.redial_rx.clone();
    let (code, reason, clean, error) = tokio::select! {
        // A failback move claimed the socket: its Close(4000) is queued ahead of everything; give the writer a
        // bounded moment to send it (it may be stuck in a write) and end with 4000 whatever the reader sees.
        () = wait_watch_true(&mut redial_rx) => {
            let _ = tokio::time::timeout(CLOSE_FLUSH_TIMEOUT, &mut writer_task).await;
            (REDIAL_CLOSE_CODE, REDIAL_REASON.to_owned(), false, None)
        }
        r = reader_task => {
            // Drain any terminal Close frame (e.g. 1003 or 1011) queued by reader_task so the
            // peer receives the protocol/listener error close frame before the socket drops.
            slot.outbound.close_now();
            let _ = tokio::time::timeout(CLOSE_FLUSH_TIMEOUT, &mut writer_task).await;
            match r {
                Some(res) => res,
                None => (close_code::NORMAL, String::new(), true, None),
            }
        }
        w = &mut writer_task => w,
    };

    // If outer link closed with a Pen-specific close code (e.g. 4400/4408) while inner WS saw
    // EOF/1006, surface the outer close code cleanly.
    let final_code = if code == close_code::ABNORMAL {
        if let Ok(Some(outer_code)) = outer_close_rx.try_recv() {
            outer_code
        } else {
            code
        }
    } else {
        code
    };

    finish_socket_once(&inner, &slot, final_code, reason, clean, None, error);
}

/// The failback move of one socket: claim its terminal outcome with Close(4000) unless it already ended or is
/// closing for another reason (an earlier close wins), then wake its lifecycle task. The slot is held weakly, so a
/// later socket reusing the id is never touched.
fn redial_on_move(slot: &Arc<SocketSlot>) -> MoveFn {
    let weak = Arc::downgrade(slot);
    Box::new(move || {
        let Some(slot) = weak.upgrade() else {
            return false;
        };
        {
            // Claim under the terminal lock: a finish that already swapped closed wins (no move); a finish that
            // swaps it after this check reads the claim and reports 4000. A Close already queued (an app close)
            // makes the push fail, so an earlier close wins too.
            let mut terminal = slot.terminal.lock().unwrap_or_else(|e| e.into_inner());
            if terminal.is_some() || slot.closed.load(Ordering::Acquire) {
                return false;
            }
            if slot
                .outbound
                .try_push(OutboundWsFrame::Close {
                    code: REDIAL_CLOSE_CODE,
                    reason: REDIAL_REASON.into(),
                })
                .is_err()
            {
                return false;
            }
            *terminal = Some((REDIAL_CLOSE_CODE, REDIAL_REASON.into()));
        }
        let _ = slot.redial_tx.send(true);
        true
    })
}

/// Close codes a relay session ends with that answer for the node or the relay (never sent on a direct path, whose
/// closes the transport reads as 1006).
fn is_relay_answer(code: u16) -> bool {
    matches!(
        code,
        close_code::CAPS | close_code::OFFLINE | close_code::OVER_CAP | close_code::REPLACED
    )
}

fn relay_answer_error(code: u16) -> PenClientError {
    match code {
        close_code::OFFLINE => PenClientError::Offline,
        close_code::OVER_CAP => PenClientError::OverCap,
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

/// The open's cancel flag as an owned reading for the dial's socket writers (true while the open runs).
fn slot_live(slot: &Arc<SocketSlot>) -> goat2_mobile_transport::svc::tunnel_v2::WriteGate {
    let canceled = Arc::clone(&slot.canceled_flag);
    Arc::new(move || !canceled.load(Ordering::Acquire))
}

fn map_client_error(err: &PenClientError) -> (u16, Option<String>, String) {
    match err {
        PenClientError::Refused {
            code,
            authenticated_reason,
            ..
        } => {
            let msg = match authenticated_reason.as_deref() {
                Some(r) => format!("refused ({code}): {r}"),
                None => format!("refused ({code})"),
            };
            (*code, authenticated_reason.clone(), msg)
        }
        // Never forward untrusted relay close reason text into `reason`/`error`.
        PenClientError::Closed {
            code: close_code::CAPS,
            ..
        } => (close_code::CAPS, None, BUSY_MESSAGE.into()),
        PenClientError::Closed { code, .. } => (*code, None, format!("closed ({code})")),
        PenClientError::OverCap => (close_code::OVER_CAP, None, "over cap (4430)".into()),
        PenClientError::Offline => (close_code::OFFLINE, None, "node offline (4404)".into()),
        PenClientError::RelayAuth(_) => (
            close_code::RELAY_AUTH,
            None,
            "relay auth refused (4403)".into(),
        ),
        PenClientError::Timeout => (close_code::TIMEOUT, None, "pen open timed out".into()),
        PenClientError::Canceled => (close_code::NORMAL, None, "canceled".into()),
        other => (
            other.close_code().unwrap_or(close_code::ABNORMAL),
            None,
            redact_error_message(&other.to_string()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_routes_are_read_as_go_reads_the_request_path() {
        for (path, speech) in [
            ("/ws/speech/abc", true),
            ("/ws/speech/live/v2/s1?ticket=x", true),
            ("/ws/%73peech/abc", true),
            ("/ws/speech", false),
            ("/ws?/ws/speech/x", false),
            ("/ws#/ws/speech/x", false),
            ("/ws/speech%2", false),
            ("/ws/other", false),
        ] {
            assert_eq!(is_speech_route(path), speech, "{path}");
        }
    }

    #[test]
    fn z1_frames_decode_only_under_their_grant() {
        use crate::zstd_bridge::{ClientWsZstdMode, encode_z1_envelope};
        let text =
            r#"{"type":"x","payload":"hello hello hello hello hello hello hello hello hello"}"#;
        let frame = encode_z1_envelope(text, ClientWsZstdMode::Dict).unwrap();
        assert_eq!(
            Z1Processor.process("s", ZstdGrantMode::Dict, &frame),
            InboundBinaryOutcome::DecodedText(text.into())
        );
        // A dictionary frame on a socket granted raw only is the host's 1003 (checked before the payload).
        let mut dict = frame.clone();
        dict[2] = crate::zstd_bridge::Z1_TAG_ZSTD_DICT;
        let refused = Z1Processor.process("s", ZstdGrantMode::Raw, &dict);
        assert!(
            matches!(
                refused,
                InboundBinaryOutcome::Reject {
                    close_code: 1003,
                    ..
                }
            ),
            "{refused:?}"
        );
        let mut bad = frame.clone();
        bad[3] = 0xff;
        assert!(matches!(
            Z1Processor.process("s", ZstdGrantMode::Dict, &bad),
            InboundBinaryOutcome::Reject {
                close_code: 1002,
                ..
            }
        ));
    }

    #[test]
    fn poisoned_transport_rejects_new_work_but_can_shutdown() {
        let manager = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = manager.inner.state.lock().expect("manager lock");
            panic!("poison the manager");
        }));
        assert!(matches!(
            manager.inner.ensure_runtime_handle(),
            Err(PenTransportError::Poisoned)
        ));
        assert!(matches!(
            manager.send_text("missing".into(), "test".into()),
            Err(PenTransportError::Poisoned)
        ));
        manager.shutdown();
        assert!(manager.stats().shutdown);
    }

    /// Records the close events of one slot.
    struct Closes(Mutex<Vec<(u16, String)>>);

    impl PenSocketListener for Closes {
        fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
            Ok(())
        }
        fn on_text_frame(&self, _: String, _: u64, _: String) -> Result<(), PenListenerError> {
            Ok(())
        }
        fn on_binary_frame(&self, _: String, _: u64, _: Vec<u8>) -> Result<(), PenListenerError> {
            Ok(())
        }
        fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
            self.0.lock().unwrap().push((event.code, event.reason));
            Ok(())
        }
    }

    fn active_slot(inner: &Arc<ManagerInner>, id: &str) -> (Arc<SocketSlot>, Arc<Closes>) {
        let closes = Arc::new(Closes(Mutex::new(Vec::new())));
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (redial_tx, redial_rx) = watch::channel(false);
        let slot = Arc::new(SocketSlot {
            socket_id: id.into(),
            generation: 1,
            is_speech: false,
            listener: Arc::clone(&closes) as Arc<dyn PenSocketListener>,
            phase: Mutex::new(SlotPhase::Active),
            path_kind: Mutex::new(PenPathKind::Relay),
            callback_gate: Mutex::new(CallbackOrderGate::default()),
            closed: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            canceled_flag: Arc::new(AtomicBool::new(false)),
            cancel_tx,
            cancel_rx,
            outbound: Arc::new(BoundedOutboundQueue::new()),
            negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
            relay: Mutex::new(None),
            redial_tx,
            redial_rx,
            terminal: Mutex::new(None),
        });
        let mut st = inner.state.lock().unwrap();
        st.slots.insert(id.into(), Arc::clone(&slot));
        st.active_sockets += 1;
        (slot, closes)
    }

    fn inner() -> Arc<ManagerInner> {
        Arc::new(ManagerInner::build(
            PenTransportConfig::default(),
            None,
            None,
        ))
    }

    #[test]
    fn a_failback_move_wins_over_every_later_finish() {
        let inner = inner();
        for (code, reason) in [
            (1000u16, "app close"),
            (1001, "transport shutdown"),
            (1006, "reader saw EOF"),
        ] {
            let (slot, closes) = active_slot(&inner, "m");
            assert!(redial_on_move(&slot)(), "the move takes a live socket");
            finish_socket_once(&inner, &slot, code, reason.into(), true, None, None);
            assert_eq!(
                *closes.0.lock().unwrap(),
                vec![(REDIAL_CLOSE_CODE, REDIAL_REASON.to_owned())],
                "a {reason} after the move reports the move"
            );
        }
    }

    #[test]
    fn an_earlier_end_or_close_wins_over_a_failback_move() {
        let inner = inner();
        // The socket already finished.
        let (slot, closes) = active_slot(&inner, "a");
        finish_socket_once(&inner, &slot, 1000, "app close".into(), true, None, None);
        assert!(
            !redial_on_move(&slot)(),
            "a finished socket refuses the move"
        );
        assert_eq!(
            *closes.0.lock().unwrap(),
            vec![(1000, "app close".to_owned())]
        );
        // The app's close is queued, the writer has not sent it yet.
        let (slot, closes) = active_slot(&inner, "b");
        slot.outbound
            .try_push(OutboundWsFrame::Close {
                code: 1000,
                reason: "bye".into(),
            })
            .unwrap();
        assert!(
            !redial_on_move(&slot)(),
            "a closing socket refuses the move"
        );
        finish_socket_once(&inner, &slot, 1000, "bye".into(), true, None, None);
        assert_eq!(*closes.0.lock().unwrap(), vec![(1000, "bye".to_owned())]);
        // A socket id reused by a new socket is never touched by the old socket's move.
        let (old, _) = active_slot(&inner, "c");
        let mv = redial_on_move(&old);
        finish_socket_once(&inner, &old, 1000, String::new(), true, None, None);
        drop(old);
        let (fresh, fresh_closes) = active_slot(&inner, "c");
        assert!(!mv(), "the old socket's move found no socket");
        assert!(fresh.terminal.lock().unwrap().is_none());
        assert!(fresh_closes.0.lock().unwrap().is_empty());
    }

    #[test]
    fn open_socket_honors_configured_cap_above_16_for_20_machine_fleet() {
        // Hold accepted TCP sockets open without responding so all 24 opens stay pending
        // simultaneously (proving the old hardcoded 16-socket ceiling is removed).
        let listener_sock = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener_sock.local_addr().expect("local addr");
        let stop_accept = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop_accept);
        let accept_thread = std::thread::spawn(move || {
            let mut held = Vec::new();
            let _ = listener_sock.set_nonblocking(true);
            while !stop_flag.load(Ordering::Acquire) {
                if let Ok((stream, _)) = listener_sock.accept() {
                    held.push(stream);
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            drop(held);
        });

        let mgr = PenTransportManager::new(PenTransportConfig {
            channel: PenChannel::Release,
            pq_mode: PenPqMode::Prefer,
            enforce_socket_cap: true,
            max_active_sockets: 32,
            max_pending_opens: 32,
            allow_loopback_direct: true,
            enforce_relay_allowlist: false,
            direct_hints_path: None,
        })
        .expect("manager with 32 socket cap");

        let keys = pen_new_identity().expect("keys");
        let remote = pen_new_identity().expect("remote");
        for i in 0..24 {
            let listener = Arc::new(Closes(Mutex::new(Vec::new())));
            let opts = PenOpenOptions {
                socket_id: format!("fleet-sock-{i}"),
                generation: 1,
                node_id: remote.node_id.clone(),
                remote_noise_pub_b64: remote.noise_pub_b64.clone(),
                local_noise_key_b64: keys.noise_key_b64.clone(),
                local_sign_key_b64: keys.sign_key_b64.clone(),
                relays: vec![format!("http://{addr}")],
                fallback_relays: Vec::new(),
                direct: Vec::new(),
                service: "goat2".into(),
                ws_path: "/ws".into(),
                timeout_ms: 10_000,
            };
            mgr.open_socket(opts, listener)
                .unwrap_or_else(|e| panic!("socket #{i} should succeed under 32 cap: {e:?}"));
        }
        let st = mgr.stats();
        assert_eq!(
            st.pending_opens, 24,
            "all 24 fleet sockets must be open/pending simultaneously"
        );
        mgr.shutdown();
        stop_accept.store(true, Ordering::Release);
        let _ = accept_thread.join();
    }

    #[test]
    fn default_pen_transport_caps_support_64_machines_without_cap_exceeded() {
        let cfg = default_pen_transport_config();
        assert_eq!(cfg.direct_hints_path, None);
        assert!(
            cfg.max_active_sockets >= 64 && cfg.max_active_sockets <= MAX_CONFIG_SOCKETS,
            "default max_active_sockets ({}) must be in 64..={MAX_CONFIG_SOCKETS}",
            cfg.max_active_sockets
        );
        assert!(
            cfg.max_pending_opens >= 64 && cfg.max_pending_opens <= MAX_CONFIG_SOCKETS,
            "default max_pending_opens ({}) must be in 64..={MAX_CONFIG_SOCKETS}",
            cfg.max_pending_opens
        );

        // Bounds and direct_hints_path validation negatives.
        for bad in [
            PenTransportConfig {
                max_active_sockets: 0,
                ..default_pen_transport_config()
            },
            PenTransportConfig {
                max_active_sockets: MAX_CONFIG_SOCKETS + 1,
                ..default_pen_transport_config()
            },
            PenTransportConfig {
                max_pending_opens: 0,
                ..default_pen_transport_config()
            },
            PenTransportConfig {
                max_pending_opens: MAX_CONFIG_SOCKETS + 1,
                ..default_pen_transport_config()
            },
            PenTransportConfig {
                direct_hints_path: Some("   ".into()),
                ..default_pen_transport_config()
            },
        ] {
            assert!(
                matches!(
                    PenTransportManager::new(bad),
                    Err(PenTransportError::InvalidArgument { .. })
                ),
                "out-of-bounds caps and empty direct_hints_path must be rejected"
            );
        }

        let listener_sock = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener_sock.local_addr().expect("local addr");
        let stop_accept = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop_accept);
        let accept_thread = std::thread::spawn(move || {
            let mut held = Vec::new();
            while !stop_flag.load(Ordering::Acquire) {
                match listener_sock.accept() {
                    Ok((stream, _)) => held.push(stream),
                    Err(_) => break,
                }
            }
            drop(held);
        });

        let mut test_cfg = default_pen_transport_config();
        test_cfg.allow_loopback_direct = true;
        test_cfg.enforce_relay_allowlist = false;
        let mgr = PenTransportManager::new(test_cfg).expect("manager with default caps");

        let keys = pen_new_identity().expect("keys");
        let remote = pen_new_identity().expect("remote");
        for i in 0..24 {
            let listener = Arc::new(Closes(Mutex::new(Vec::new())));
            let opts = PenOpenOptions {
                socket_id: format!("default-fleet-sock-{i}"),
                generation: 1,
                node_id: remote.node_id.clone(),
                remote_noise_pub_b64: remote.noise_pub_b64.clone(),
                local_noise_key_b64: keys.noise_key_b64.clone(),
                local_sign_key_b64: keys.sign_key_b64.clone(),
                relays: vec![format!("http://{addr}")],
                fallback_relays: Vec::new(),
                direct: Vec::new(),
                service: "goat2".into(),
                ws_path: "/ws".into(),
                timeout_ms: 10_000,
            };
            mgr.open_socket(opts, listener)
                .unwrap_or_else(|e| panic!("socket #{i} should succeed under default caps: {e:?}"));
        }
        let st = mgr.stats();
        assert_eq!(
            st.pending_opens, 24,
            "all 24 fleet sockets must stay open/pending simultaneously under default caps"
        );
        mgr.shutdown();
        stop_accept.store(true, Ordering::Release);
        let _ = std::net::TcpStream::connect(addr);
        let _ = accept_thread.join();
    }

    #[test]
    fn debug_and_listener_errors_redact_private_keys_and_secrets() {
        let keys = pen_new_identity().expect("keys");
        let keys_dbg = format!("{keys:?}");
        assert!(
            !keys_dbg.contains(&keys.noise_key_b64),
            "PenIdentityKeys Debug leaked noise_key_b64: {keys_dbg}"
        );
        assert!(
            !keys_dbg.contains(&keys.sign_key_b64),
            "PenIdentityKeys Debug leaked sign_key_b64: {keys_dbg}"
        );

        let opts = PenOpenOptions {
            socket_id: "s1".into(),
            generation: 1,
            node_id: keys.node_id.clone(),
            remote_noise_pub_b64: keys.noise_pub_b64.clone(),
            local_noise_key_b64: keys.noise_key_b64.clone(),
            local_sign_key_b64: keys.sign_key_b64.clone(),
            relays: vec!["https://relay.example/?token=RELAY_SECRET_999".into()],
            fallback_relays: Vec::new(),
            direct: Vec::new(),
            service: "goat2".into(),
            ws_path: "/ws?ticket=TICKET_SECRET_888".into(),
            timeout_ms: 1_000,
        };
        let opts_dbg = format!("{opts:?}");
        assert!(
            !opts_dbg.contains(&keys.noise_key_b64),
            "PenOpenOptions Debug leaked local_noise_key_b64: {opts_dbg}"
        );
        assert!(
            !opts_dbg.contains(&keys.sign_key_b64),
            "PenOpenOptions Debug leaked local_sign_key_b64: {opts_dbg}"
        );
        assert!(
            !opts_dbg.contains("TICKET_SECRET_888"),
            "PenOpenOptions Debug leaked ws_path query ticket: {opts_dbg}"
        );

        let unexpected = PenListenerError::from(uniffi::UnexpectedUniFFICallbackError::new(
            "foreign crash Bearer SECRET_JWT_123 pair_code=654321",
        ));
        assert!(!unexpected.to_string().contains("SECRET_JWT_123"));
        assert!(!unexpected.to_string().contains("654321"));

        let listener_err = crate::listener::ListenerError::from(
            uniffi::UnexpectedUniFFICallbackError::new("foreign crash goat_at_SECRET_ACCESS_777"),
        );
        assert!(
            !listener_err
                .to_string()
                .contains("goat_at_SECRET_ACCESS_777")
        );

        let samples = [
            (
                "dial failed https://alice:SUPERPASS@relay.example/ws?ticket=TICKET99&code=PAIR123",
                &["SUPERPASS", "TICKET99", "PAIR123"][..],
            ),
            (
                "Authorization: Bearer SECRET_BEARER_TOKEN_42; pair_code=654321 pairCode=998877",
                &["SECRET_BEARER_TOKEN_42", "654321", "998877"][..],
            ),
            (
                "failed with goat_at_LIVE_ACCESS_111 goat_rt_LIVE_REFRESH_222 and eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.SIG_SECRET_XYZ",
                &["LIVE_ACCESS_111", "LIVE_REFRESH_222", "SIG_SECRET_XYZ"][..],
            ),
            (
                "DPoP PROOF_SECRET_555 noiseKey=NOISE_KEY_SECRET_666 invite_secret=INVITE_777",
                &["PROOF_SECRET_555", "NOISE_KEY_SECRET_666", "INVITE_777"][..],
            ),
            ("Authorization: Bearer\tTAB_SECRET_1", &["TAB_SECRET_1"][..]),
            (
                "Cookie: a=1; session=SECOND_COOKIE_SECRET_2\nnext=ok",
                &["SECOND_COOKIE_SECRET_2"][..],
            ),
            (
                "login failed password=\"my secret pass 3\" reason=bad",
                &["my secret pass 3", "pass 3"][..],
            ),
            (
                "bad jwt eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.JWT_DOT_SECRET_4.",
                &["JWT_DOT_SECRET_4"][..],
            ),
            (
                "bad key noise_key_b64=NOISE_B64_SECRET_5 sign_key_b64=SIGN_B64_SECRET_6",
                &["NOISE_B64_SECRET_5", "SIGN_B64_SECRET_6"][..],
            ),
            (
                "Cookie: a=\"1\"; b=\"QUOTED_COOKIE_SECRET_7\"\r\nnext=ok",
                &["QUOTED_COOKIE_SECRET_7"][..],
            ),
            (
                "Set-Cookie: sid=\"SET_COOKIE_SECRET_8\"; Path=/; HttpOnly",
                &["SET_COOKIE_SECRET_8"][..],
            ),
            (
                "err localSignKeyB64=LSK_SECRET_9 local-noise-key-b64=LNK_SECRET_10 X-Api-Key: API_KEY_SECRET_11",
                &["LSK_SECRET_9", "LNK_SECRET_10", "API_KEY_SECRET_11"][..],
            ),
        ];
        for (raw, secrets) in samples {
            let redacted = redact_error_message(raw);
            for secret in secrets {
                assert!(
                    !redacted.contains(secret),
                    "redact_error_message leaked {secret:?} in {redacted:?}"
                );
            }
        }
        assert_eq!(
            redact_error_message("connection reset by peer (closed 4404)"),
            "connection reset by peer (closed 4404)"
        );
    }

    #[test]
    fn pre_canceled_watch_wakes_immediately_and_terminal_gate_blocks_post_close_frames() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        // 1. Pre-cancelled watch channel wakes immediately without lost wakeup.
        let (tx, mut rx) = watch::channel(false);
        let _ = tx.send(true);
        rt.block_on(async {
            tokio::time::timeout(Duration::from_millis(100), wait_watch_true(&mut rx))
                .await
                .expect("pre-canceled watch must wake immediately without lost wakeup");
        });

        // 2. Strict terminal gate: once on_close has run, NO text or binary frame can fire.
        let mgr_inner = inner();
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        struct OrderedListener {
            events: Arc<Mutex<Vec<String>>>,
            on_text_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        }
        impl PenSocketListener for OrderedListener {
            fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
                self.events.lock().unwrap().push("open".into());
                Ok(())
            }
            fn on_text_frame(
                &self,
                _: String,
                _: u64,
                text: String,
            ) -> Result<(), PenListenerError> {
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("text-start:{text}"));
                if let Some(hook) = self.on_text_hook.lock().unwrap().take() {
                    hook();
                }
                self.events.lock().unwrap().push(format!("text-end:{text}"));
                Ok(())
            }
            fn on_binary_frame(
                &self,
                _: String,
                _: u64,
                _: Vec<u8>,
            ) -> Result<(), PenListenerError> {
                self.events.lock().unwrap().push("binary".into());
                Ok(())
            }
            fn on_close(&self, _: PenCloseEvent) -> Result<(), PenListenerError> {
                self.events.lock().unwrap().push("close".into());
                Ok(())
            }
        }

        let listener = Arc::new(OrderedListener {
            events: Arc::clone(&events),
            on_text_hook: Mutex::new(None),
        });
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (redial_tx, redial_rx) = watch::channel(false);
        let slot = Arc::new(SocketSlot {
            socket_id: "gate-test".into(),
            generation: 1,
            is_speech: false,
            listener: Arc::clone(&listener) as Arc<dyn PenSocketListener>,
            phase: Mutex::new(SlotPhase::Active),
            path_kind: Mutex::new(PenPathKind::Direct),
            callback_gate: Mutex::new(CallbackOrderGate::default()),
            closed: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            canceled_flag: Arc::new(AtomicBool::new(false)),
            cancel_tx,
            cancel_rx,
            outbound: Arc::new(BoundedOutboundQueue::new()),
            negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
            relay: Mutex::new(None),
            redial_tx,
            redial_rx,
            terminal: Mutex::new(None),
        });
        {
            let mut st = mgr_inner.state.lock().unwrap();
            st.slots.insert("gate-test".into(), Arc::clone(&slot));
            st.active_sockets += 1;
        }

        // Hook fires `finish_socket_once` mid-`on_text_frame` (simulating concurrent cancel/close):
        // `on_close` MUST be deferred until `on_text_frame` returns!
        let inner_hook = Arc::clone(&mgr_inner);
        let slot_hook = Arc::clone(&slot);
        *listener.on_text_hook.lock().unwrap() = Some(Box::new(move || {
            finish_socket_once(
                &inner_hook,
                &slot_hook,
                1000,
                "mid-frame close".into(),
                true,
                None,
                None,
            );
        }));

        let first = deliver_frame_with_gate(&mgr_inner, &slot, || {
            slot.listener
                .on_text_frame("gate-test".into(), 1, "hello".into())
        });
        assert!(matches!(first, FrameDelivery::Closed));

        // Any subsequent text or binary frame attempt after close MUST be dropped without calling listener.
        let post_text = deliver_frame_with_gate(&mgr_inner, &slot, || {
            slot.listener
                .on_text_frame("gate-test".into(), 1, "after-close".into())
        });
        let post_bin = deliver_frame_with_gate(&mgr_inner, &slot, || {
            slot.listener
                .on_binary_frame("gate-test".into(), 1, vec![1, 2, 3])
        });
        assert!(matches!(post_text, FrameDelivery::Closed));
        assert!(matches!(post_bin, FrameDelivery::Closed));

        assert_eq!(
            *events.lock().unwrap(),
            vec!["text-start:hello", "text-end:hello", "close"],
            "on_close must run strictly after in-flight frame and zero frames may fire after on_close"
        );
    }
}
