//! The listeners Swift and Kotlin implement.

use crate::records::{ChangeSignal, TransportActivity};

/// A listener call failed. Swift and Kotlin may throw any error: UniFFI turns it into `Failed` instead of a Rust
/// panic, and the engine counts it and moves on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ListenerError {
    #[error("listener failed: {reason}")]
    Failed { reason: String },
}

const SAFE_LISTENER_FAILURE_REASON: &str = "foreign listener raised an unexpected exception";

impl From<uniffi::UnexpectedUniFFICallbackError> for ListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        // Never forward arbitrary foreign exception payloads into Rust/FFI error strings.
        Self::Failed {
            reason: SAFE_LISTENER_FAILURE_REASON.to_owned(),
        }
    }
}

// Both listeners: calls arrive on whatever thread ingested the frames, never while the engine holds a lock, so a
// listener may call any engine method from inside a call. Keep calls short and never block on the thread that calls
// the engine (no `DispatchQueue.main.sync`, no `runBlocking`): hop to your own queue or thread first. A call that
// throws or panics is caught, counted in `EngineStats::listener_failures` and skipped. A call already started can
// still arrive after `unsubscribe` returns. The engine holds listeners strongly: a listener that holds the engine
// must `unsubscribe` (or hold it weakly), or both leak.

/// The one consumer of the change queue (`ClientCoreEngine::subscribe`).
#[uniffi::export(foreign)]
pub trait ChangeListener: Send + Sync {
    /// Changes are queued: schedule `drain_changes` until `has_more` is false. Arrives once per drain cycle: the next
    /// one comes only after some `drain_changes` call (and right away on `subscribe` when changes are pending). Throw
    /// when the call will not lead to a drain (the listener is closing): the engine then re-arms the wake for the
    /// next change.
    fn on_changes_available(&self, signal: ChangeSignal) -> Result<(), ListenerError>;
}

/// A receiver of the coalesced transport heartbeat (`ClientCoreEngine::subscribe_activity`, see
/// `EngineConfig::activity_interval_ms`).
#[uniffi::export(foreign)]
pub trait ActivityListener: Send + Sync {
    fn on_transport_activity(&self, activity: TransportActivity) -> Result<(), ListenerError>;
}
