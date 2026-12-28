//! Direct host OAuth callback receiver (`SignInHandoffDriver`) with zero LLM secret exposure.
//!
//! Manages short-lived, single-use OAuth callback handoff sessions keyed by
//! `(flow_id, expected_state_hash, expected_origin, expected_path)` with a strict 2-minute TTL:
//! - Plaintext `expected_state` is never stored; only a domain-separated SHA-256 digest is kept
//!   and compared in constant time (fixed 32-byte XOR fold, zero length oracle).
//! - Incoming callback URLs are validated strictly: no control chars or whitespace, no userinfo
//!   (including bare `@`), no fragment, no dot-segment or encoded-slash/null path traversal, exact
//!   origin match, exact path match, single valid `state` matching in constant time, no `error=`
//!   parameter, and single non-empty `code`.
//! - Extracted OAuth `code` / canonical callback payload is held exclusively in `ZeroizingString`
//!   (bytes wiped on `Drop`, redacted `Debug`, parsed without placing query secrets into
//!   unzeroized `url::Url` buffers) and forwarded directly to a [`ProviderAuthRespondSink`]
//!   (`ClientFrame::ProviderAuthRespond` or `ClientFrame::ProviderAuthComplete`).
//! - Callers and LLM tool surfaces receive ONLY the closed, zero-secret [`HandoffOutcome`]
//!   receipt (`Accepted`, `Rejected { reason }`, `Expired`, `UnknownOutcome`), which contains zero
//!   `String` fields and cannot echo codes, tokens, states, or query strings in `Debug`, `Display`,
//!   JSON serialization, or error paths.
//! - Every HTTP callback response page (2xx, 4xx, 5xx) sets `Cache-Control: no-store`,
//!   `Pragma: no-cache`, `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff`,
//!   `X-Frame-Options: DENY`, and a zero-script CSP with static copy only.
//!
//! [`super::handoff_receiver`] arms it for a sign-in page that Aside opens for another machine.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, MachineRef, ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState,
    ProviderInstanceId, SignInCallbackUrl,
};
use goat2_host_secrets::ZeroizingString;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::api::{ErrorCode, SurfaceResult, WsHost};
use crate::core::{Host, WeakHost};

#[path = "handoff_driver_http.rs"]
mod http;
#[path = "handoff_driver_validate.rs"]
mod validate;

pub use http::LoopbackCallbackReceiver;
use validate::{
    build_delivery, ct_eq_32, hash_state, normalize_expected_origin, parse_incoming_callback,
    valid_expected_path, valid_flow_id, valid_state_value, validate_against_session,
};

/// Render a complete HTTP/1.1 callback response page for `outcome` with `Cache-Control: no-store`.
#[cfg(test)]
pub fn render_http_callback_response(outcome: HandoffOutcome) -> String {
    http::render_http_callback_response(outcome)
}

/// Strict lifetime of a single-use OAuth callback handoff session (2 minutes) in milliseconds.
pub const HANDOFF_SESSION_TTL_MS: u64 = 120_000;
/// Maximum simultaneously armed handoff sessions per driver instance (memory DoS cap).
pub const MAX_ACTIVE_SESSIONS: usize = 16;
/// Maximum consumed replay tombstones retained per driver instance.
const MAX_CONSUMED_TOMBSTONES: usize = 128;
/// Maximum expired flow markers retained per driver instance for accurate `Expired` reporting.
const MAX_EXPIRED_MARKERS: usize = 128;
/// Grace retention window for expired flow markers (2 minutes beyond expiry).
const EXPIRED_MARKER_GRACE_MS: u64 = 120_000;
/// Maximum failed validation attempts per armed session before disarming against local floods.
const MAX_FAILED_ATTEMPTS: u32 = 32;
/// Upper bound waiting for the `ProviderAuthRespond` / `ProviderAuthComplete` sink.
const SINK_DELIVERY_TIMEOUT: Duration = Duration::from_secs(30);

/// Monotonic millisecond clock function used for deterministic TTL enforcement and testing.
pub type MonotonicClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Default process-monotonic millisecond clock (immune to wall-clock / NTP adjustments).
pub fn default_monotonic_clock() -> MonotonicClock {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let epoch = *EPOCH.get_or_init(Instant::now);
    Arc::new(move || {
        let elapsed = epoch.elapsed().as_millis();
        u64::try_from(elapsed).unwrap_or(u64::MAX)
    })
}

/// Fixed, zero-secret reason why a callback handoff was rejected.
///
/// Intentionally holds NO `String` fields so secrets can never leak into `Debug`, `Display`, or JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffRejectReason {
    InvalidCallbackUrl,
    OriginMismatch,
    PathMismatch,
    MissingState,
    StateMismatch,
    MissingCode,
    OAuthError,
    Replayed,
    UnknownFlow,
    DisallowedRemoteCredential,
    SinkRejected,
    HostUnreachable,
}

impl fmt::Display for HandoffRejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::InvalidCallbackUrl => "callback URL is malformed or unsafe",
            Self::OriginMismatch => "callback origin does not match expected origin",
            Self::PathMismatch => "callback path does not match expected path",
            Self::MissingState => "callback state parameter is missing or duplicated",
            Self::StateMismatch => "callback state does not match active sign-in flow",
            Self::MissingCode => "callback authorization code is missing or duplicated",
            Self::OAuthError => "provider returned an OAuth error",
            Self::Replayed => "sign-in callback flow or state was already consumed",
            Self::UnknownFlow => "no active sign-in handoff session matches this flow",
            Self::DisallowedRemoteCredential => {
                "callback payload is not permitted over the remote credential boundary"
            }
            Self::SinkRejected => "provider auth responder rejected the callback",
            Self::HostUnreachable => "the machine of the sign-in could not be reached",
        };
        f.write_str(msg)
    }
}

/// Fixed, zero-secret receipt returned to callers and LLM tool surfaces.
///
/// Structurally carries ZERO `String` fields, codes, tokens, states, or URLs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum HandoffOutcome {
    Accepted,
    Rejected { reason: HandoffRejectReason },
    Expired,
    UnknownOutcome,
}

impl fmt::Display for HandoffOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Accepted => f.write_str("accepted"),
            Self::Rejected { reason } => write!(f, "rejected: {reason}"),
            Self::Expired => f.write_str("expired"),
            Self::UnknownOutcome => f.write_str("unknown_outcome"),
        }
    }
}

/// Closed, value-free error returned when registering a new handoff session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffRegisterError {
    InvalidFlowId,
    InvalidState,
    InvalidOrigin,
    InvalidPath,
    InvalidTarget,
    DuplicateFlow,
    ReplayedState,
    CapacityExceeded,
}

impl fmt::Display for HandoffRegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::InvalidFlowId => "flow_id is empty, too long, or contains invalid characters",
            Self::InvalidState => "expected state is empty, too long, or contains whitespace",
            Self::InvalidOrigin => "expected origin must be a valid http(s) origin without path",
            Self::InvalidPath => "expected path must be a normalized absolute path",
            Self::InvalidTarget => "delivery target metadata is invalid",
            Self::DuplicateFlow => "flow_id is already registered or recently consumed",
            Self::ReplayedState => "expected state is already armed or recently consumed",
            Self::CapacityExceeded => "maximum active sign-in handoff sessions reached",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for HandoffRegisterError {}

/// Value-free error returned by a [`ProviderAuthRespondSink`].
///
/// Contains NO arbitrary strings so upstream errors (such as URL-embedding transport errors) can
/// never leak callback codes or query strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SinkDeliveryError {
    /// Provider or host deterministically rejected the callback/code.
    Rejected,
    /// The other machine could not be reached, so nothing was sent.
    NotSent,
    /// Delivery timed out or the reply was lost after atomic single-use claim; never replay.
    Timeout,
    /// Indeterminate transport/host error after atomic single-use claim; never replay.
    Unknown,
}

impl fmt::Display for SinkDeliveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected => f.write_str("provider auth sink rejected delivery"),
            Self::NotSent => f.write_str("provider auth sink could not reach the other machine"),
            Self::Timeout => f.write_str("provider auth sink delivery timed out"),
            Self::Unknown => f.write_str("provider auth sink returned an indeterminate outcome"),
        }
    }
}

impl std::error::Error for SinkDeliveryError {}

/// How an extracted OAuth callback should be delivered to the host provider auth subsystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffDeliveryTarget {
    /// Forward the extracted authorization `code` directly to `ClientFrame::ProviderAuthRespond`
    /// (`ProviderAuthResponse::Credentials { field_name => code }`).
    CredentialCode {
        instance_id: ProviderInstanceId,
        interaction_id: String,
        field_name: String,
        machine: Option<MachineRef>,
    },
    /// Forward the validated canonical callback URL directly to
    /// `ClientFrame::ProviderAuthComplete`.
    CallbackUrl {
        instance_id: ProviderInstanceId,
        machine: Option<MachineRef>,
    },
}

impl HandoffDeliveryTarget {
    pub(super) fn is_valid(&self) -> bool {
        match self {
            Self::CredentialCode {
                instance_id,
                interaction_id,
                field_name,
                ..
            } => {
                !instance_id.as_str().trim().is_empty()
                    && !interaction_id.trim().is_empty()
                    && interaction_id.chars().count() <= 128
                    && !interaction_id.chars().any(char::is_whitespace)
                    && !field_name.trim().is_empty()
                    && field_name.chars().count() <= 64
                    && !field_name.chars().any(char::is_whitespace)
            }
            Self::CallbackUrl { instance_id, .. } => !instance_id.as_str().trim().is_empty(),
        }
    }

    pub(super) fn is_remote(&self) -> bool {
        match self {
            Self::CredentialCode { machine, .. } | Self::CallbackUrl { machine, .. } => {
                machine.is_some()
            }
        }
    }
}

/// Secret-bearing payload passed directly from [`SignInHandoffDriver`] to
/// [`ProviderAuthRespondSink`].
///
/// Backing secret bytes live strictly in [`ZeroizingString`] (wiped on `Drop`) and `Debug` is
/// manually redacted so secrets can never leak into logs or panic formatting.
pub enum HandoffCallbackPayload {
    CredentialCode {
        interaction_id: String,
        field_name: String,
        code: ZeroizingString,
    },
    CallbackUrl {
        callback_url: ZeroizingString,
    },
}

impl fmt::Debug for HandoffCallbackPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CredentialCode {
                interaction_id,
                field_name,
                ..
            } => f
                .debug_struct("CredentialCode")
                .field("interaction_id", interaction_id)
                .field("field_name", field_name)
                .field("code", &"<redacted>")
                .finish(),
            Self::CallbackUrl { .. } => f
                .debug_struct("CallbackUrl")
                .field("callback_url", &"<redacted>")
                .finish(),
        }
    }
}

/// Direct delivery envelope handed to [`ProviderAuthRespondSink`].
pub struct HandoffDelivery {
    pub instance_id: ProviderInstanceId,
    pub flow_id: String,
    pub client_request_id: String,
    pub machine: Option<MachineRef>,
    pub payload: HandoffCallbackPayload,
}

impl fmt::Debug for HandoffDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandoffDelivery")
            .field("instance_id", &self.instance_id)
            .field("flow_id", &self.flow_id)
            .field("client_request_id", &self.client_request_id)
            .field("machine", &self.machine)
            .field("payload", &self.payload)
            .finish()
    }
}

/// Direct host callback sink invoked by [`SignInHandoffDriver`] after strict validation and
/// atomic single-use session claim.
#[async_trait]
pub trait ProviderAuthRespondSink: Send + Sync {
    async fn deliver(&self, delivery: HandoffDelivery) -> Result<(), SinkDeliveryError>;
}

/// Production callback sink wiring [`SignInHandoffDriver`] directly into GOAT's local
/// (`WsHost::command`) or remote (`call_remote`) `ProviderAuthRespond` / `ProviderAuthComplete`.
/// It does not keep the host alive.
#[derive(Clone)]
pub struct HostProviderAuthSink {
    host: WeakHost,
}

impl HostProviderAuthSink {
    pub fn new(host: &Host) -> Self {
        Self {
            host: host.downgrade(),
        }
    }
}

pub(super) fn classify_error_code(code: ErrorCode) -> SinkDeliveryError {
    match code {
        ErrorCode::Timeout => SinkDeliveryError::Timeout,
        ErrorCode::InvalidRequest
        | ErrorCode::Unauthenticated
        | ErrorCode::PermissionDenied
        | ErrorCode::NotFound
        | ErrorCode::Conflict
        | ErrorCode::Expired
        | ErrorCode::Cancelled
        | ErrorCode::FailedPrecondition => SinkDeliveryError::Rejected,
        ErrorCode::Unavailable
        | ErrorCode::Internal
        | ErrorCode::ResourceExhausted
        | ErrorCode::UnknownOutcome => SinkDeliveryError::Unknown,
    }
}

fn classify_auth_state(state: &ProviderAuthState) -> Result<(), SinkDeliveryError> {
    if matches!(
        state.phase,
        ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    ) {
        Err(SinkDeliveryError::Rejected)
    } else {
        Ok(())
    }
}

#[async_trait]
impl ProviderAuthRespondSink for HostProviderAuthSink {
    async fn deliver(&self, delivery: HandoffDelivery) -> Result<(), SinkDeliveryError> {
        let Some(host) = self.host.upgrade() else {
            return Err(SinkDeliveryError::Rejected);
        };
        // An agent signs no account in behind the Vault fence, also when the fence came on after the page was opened.
        if super::refused_by_fence().is_some() {
            return Err(SinkDeliveryError::Rejected);
        }
        let HandoffDelivery {
            instance_id,
            flow_id,
            client_request_id,
            machine,
            payload,
        } = delivery;

        let frame = match payload {
            HandoffCallbackPayload::CredentialCode {
                interaction_id,
                field_name,
                code,
            } => {
                let mut values = BTreeMap::new();
                values.insert(field_name, code.into_inner_string());
                ClientFrame::ProviderAuthRespond {
                    req_id: "mcp-handoff".to_owned(),
                    client_request_id,
                    instance_id,
                    flow_id,
                    interaction_id,
                    response: ProviderAuthResponse::Credentials { values },
                    machine: None,
                }
            }
            HandoffCallbackPayload::CallbackUrl { callback_url } => {
                let parsed: SignInCallbackUrl = serde_json::from_value(serde_json::Value::String(
                    callback_url.into_inner_string(),
                ))
                .map_err(|_| SinkDeliveryError::Rejected)?;
                ClientFrame::ProviderAuthComplete {
                    req_id: "mcp-handoff".to_owned(),
                    client_request_id,
                    instance_id,
                    flow_id,
                    callback_url: parsed,
                    machine: None,
                }
            }
        };

        let fut = async {
            match machine {
                None => match WsHost::command(&host, frame).await {
                    Ok(value) => match value.auth_state {
                        Some(state) => classify_auth_state(&state),
                        None => Err(SinkDeliveryError::Unknown),
                    },
                    Err(err) => Err(classify_error_code(err.code)),
                },
                Some(remote) => {
                    match crate::control::remote_settings::call_remote(&host, &remote, frame).await
                    {
                        Ok((value, _)) => match value.get("authState").and_then(|v| {
                            serde_json::from_value::<ProviderAuthState>(v.clone()).ok()
                        }) {
                            Some(state) => classify_auth_state(&state),
                            None => Err(SinkDeliveryError::Unknown),
                        },
                        // call_remote gives a mutating request this reason only before it is sent.
                        Err(SurfaceResult::Error { error })
                            if error.reason == "peer_unreachable" =>
                        {
                            Err(SinkDeliveryError::NotSent)
                        }
                        Err(SurfaceResult::Error { error }) => Err(classify_error_code(error.code)),
                        Err(_) => Err(SinkDeliveryError::Unknown),
                    }
                }
            }
        };

        tokio::time::timeout(SINK_DELIVERY_TIMEOUT, fut)
            .await
            .map_err(|_| SinkDeliveryError::Timeout)?
    }
}

/// Public registration request for a short-lived OAuth callback handoff session.
///
/// `Debug` manually redacts `expected_state`.
#[derive(Clone)]
pub struct HandoffSessionSpec {
    pub flow_id: String,
    pub expected_state: ZeroizingString,
    /// The provider's page may add a short suffix to the state it was given (ChatGPT onboarding).
    pub allow_state_suffix: bool,
    pub expected_origin: String,
    pub expected_path: String,
    pub target: HandoffDeliveryTarget,
}

impl fmt::Debug for HandoffSessionSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandoffSessionSpec")
            .field("flow_id", &self.flow_id)
            .field("expected_state", &"<redacted>")
            .field("allow_state_suffix", &self.allow_state_suffix)
            .field("expected_origin", &self.expected_origin)
            .field("expected_path", &self.expected_path)
            .field("target", &self.target)
            .finish()
    }
}

/// Stored-state cancellation flag so a cancel occurring between `bind_loopback_receiver` and
/// `run_until_terminal` (or between accept iterations) is never lost.
pub(super) struct CancelFlag {
    cancelled: AtomicBool,
    notify: Notify,
}

impl CancelFlag {
    pub(super) fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(super) async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Internal session record keyed by `(flow_id, expected_state_hash, expected_origin, expected_path)`.
pub(super) struct ArmedSession {
    pub(super) flow_id: String,
    pub(super) expected_state_hash: [u8; 32],
    /// Bytes of the expected state when its page may add a suffix to it, else None.
    pub(super) suffixed_state_len: Option<usize>,
    pub(super) expected_origin: String,
    pub(super) expected_path: String,
    pub(super) target: HandoffDeliveryTarget,
    pub(super) expires_at_ms: u64,
    pub(super) failed_attempts: u32,
    pub(super) cancel: Arc<CancelFlag>,
}

impl fmt::Debug for ArmedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArmedSession")
            .field("flow_id", &self.flow_id)
            .field("expected_state_hash", &"<redacted>")
            .field("expected_origin", &self.expected_origin)
            .field("expected_path", &self.expected_path)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("failed_attempts", &self.failed_attempts)
            .finish()
    }
}

/// Replay tombstone retained for a full TTL window after an armed session is atomically claimed.
struct ConsumedTombstone {
    flow_id: String,
    expected_state_hash: [u8; 32],
    expires_at_ms: u64,
}

#[derive(Default)]
struct DriverState {
    armed: HashMap<String, ArmedSession>,
    consumed: VecDeque<ConsumedTombstone>,
    expired: HashMap<String, u64>,
}

/// Direct host OAuth callback handoff driver with zero LLM secret exposure.
pub struct SignInHandoffDriver {
    state: Mutex<DriverState>,
    sink: Arc<dyn ProviderAuthRespondSink>,
    clock: MonotonicClock,
    ttl_ms: u64,
}

impl fmt::Debug for SignInHandoffDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (armed_count, consumed_count) = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.armed.len(), state.consumed.len())
        };
        f.debug_struct("SignInHandoffDriver")
            .field("armed_sessions", &armed_count)
            .field("consumed_tombstones", &consumed_count)
            .field("ttl_ms", &self.ttl_ms)
            .finish()
    }
}

impl SignInHandoffDriver {
    /// Create a driver using the default 2-minute TTL and monotonic clock.
    pub fn new(sink: Arc<dyn ProviderAuthRespondSink>) -> Self {
        Self::with_clock(sink, default_monotonic_clock())
    }

    /// Create a driver with an injected monotonic millisecond clock (for deterministic tests).
    pub fn with_clock(sink: Arc<dyn ProviderAuthRespondSink>, clock: MonotonicClock) -> Self {
        Self {
            state: Mutex::new(DriverState::default()),
            sink,
            clock,
            ttl_ms: HANDOFF_SESSION_TTL_MS,
        }
    }

    pub(super) fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    /// Arm a short-lived, single-use OAuth callback handoff session with a strict 2-minute TTL.
    ///
    /// Plaintext `expected_state` is immediately hashed with a domain-separated SHA-256 digest
    /// and is never stored in memory.
    pub fn register_session(&self, spec: HandoffSessionSpec) -> Result<(), HandoffRegisterError> {
        let HandoffSessionSpec {
            flow_id,
            expected_state,
            allow_state_suffix,
            expected_origin,
            expected_path,
            target,
        } = spec;

        if !valid_flow_id(&flow_id) {
            return Err(HandoffRegisterError::InvalidFlowId);
        }
        if !valid_state_value(expected_state.as_str()) {
            return Err(HandoffRegisterError::InvalidState);
        }
        let canonical_origin = normalize_expected_origin(&expected_origin)
            .ok_or(HandoffRegisterError::InvalidOrigin)?;
        if !valid_expected_path(&expected_path) {
            return Err(HandoffRegisterError::InvalidPath);
        }
        if !target.is_valid() {
            return Err(HandoffRegisterError::InvalidTarget);
        }

        let expected_state_hash = hash_state(expected_state.as_str());
        let suffixed_state_len = allow_state_suffix.then_some(expected_state.as_str().len());
        drop(expected_state);

        let now_ms = (self.clock)();
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms);

        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        prune_state(&mut state, now_ms);

        if state.armed.contains_key(&flow_id) || state.consumed.iter().any(|t| t.flow_id == flow_id)
        {
            return Err(HandoffRegisterError::DuplicateFlow);
        }
        if has_state_hash_in_armed(&state.armed, &expected_state_hash)
            || has_state_hash_in_consumed(&state.consumed, &expected_state_hash)
        {
            return Err(HandoffRegisterError::ReplayedState);
        }
        if state.armed.len() >= MAX_ACTIVE_SESSIONS {
            return Err(HandoffRegisterError::CapacityExceeded);
        }

        state.expired.remove(&flow_id);
        state.armed.insert(
            flow_id.clone(),
            ArmedSession {
                flow_id,
                expected_state_hash,
                suffixed_state_len,
                expected_origin: canonical_origin,
                expected_path,
                target,
                expires_at_ms,
                failed_attempts: 0,
                cancel: Arc::new(CancelFlag::new()),
            },
        );

        Ok(())
    }

    /// Cancel an armed handoff session explicitly (e.g., on user cancel or sign-out) and wake
    /// any bound loopback HTTP receiver immediately.
    pub fn cancel_session(&self, flow_id: &str) -> bool {
        let now_ms = (self.clock)();
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            prune_state(&mut state, now_ms);
            state.armed.remove(flow_id)
        };
        if let Some(session) = removed {
            session.cancel.cancel();
            true
        } else {
            false
        }
    }

    /// Disarms `flow_id` when its receiver is over. A newer session of the same flow has another flag and stays.
    pub(super) fn disarm(&self, flow_id: &str, cancel: &Arc<CancelFlag>) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if (state.armed.get(flow_id)).is_some_and(|s| Arc::ptr_eq(&s.cancel, cancel)) {
            state.armed.remove(flow_id);
        }
    }

    /// Number of currently armed, unexpired sessions.
    #[cfg(test)]
    pub fn active_session_count(&self) -> usize {
        let now_ms = (self.clock)();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        prune_state(&mut state, now_ms);
        state.armed.len()
    }

    /// Whether the callback of `flow_id` arrived within the last 2 minutes.
    pub fn is_claimed(&self, flow_id: &str) -> bool {
        let now_ms = (self.clock)();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        prune_state(&mut state, now_ms);
        state.consumed.iter().any(|t| t.flow_id == flow_id)
    }

    /// Validate an incoming OAuth callback URL against the armed session for `flow_id`,
    /// atomically claim the single-use session, extract the callback code/payload directly into
    /// [`ZeroizingString`], and forward directly to the [`ProviderAuthRespondSink`].
    ///
    /// Returns ONLY a fixed zero-secret [`HandoffOutcome`].
    #[cfg(test)]
    pub async fn handle_callback(&self, flow_id: &str, raw_callback_url: &str) -> HandoffOutcome {
        match self.try_claim_callback(flow_id, raw_callback_url) {
            Ok(claimed) => self.deliver_claimed(claimed).await,
            Err(outcome) => outcome,
        }
    }

    /// Synchronous validation + atomic single-use claim phase.
    ///
    /// Separated from [`Self::deliver_claimed`] so [`LoopbackCallbackReceiver`] can stop accepting
    /// new connections and own the in-flight delivery task without ever aborting it on later
    /// requests, TTL expiry, or connection caps.
    pub(super) fn try_claim_callback(
        &self,
        flow_id: &str,
        raw_callback_url: &str,
    ) -> Result<HandoffDelivery, HandoffOutcome> {
        let now_ms = (self.clock)();

        // Pre-parse outside the state lock (never stores or logs raw_callback_url).
        let parsed = parse_incoming_callback(raw_callback_url);

        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        prune_state(&mut state, now_ms);

        // Check replay strictly for THIS flow_id first (prevents cross-flow DoS/probing
        // oracle where an attacker feeds a prior flow's state to an unrelated active flow).
        if state.consumed.iter().any(|t| t.flow_id == flow_id) {
            return Err(HandoffOutcome::Rejected {
                reason: HandoffRejectReason::Replayed,
            });
        }

        if let Some(session) = state.armed.get(flow_id)
            && now_ms >= session.expires_at_ms
        {
            let expired_at = session.expires_at_ms;
            if let Some(removed) = state.armed.remove(flow_id) {
                removed.cancel.cancel();
            }
            record_expired_marker(&mut state.expired, flow_id, expired_at);
            return Err(HandoffOutcome::Expired);
        }

        if !state.armed.contains_key(flow_id) {
            if state.expired.contains_key(flow_id) {
                return Err(HandoffOutcome::Expired);
            }
            return Err(HandoffOutcome::Rejected {
                reason: HandoffRejectReason::UnknownFlow,
            });
        }

        // Mismatches do NOT consume the session (preventing unauthenticated local DoS), up to
        // MAX_FAILED_ATTEMPTS.
        let parsed_cb = match parsed {
            Ok(cb) => cb,
            Err(reason) => {
                record_failed_attempt(&mut state.armed, flow_id);
                return Err(HandoffOutcome::Rejected { reason });
            }
        };

        let validation_err = {
            let Some(session) = state.armed.get(flow_id) else {
                return Err(HandoffOutcome::Rejected {
                    reason: HandoffRejectReason::UnknownFlow,
                });
            };
            validate_against_session(session, &parsed_cb)
        };

        if let Some(reason) = validation_err {
            record_failed_attempt(&mut state.armed, flow_id);
            return Err(HandoffOutcome::Rejected { reason });
        }

        // All checks succeeded: atomically claim single-use session and retain replay tombstone
        // for a full TTL window from consumption time.
        let Some(session) = state.armed.remove(flow_id) else {
            return Err(HandoffOutcome::Rejected {
                reason: HandoffRejectReason::UnknownFlow,
            });
        };
        push_consumed_tombstone(
            &mut state.consumed,
            ConsumedTombstone {
                flow_id: session.flow_id.clone(),
                expected_state_hash: session.expected_state_hash,
                expires_at_ms: now_ms.saturating_add(self.ttl_ms),
            },
        );
        Ok(build_delivery(session, parsed_cb))
    }

    /// Deliver an atomically claimed single-use callback to the sink, bounded ONLY by
    /// [`SINK_DELIVERY_TIMEOUT`]. Once claimed, the code is NEVER replayed or re-armed.
    pub(super) async fn deliver_claimed(&self, claimed: HandoffDelivery) -> HandoffOutcome {
        match tokio::time::timeout(SINK_DELIVERY_TIMEOUT, self.sink.deliver(claimed)).await {
            Ok(Ok(())) => HandoffOutcome::Accepted,
            Ok(Err(SinkDeliveryError::Rejected)) => HandoffOutcome::Rejected {
                reason: HandoffRejectReason::SinkRejected,
            },
            Ok(Err(SinkDeliveryError::NotSent)) => HandoffOutcome::Rejected {
                reason: HandoffRejectReason::HostUnreachable,
            },
            Ok(Err(SinkDeliveryError::Timeout | SinkDeliveryError::Unknown)) | Err(_) => {
                HandoffOutcome::UnknownOutcome
            }
        }
    }

    /// Bind a loopback-only HTTP callback receiver for an already-armed session.
    ///
    /// Refuses non-loopback IP addresses, port mismatches, and IP-literal mismatches fail-closed.
    pub fn bind_loopback_receiver(
        self: &Arc<Self>,
        flow_id: &str,
        bind_addr: SocketAddr,
    ) -> Result<LoopbackCallbackReceiver, HandoffRegisterError> {
        let (expected_origin, expires_at_ms, cancel) = {
            let now_ms = (self.clock)();
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            prune_state(&mut state, now_ms);
            let Some(session) = state.armed.get(flow_id) else {
                return Err(HandoffRegisterError::InvalidFlowId);
            };
            (
                session.expected_origin.clone(),
                session.expires_at_ms,
                Arc::clone(&session.cancel),
            )
        };
        http::bind_loopback_receiver(
            Arc::clone(self),
            flow_id,
            &expected_origin,
            expires_at_ms,
            cancel,
            bind_addr,
        )
    }
}

fn prune_state(state: &mut DriverState, now_ms: u64) {
    let expired_flows: Vec<(String, u64)> = state
        .armed
        .iter()
        .filter(|(_, s)| now_ms >= s.expires_at_ms)
        .map(|(id, s)| (id.clone(), s.expires_at_ms))
        .collect();
    for (id, expired_at) in expired_flows {
        if let Some(removed) = state.armed.remove(&id) {
            removed.cancel.cancel();
        }
        record_expired_marker(&mut state.expired, &id, expired_at);
    }
    state.consumed.retain(|t| now_ms < t.expires_at_ms);
    state
        .expired
        .retain(|_, expired_at| now_ms < expired_at.saturating_add(EXPIRED_MARKER_GRACE_MS));
}

fn record_expired_marker(expired: &mut HashMap<String, u64>, flow_id: &str, expired_at_ms: u64) {
    if expired.len() >= MAX_EXPIRED_MARKERS
        && !expired.contains_key(flow_id)
        && let Some(oldest_key) = expired
            .iter()
            .min_by_key(|(_, ts)| **ts)
            .map(|(k, _)| k.clone())
    {
        expired.remove(&oldest_key);
    }
    expired.insert(flow_id.to_owned(), expired_at_ms);
}

fn push_consumed_tombstone(
    consumed: &mut VecDeque<ConsumedTombstone>,
    tombstone: ConsumedTombstone,
) {
    while consumed.len() >= MAX_CONSUMED_TOMBSTONES {
        consumed.pop_front();
    }
    consumed.push_back(tombstone);
}

fn has_state_hash_in_armed(armed: &HashMap<String, ArmedSession>, state_hash: &[u8; 32]) -> bool {
    let mut matched = false;
    for session in armed.values() {
        matched |= ct_eq_32(&session.expected_state_hash, state_hash);
    }
    matched
}

fn has_state_hash_in_consumed(
    consumed: &VecDeque<ConsumedTombstone>,
    state_hash: &[u8; 32],
) -> bool {
    let mut matched = false;
    for tombstone in consumed {
        matched |= ct_eq_32(&tombstone.expected_state_hash, state_hash);
    }
    matched
}

fn record_failed_attempt(armed: &mut HashMap<String, ArmedSession>, flow_id: &str) {
    let disarm = if let Some(session) = armed.get_mut(flow_id) {
        session.failed_attempts = session.failed_attempts.saturating_add(1);
        session.failed_attempts >= MAX_FAILED_ATTEMPTS
    } else {
        false
    };
    if disarm && let Some(removed) = armed.remove(flow_id) {
        removed.cancel.cancel();
    }
}

#[cfg(test)]
#[path = "handoff_driver_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "handoff_driver_edge_tests.rs"]
mod edge_tests;
