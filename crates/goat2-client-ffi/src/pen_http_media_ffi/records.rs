//! Public UniFFI records, failure mapping, and one-shot completion slot for `PenHttpMedia`.

use crate::error::redact_error_message;
use crate::{PenChannel, PenPqMode};
use goat2_mobile_transport::pen::wire::{close_code, compiled_relays};
use goat2_mobile_transport::svc::Cancel;
use goat2_mobile_transport::svc::http_pool::PoolError;
use goat2_mobile_transport::svc::media_proxy::MediaProxyError;
use goat2_mobile_transport::svc::owner_gen::{OwnerError, OwnerFence};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenHttpMediaConfig {
    pub channel: PenChannel,
    pub pq_mode: PenPqMode,
    /// Tests only: allow loopback direct candidates. `false` in the app.
    pub allow_loopback_direct: bool,
    /// The app keeps the channel's compiled relay allowlist.
    pub enforce_relay_allowlist: bool,
}

/// The app's configuration for `channel`.
#[uniffi::export]
pub fn default_pen_http_media_config(channel: PenChannel) -> PenHttpMediaConfig {
    PenHttpMediaConfig {
        channel,
        pq_mode: PenPqMode::Prefer,
        allow_loopback_direct: false,
        enforce_relay_allowlist: true,
    }
}

/// The checked-in relay list of `channel` (`pen/internal/relays`), so a Rust request needs no Go call to learn it.
#[uniffi::export]
pub fn pen_http_compiled_relays(channel: PenChannel) -> Vec<String> {
    std::panic::catch_unwind(|| compiled_relays(channel.into())).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PenHttpFailureKind {
    Invalid,
    Retired,
    OwnerBusy,
    Canceled,
    Timeout,
    Dial,
    Http,
    TooLarge,
    Io,
    Resume,
    /// A Rust fault (a caught panic, a runtime that would not start): the group's fatal outcome.
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenHttpFailure {
    pub kind: PenHttpFailureKind,
    /// The promise rejection code: `ERR_PEN_REFUSED` (4401) and `ERR_PEN_OVER_CAP` (4430) as Go's module, else
    /// `ERR_PEN_HTTP_<KIND>`.
    pub code: String,
    pub close_code: Option<u16>,
    pub message: String,
}

impl PenHttpFailure {
    pub(super) fn new(
        kind: PenHttpFailureKind,
        close: Option<u16>,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        let (code, message) = match close {
            Some(close_code::NOT_ADMITTED) => (
                "ERR_PEN_REFUSED".to_owned(),
                format!("ERR_PEN_REFUSED: {message}"),
            ),
            Some(close_code::OVER_CAP) => (
                "ERR_PEN_OVER_CAP".to_owned(),
                format!("ERR_PEN_OVER_CAP: {message}"),
            ),
            _ => (format!("ERR_PEN_HTTP_{}", kind_code(kind)), message),
        };
        Self {
            kind,
            code,
            close_code: close,
            message,
        }
    }
}

fn kind_code(kind: PenHttpFailureKind) -> &'static str {
    match kind {
        PenHttpFailureKind::Invalid => "INVALID",
        PenHttpFailureKind::Retired => "RETIRED",
        PenHttpFailureKind::OwnerBusy => "OWNER_BUSY",
        PenHttpFailureKind::Canceled => "CANCELED",
        PenHttpFailureKind::Timeout => "TIMEOUT",
        PenHttpFailureKind::Dial => "DIAL",
        PenHttpFailureKind::Http => "HTTP",
        PenHttpFailureKind::TooLarge => "TOO_LARGE",
        PenHttpFailureKind::Io => "IO",
        PenHttpFailureKind::Resume => "RESUME",
        PenHttpFailureKind::Internal => "INTERNAL",
    }
}

pub(super) fn invalid(message: impl Into<String>) -> PenHttpFailure {
    PenHttpFailure::new(PenHttpFailureKind::Invalid, None, message)
}

pub(super) fn stopped() -> PenHttpFailure {
    PenHttpFailure::new(
        PenHttpFailureKind::Canceled,
        None,
        "the HTTP service stopped",
    )
}

pub(super) fn internal(message: &str) -> PenHttpFailure {
    PenHttpFailure::new(PenHttpFailureKind::Internal, None, message)
}

pub(super) fn from_pool(e: PoolError) -> PenHttpFailure {
    use PenHttpFailureKind as K;
    let message = redact_error_message(&e.to_string());
    match e {
        PoolError::Retired => PenHttpFailure::new(K::Retired, None, message),
        PoolError::OwnerBusy => PenHttpFailure::new(K::OwnerBusy, None, message),
        PoolError::Canceled => PenHttpFailure::new(K::Canceled, None, message),
        PoolError::Timeout => PenHttpFailure::new(K::Timeout, None, message),
        PoolError::Dial { code, .. } => PenHttpFailure::new(K::Dial, code, message),
        PoolError::Http(_) => PenHttpFailure::new(K::Http, None, message),
        // Header names and values can be quoted in these: keep only the first clause.
        PoolError::Invalid(inner) => {
            PenHttpFailure::new(K::Invalid, None, format!("svc: {}", redacted(&inner)))
        }
        PoolError::TooLarge(_) => PenHttpFailure::new(K::TooLarge, None, message),
        PoolError::Io(_) => PenHttpFailure::new(K::Io, None, message),
        PoolError::Resume(_) => PenHttpFailure::new(K::Resume, None, message),
    }
}

pub(super) fn from_owner(e: OwnerError) -> PenHttpFailure {
    from_pool(e.into())
}

/// The text of a refusal up to the first quote, colon or brace: the category, never a header name or value.
fn redacted(message: &str) -> &str {
    message
        .split(['"', ':', '{', '`'])
        .next()
        .unwrap_or_default()
        .trim()
}

/// A request that failed after its owner was retired, or after it was cancelled, failed for that reason (a body cut by a
/// sweep or a cancel surfaces from hyper as an HTTP error).
pub(super) fn ended(e: PoolError, owner: Option<&OwnerFence>, cancel: &Cancel) -> PenHttpFailure {
    if owner.is_some_and(|f| !f.is_current()) {
        return from_pool(PoolError::Retired);
    }
    if cancel.is_canceled() {
        return from_pool(PoolError::Canceled);
    }
    from_pool(e)
}

pub(super) fn from_proxy(e: MediaProxyError) -> PenHttpFailure {
    let message = e.to_string();
    match e {
        MediaProxyError::Closed => PenHttpFailure::new(PenHttpFailureKind::Canceled, None, message),
        MediaProxyError::Retired => PenHttpFailure::new(PenHttpFailureKind::Retired, None, message),
        MediaProxyError::Invalid(_) => invalid(message),
        MediaProxyError::Random => internal(&message),
    }
}

/// Where a request's result goes. Called once; see the module invariants.
#[uniffi::export(foreign)]
pub trait PenHttpCompletion: Send + Sync {
    /// `{status, headers, contentType, bytesWritten}` (fetch), `{status, headers, contentType, body}` (upload) or
    /// `{url}` (media route).
    fn on_success(&self, result_json: String);
    fn on_failure(&self, failure: PenHttpFailure);
}

/// The terminal slot of one request's completion.
pub(super) struct Once {
    slot: Mutex<Option<Arc<dyn PenHttpCompletion>>>,
    callback_faults: Arc<AtomicU64>,
}

impl Once {
    pub(super) fn new(c: Arc<dyn PenHttpCompletion>, callback_faults: Arc<AtomicU64>) -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(Some(c)),
            callback_faults,
        })
    }

    pub(super) fn deliver(&self, result: Result<String, PenHttpFailure>) {
        // Taken under the lock, called outside it.
        let Some(c) = lock(&self.slot).take() else {
            return;
        };
        let call = std::panic::catch_unwind(AssertUnwindSafe(|| match result {
            Ok(json) => c.on_success(json),
            Err(f) => c.on_failure(f),
        }));
        if call.is_err() {
            self.callback_faults.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Once {
    fn drop(&mut self) {
        // Nothing when already delivered.
        self.deliver(Err(stopped()));
    }
}
