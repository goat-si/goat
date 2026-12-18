//! Phone/Desktop/Browser live stream session state, fail-closed privacy curtain, operator control lease,
//! telemetry, and coordinate-clamped input validation (`M1-H2`).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-core/src/domains/live_view/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi*`.

mod control;
mod store;
mod types;
mod validation;

#[cfg(test)]
mod tests;

pub use store::LiveViewStore;
pub use types::{
    ControlLease, ControlLeaseHolder, LiveViewAccessMode, LiveViewChange, LiveViewChangeBatch,
    LiveViewDomainError, LiveViewFrameTelemetryInput, LiveViewInputAction, LiveViewPointerButton,
    LiveViewSession, LiveViewSessionStatus, LiveViewTargetKind, LiveViewTelemetry,
    PrivacyCurtainReason, PrivacyCurtainState, ValidatedLiveViewInput,
};
pub use validation::{
    MAX_LIVE_VIEW_DIMENSION, MAX_LIVE_VIEW_SCROLL_DELTA, MAX_LIVE_VIEW_SWIPE_DURATION_MS,
    MAX_LIVE_VIEW_TEXT_CHARS, MIN_LIVE_VIEW_SWIPE_DURATION_MS,
};
