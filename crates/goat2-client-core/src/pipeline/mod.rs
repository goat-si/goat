//! Pure deterministic Rust-internal zero-ping-pong event pipeline (`M1-INT`).
//!
//! 100% WASM-pure (zero `tokio`, `uniffi`, `std::fs`, `SystemTime`, or OS threads):
//! - Classifies decoded inbound host frames against the active visible [`crate::ClientSurface`].
//! - Keeps all 100+ thread states synchronized inside Rust while suppressing offscreen text floods
//!   before they ever enter the FFI pull-drain queue.
//! - Coalesces redundant offscreen badge/summary updates and drains visible deltas strictly within
//!   the `64 KiB` byte budget (`DEFAULT_DRAIN_BATCH_BYTES`).

pub mod parser;
pub mod queue;
pub mod runtime;
pub mod types;
pub mod wire_map;

#[cfg(test)]
mod tests;

pub use parser::parse_pipeline_frame;
pub use queue::{
    MAX_COALESCED_DELTA_BYTES, MAX_PIPELINE_DRAIN_BYTES, MAX_PIPELINE_QUEUE_CHANGES,
    PipelineChangeQueue,
};
pub use runtime::NativeClientRuntime;
pub use types::{
    ParsedPipelineFrame, PipelineChange, PipelineChangeBatch, PipelineDecision, PipelineTelemetry,
    PipelineThreadMeta, StreamLifecycleAction, ThreadLifecycleEvent,
};
pub use wire_map::canonical_host_ws_method;
