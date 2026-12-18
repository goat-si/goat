//! Deep-link and universal-link parser, security filter, and cold-start navigation buffer (`M1-G`).
//!
//! Pure deterministic core reusable by Web/WASM, iOS, and Android.
//!
//! Security invariants:
//! - Allows only `goat2://`, `goat2-native://`, `goat2-native-dev://`, and allowlisted HTTPS
//!   universal-link hosts (`app.trygoat.ai`, `trygoat.ai`, `app.goat.si`, `goat.si`).
//! - Blocks external QR/mesh-join/web-login approval Quishing links (`goat2-approve:*`,
//!   `<scheme>://approve*`, `<scheme>://mesh-join*`, `<scheme>://web-login*`, and equivalent
//!   universal-link paths) with [`BlockedLinkReason::ExternalApprovalForbidden`].
//! - Rejects dangerous schemes (`javascript:`, `data:`, `vbscript:`, `file:`, `blob:`, `about:`),
//!   CRLF/NUL/control characters (raw or percent-encoded), path traversal (`..`, `.`, `\`),
//!   userinfo, and non-default HTTPS ports.
//! - Buffers cold-start deep links and notification taps until the native UI signals
//!   [`ColdStartLinkBuffer::mark_ready`].

mod buffer;
mod parser;
mod routes;

#[cfg(test)]
mod tests;

pub use buffer::{ColdStartLinkBuffer, MAX_BUFFERED_LINKS};
pub use parser::{ALLOWED_UNIVERSAL_HOSTS, MAX_DEEP_LINK_URL_BYTES, parse_deep_link};
pub use routes::validate_target;

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Recognized GOAT 2 mobile URL schemes across production, preview, and dev builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLinkScheme {
    Goat2,
    Goat2Native,
    Goat2NativeDev,
    HttpsUniversal,
}

/// Security reason why an incoming external deep link must be rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedLinkReason {
    ExternalApprovalForbidden,
    UnsupportedScheme,
    MalformedTarget,
    DangerousScheme,
    UnsafeCharacters,
    PathTraversal,
    UntrustedHost,
}

/// Typed error surface for deep-link parsing and routing operations.
///
/// Error descriptions never echo raw query secrets (such as pairing invites or handoff tokens).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeepLinkError {
    #[error("deep link blocked ({reason:?}): {detail}")]
    Blocked {
        reason: BlockedLinkReason,
        detail: String,
    },
    #[error("malformed deep link URL: {reason}")]
    Malformed { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}

/// Validated in-app navigation target parsed from a deep link or notification tap.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeepLinkTarget {
    /// Open a specific thread conversation (optionally scrolled to a message).
    Thread {
        environment_id: String,
        thread_id: String,
        message_id: Option<String>,
    },
    /// Open GOAT Bot home or a specific bot task.
    Bot {
        environment_id: Option<String>,
        bot_id: Option<String>,
        task_id: Option<String>,
    },
    /// Open the inbox / decisions queue.
    Inbox {
        environment_id: Option<String>,
        filter: Option<String>,
    },
    /// Open the in-app machine pairing sheet (never auto-pairs without user confirmation).
    Pairing {
        invite_code: Option<String>,
        relay_hint: Option<String>,
    },
    /// Open an in-app agent decision/approval review screen (never auto-approves).
    Approval {
        environment_id: String,
        request_id: String,
        thread_id: Option<String>,
    },
    /// Open a pull request detail view.
    PullRequest {
        environment_id: String,
        repository: String,
        number: u64,
        host: Option<String>,
    },
    /// Open app settings or a specific validated settings section.
    Settings { section: Option<String> },
}

/// Parsed and validated deep link with its originating scheme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedDeepLink {
    pub scheme: AppLinkScheme,
    pub target: DeepLinkTarget,
}

/// Origin of a buffered cold-start navigation event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingNavigationSource {
    DeepLink,
    PushTap,
}

/// A validated navigation event buffered during cold start or dispatched immediately when warm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingNavigation {
    pub source: PendingNavigationSource,
    pub scheme: Option<AppLinkScheme>,
    pub target: DeepLinkTarget,
    pub received_at_ms: u64,
}

/// Outcome of submitting a link or push tap to [`ColdStartLinkBuffer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DispatchOutcome {
    /// UI is already ready; navigate immediately.
    Immediate { navigation: PendingNavigation },
    /// UI is not ready yet; navigation was stored in the cold-start buffer.
    Buffered { pending_count: u32 },
    /// Duplicate consecutive buffered navigation was coalesced.
    Deduplicated { pending_count: u32 },
}
