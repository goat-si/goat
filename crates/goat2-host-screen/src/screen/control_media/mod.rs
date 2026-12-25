//! Dedicated zero-`/ws` binary control media streaming (`ControlMediaStreamHub`):
//! 17-byte binary frame envelope, 4-stage adaptive cadence with SHA-256 deduplication,
//! dual-queue backpressure with atomic slot clearing, subscriber-driven zero-idle capture,
//! and instant `4401` session revocation.

pub mod backpressure;
pub mod cadence;
mod credits;
#[cfg(test)]
mod credits_tests;
pub mod envelope;
pub mod hub;
#[cfg(test)]
mod tests;

pub use backpressure::{
    CONTROL_SIGNAL_QUEUE_CAP, ControlSignal, DualMediaQueue, OutboundMediaItem,
    encode_signal_envelope,
};
pub use cadence::{
    AdaptiveCadence, CadenceStage, DEEP_IDLE_THRESHOLD, DedupDecision, IDLE_THRESHOLD,
    WARM_THRESHOLD,
};
pub use envelope::{
    CONTROL_MEDIA_HEADER_BYTES, CONTROL_MEDIA_PROTOCOL_VERSION, ControlMediaCodec,
    ControlMediaFrameEnvelope, ControlMediaSurface, EnvelopeError, FLAG_DEDUP_REPEAT,
    FLAG_KEYFRAME, FLAG_PRIVATE_WIPE, FLAG_TAKEOVER_ACTIVE, MAX_BINARY_MEDIA_DIMENSION,
    MAX_BINARY_MEDIA_PAYLOAD_BYTES, MAX_CADENCE_STAGE, VALID_FLAGS_MASK,
};
pub use hub::{
    CONTROL_MEDIA_CLOSE_REVOKED, CapturedMediaSample, ControlMediaCaptureSource,
    ControlMediaSessionGuard, ControlMediaStreamHub, ControlMediaStreamKey,
    ControlMediaSubscription, shared_control_media_hub_for_data_dir,
};
