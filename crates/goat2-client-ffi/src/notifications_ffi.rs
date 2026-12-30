//! UniFFI megazord facade for `M1-G` Notifications & Push Coordination.
//!
//! Disjoint lane ownership: `M1-G` owns `crates/goat2-client-ffi/src/notifications_ffi.rs` and
//! `crates/goat2-client-ffi/src/notifications_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Invariants:
//! - Strictly synchronous UniFFI exports (no async futures).
//! - Side-by-side-safe `(device_id, bundle_id)` push token registry.
//! - Lock-screen `safe_generic` (`B-18`) privacy projection for notifications & Live Activities.
//! - Panic-contained, lock-safe handle; zero `unwrap()` / `expect()` in production code.

mod handle;
mod types;

#[cfg(test)]
mod tests;

pub use goat2_client_core::notifications::NotificationError;

pub use handle::{
    NotificationCoordinatorHandle, normalize_push_payload_json, normalize_push_payload_map,
};
pub use types::{
    FfiCanonicalPushRoute, FfiDismissDirective, FfiIncomingNotification, FfiLiveActivityDecision,
    FfiLiveActivityInput, FfiNormalizedPushNotification, FfiNotificationActionKind,
    FfiNotificationCategory, FfiNotificationDecision, FfiNotificationDecisionReason,
    FfiNotificationError, FfiNotificationSource, FfiNotificationTap, FfiProjectedLiveActivity,
    FfiProjectedNotification, FfiPushDetails, FfiPushPlatform, FfiPushRegistrationKey,
    FfiPushRegistrationOutcome, FfiPushRegistrationRecord, FfiRegisterPushInput,
    FfiTapRouteOutcome,
};
