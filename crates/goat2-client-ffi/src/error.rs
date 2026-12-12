//! The one error every fallible engine call returns.

/// Why an engine call was refused. Swift and Kotlin see it as a thrown error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ClientCoreError {
    /// `ingest_batch` got more frames than `EngineConfig::max_ingest_frames`; split the batch.
    #[error("a batch of {frames} frames is over the limit of {max}")]
    BatchTooLarge { frames: u64, max: u64 },
    /// `subscribe` while a change listener is set: the queue has one drainer. Unsubscribe the old one first.
    #[error("a change listener is already subscribed")]
    ChangeListenerTaken,
    /// `subscribe_activity` with `EngineConfig::max_listeners` heartbeat listeners already held.
    #[error("{max} listeners are already subscribed")]
    TooManyListeners { max: u64 },
    /// `route_subscription` with `MAX_ROUTES` subscriptions already routed.
    #[error("{max} subscriptions are already routed")]
    TooManyRoutes { max: u64 },
    /// An `EngineConfig` value is out of range.
    #[error("invalid engine config: {reason}")]
    InvalidConfig { reason: String },
    /// A panic inside the engine left its state unknown. The engine refuses every later call: drop it, build a
    /// new one and resync the open scopes.
    #[error("the engine stopped after an internal panic; rebuild it and resync")]
    Poisoned,
}
