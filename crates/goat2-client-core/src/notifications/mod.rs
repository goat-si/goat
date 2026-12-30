//! Push token registration, `B-18` `safe_generic` privacy projection, deduplication, fatigue
//! policy, dismiss sync, Live Activity payloads, and notification tap routing (`M1-G`).
//!
//! Pure deterministic core reusable by Web/WASM, iOS, and Android.
//!
//! Security & privacy invariants:
//! - Push registrations are keyed strictly by `(device_id, bundle_id)` so production, native, and
//!   dev apps coexist side-by-side on the same physical device without overwriting each other.
//! - Under [`crate::preferences::NotificationPrivacyMode::SafeGeneric`] (the person hid the content) prompt text,
//!   code snippets, thread titles and secrets NEVER appear in lock-screen notification copy or Live Activity payloads.
//!   Secrets never appear in any mode.
//! - Local socket alerts and remote APNs/FCM pushes share one bounded event deduplication ring so
//!   each event alerts the user at most once.

mod privacy;
mod push_normalizer;
mod push_url;
mod registry;
pub mod replay_ledger;
mod router;
pub mod sealed_push;

#[cfg(test)]
mod tests;

pub use privacy::{
    MAX_PREVIEW_BODY_BYTES, MAX_PREVIEW_TITLE_BYTES, PreparedNotification, project_live_activity,
    project_notification, project_notification_prepared,
};
pub use registry::{
    MAX_BUNDLE_ID_BYTES, MAX_DEVICE_ID_BYTES, MAX_PUSH_REGISTRATIONS, MAX_PUSH_TOKEN_BYTES,
    PushRegistrationKey, PushRegistrationRecord, PushTokenRegistry, RegisterPushInput,
};
pub use router::{
    CanonicalPushRoute, DEFAULT_COALESCE_WINDOW_MS, MAX_HANDLED_TAPS, MAX_PUSH_PAYLOAD_BYTES,
    MAX_SEEN_EVENTS, NormalizedPushNotification, NotificationCoordinator, PushDetails,
    TapRouteOutcome, normalize_push_payload_json, normalize_push_payload_map,
};

use crate::contracts::CoreContractError;
use crate::preferences::NotificationPrivacyMode;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Mobile push delivery platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushPlatform {
    Apns,
    Fcm,
}

/// Action decision computed for an incoming notification, dismiss directive, or Live Activity update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationActionKind {
    Display,
    SuppressFatigue,
    DismissExisting,
    UpdateLiveActivity,
    Ignore,
}

/// Logical category of an incoming GOAT 2 notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationCategory {
    NeedsApproval,
    BotReply,
    TurnCompleted,
    TurnFailed,
    SystemAlert,
}

/// Origin transport that delivered a notification event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationSource {
    LocalSocket,
    RemotePush,
}

/// Raw incoming notification payload prior to privacy projection and deduplication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingNotification {
    pub event_id: String,
    pub source: NotificationSource,
    pub category: NotificationCategory,
    pub environment_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    pub raw_title: Option<String>,
    pub raw_subtitle: Option<String>,
    pub raw_body: Option<String>,
    pub badge_count: Option<u32>,
}

/// Lock-screen-safe projected notification ready for OS presentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedNotification {
    pub event_id: String,
    pub category: NotificationCategory,
    pub privacy_mode: NotificationPrivacyMode,
    pub title: String,
    pub subtitle: Option<String>,
    pub body: String,
    pub environment_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    pub badge_count: Option<u32>,
}

/// Detailed reason explaining a [`NotificationDecision`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationDecisionReason {
    DeliverNormal,
    UrgentApprovalExempt,
    DuplicateEvent,
    CoalesceWindow,
    StaleDismissSequence,
    DismissMatched,
    LiveActivityUpdated,
}

/// Result of evaluating an incoming notification through deduplication, fatigue, and privacy rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationDecision {
    pub action: NotificationActionKind,
    pub reason: NotificationDecisionReason,
    pub projected: Option<ProjectedNotification>,
}

/// Cross-device dismissal event (host WebSocket `NotificationDismissed` or silent push).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DismissDirective {
    pub event_id: String,
    pub environment_id: String,
    pub thread_id: String,
    pub request_id: Option<String>,
    pub sequence: u64,
    pub badge_count: Option<u32>,
}

/// Input payload for updating a lock-screen Live Activity / ongoing agent progress card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivityInput {
    pub active_count: u32,
    pub phase: String,
    pub raw_project_title: Option<String>,
    pub raw_thread_title: Option<String>,
    pub raw_status_detail: Option<String>,
}

/// Lock-screen-safe projected Live Activity payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedLiveActivity {
    pub privacy_mode: NotificationPrivacyMode,
    pub title: String,
    pub subtitle: String,
    pub active_count: u32,
    pub phase: String,
}

/// Metadata extracted when the user taps an OS notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationTap {
    pub notification_id: String,
    pub category: NotificationCategory,
    pub environment_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
}

/// Typed error surface for notification coordination operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotificationError {
    #[error("invalid notification payload: {reason}")]
    InvalidPayload { reason: String },
    #[error("push registration failed: {reason}")]
    RegistrationFailed { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
