//! GOAT 2 mobile FFI facade (Part 12 P12-8): `goat2-client-core` for Swift and Kotlin through UniFFI 0.33.
//!
//! The phone's native feed calls the reducer directly, so `text_append` deltas never cross into JavaScript:
//! [ClientCoreEngine] holds one `ClientCore` behind a lock, applies host frames in bounded batches
//! (`ingest_batch`), wakes a [ChangeListener] once per drain cycle, hands out bounded change batches
//! (`drain_changes`) and snapshot pages (`snapshot_window`), and emits a coalesced transport heartbeat so the
//! JavaScript wire's silence watchdog and the socket governor keep counting the socket as alive.
//!
//! This crate is the one Rust library the app links ("megazord"); later mobile Rust surfaces join it. Bindings:
//! `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh`.

uniffi::setup_scaffolding!("goat_client_core");

mod activity;
mod engine;
mod error;
mod listener;
mod records;
mod types;

pub use activity::{MonotonicClock, SystemClock};
pub use engine::ClientCoreEngine;
pub use error::ClientCoreError;
pub use listener::{ActivityListener, ChangeListener, ListenerError};
pub use records::{
    ChangeSignal, EngineConfig, EngineStats, IngestFrame, IngestReport, MAX_ACTIVITY_INTERVAL_MS,
    MAX_BUDGET_BYTES, MAX_INGEST_FRAMES, MAX_LISTENERS, ScopeWindow, SourceWindow,
    TransportActivity, WindowCursor, WindowEntry, WindowRequest,
};

/// The default limits (see [EngineConfig]).
#[uniffi::export]
pub fn default_engine_config() -> EngineConfig {
    EngineConfig::default()
}

/// Budget units each change or snapshot entry costs besides its text bytes.
#[uniffi::export]
pub fn change_overhead_bytes() -> u64 {
    goat2_client_core::CHANGE_OVERHEAD_BYTES
}
