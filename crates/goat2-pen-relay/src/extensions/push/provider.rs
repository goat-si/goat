//! What the push service hands a provider and what it learns back (`push_provider.go`). The relay hands providers
//! a [`PushMessage`] that holds only generic alert copy and opaque identifiers: no chat text, bot names or approval
//! arguments ever reach an adapter, so none can reach Apple or Google.

use std::fmt;
use std::time::Duration;

use futures_util::future::BoxFuture;

use super::sealed::SealedEnvelope;

/// `PushKindBotReply`.
pub const PUSH_KIND_BOT_REPLY: &str = "bot_reply";
/// `PushKindNeedsYou`.
pub const PUSH_KIND_NEEDS_YOU: &str = "needs_you";
/// `PushKindTurnCompleted`.
pub const PUSH_KIND_TURN_COMPLETED: &str = "turn_completed";
/// `PushKindTurnFailed`.
pub const PUSH_KIND_TURN_FAILED: &str = "turn_failed";
/// `PushKindDismiss`: a silent badge sync after a thread's phone alerts went stale; no alert copy, never
/// coalesced; it needs a thread id and a badge hint.
pub const PUSH_KIND_DISMISS: &str = "dismiss";

/// `ValidPushKind`.
pub fn valid_push_kind(kind: &str) -> bool {
    matches!(
        kind,
        PUSH_KIND_BOT_REPLY
            | PUSH_KIND_NEEDS_YOU
            | PUSH_KIND_TURN_COMPLETED
            | PUSH_KIND_TURN_FAILED
            | PUSH_KIND_DISMISS
    )
}

/// Device platforms and gateway environments (`PushPlatformIOS`, `PushPlatformAndroid`, `PushEnvProduction`,
/// `PushEnvSandbox`; the phone uses the same strings).
pub const PUSH_PLATFORM_IOS: &str = "ios";
pub const PUSH_PLATFORM_ANDROID: &str = "android";
pub const PUSH_ENV_PRODUCTION: &str = "production";
pub const PUSH_ENV_SANDBOX: &str = "sandbox";

/// APNs' `apns-collapse-id` limit; FCM gets the same bound (`pushMaxCollapseID`).
pub const PUSH_MAX_COLLAPSE_ID: usize = 64;
/// [`PushMessage::badge`]'s range (`pushMaxBadge`).
pub const PUSH_MAX_BADGE: i64 = 1_000_000;
/// Bounds on the opaque event id and the fixed alert copy (`pushMaxEventID`, `pushMaxAlertText`).
pub const PUSH_MAX_EVENT_ID: usize = 256;
pub const PUSH_MAX_ALERT_TEXT: usize = 1024;

/// One generic doorbell notification (`PushMessage`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PushMessage {
    /// One of the `PUSH_KIND_*` kinds; adapters pick the Android channel from it.
    pub kind: String,
    /// The host's opaque random event id, copied into the data payload.
    pub event_id: String,
    /// The relay's fixed alert copy for the kind.
    pub title: String,
    pub body: String,
    /// The app icon badge count (0..=[`PUSH_MAX_BADGE`]), when set.
    pub badge: Option<i64>,
    /// How long the gateway may hold the notification for an offline device (> 0).
    pub ttl: Duration,
    /// When set, lets the OS replace an earlier notification with the same id.
    pub collapse_id: String,
    /// Opaque routing identifiers (never chat text or display names), so the phone can suppress foreground alerts
    /// for the active thread and deep-link on tap.
    pub thread_id: String,
    pub bot_id: String,
    pub environment_id: String,
    /// A sealed push: the adapters send this envelope and the neutral fallback copy, and nothing else of the message
    /// but its badge (clears only) and TTL.
    pub sealed: Option<SealedEnvelope>,
}

/// One registered device (`PushTarget`).
#[derive(Clone, PartialEq, Eq)]
pub struct PushTarget {
    /// [`PUSH_PLATFORM_IOS`] or [`PUSH_PLATFORM_ANDROID`].
    pub platform: String,
    /// [`PUSH_ENV_PRODUCTION`] or [`PUSH_ENV_SANDBOX`] (the APNs host; FCM ignores it).
    pub environment: String,
    /// The APNs device token or FCM registration token; never logged.
    pub token: String,
}

impl fmt::Debug for PushTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushTarget")
            .field("platform", &self.platform)
            .field("environment", &self.environment)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// What an adapter learned from the gateway (`PushOutcome`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    /// The gateway accepted the notification.
    Delivered,
    /// The gateway says the token is dead (APNs 410 or 400 `BadDeviceToken` / `Unregistered`, FCM 404 or
    /// `UNREGISTERED`); the relay prunes the registration.
    TokenGone,
    /// Any other failure (network, auth, 429, 5xx); the registration stays.
    Failed,
}

/// A provider's error. Its text never contains the device token, credentials or the payload.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PushProviderError(pub String);

/// Delivers to one platform (`PushProvider`). `send` must be safe for concurrent use; dropping its future
/// cancels the request (Go's `ctx`), and the service bounds it with its send timeout.
///
/// Go returns an outcome and an error together; here `Ok(Delivered)` and `Ok(TokenGone)` are the gateway's
/// answers (the token-gone text is dropped, as Go's service drops it, `push.go:979`), and every failure is `Err`
/// with its text, which the service counts as [`PushOutcome::Failed`]. Providers never return `Ok(Failed)`.
pub trait PushProvider: Send + Sync + 'static {
    fn send<'a>(
        &'a self,
        target: &'a PushTarget,
        message: &'a PushMessage,
    ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_match_go() {
        for k in [
            "bot_reply",
            "needs_you",
            "turn_completed",
            "turn_failed",
            "dismiss",
        ] {
            assert!(valid_push_kind(k), "{k}");
        }
        for k in ["", "BOT_REPLY", "reply", "dismiss "] {
            assert!(!valid_push_kind(k), "{k}");
        }
    }

    #[test]
    fn a_target_never_prints_its_token() {
        let t = PushTarget {
            platform: PUSH_PLATFORM_IOS.into(),
            environment: PUSH_ENV_SANDBOX.into(),
            token: "abcdef0123456789".into(),
        };
        let shown = format!("{t:?}");
        assert!(!shown.contains("abcdef0123456789"), "{shown}");
    }
}
