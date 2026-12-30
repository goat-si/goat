//! Deep-link and universal-link parser, security filter, and cold-start navigation buffer (`M1-G`).
//!
//! Pure deterministic core reusable by Web/WASM, iOS, and Android.
//!
//! Security invariants:
//! - Allows only the GOAT 2 app schemes ([`AppLinkScheme`]) and the exact HTTPS hosts in
//!   [`ALLOWED_UNIVERSAL_HOSTS`]. [`PEN_PAIRING_HOSTS`] open a Pen pairing link and nothing else.
//! - Blocks external QR/mesh-join/web-login approval Quishing links (`goat2-approve:*`,
//!   `<scheme>://approve*`, `<scheme>://mesh-join*`, `<scheme>://web-login*`, and equivalent
//!   universal-link paths) with [`BlockedLinkReason::ExternalApprovalForbidden`].
//! - Rejects dangerous schemes (`javascript:`, `data:`, `vbscript:`, `file:`, `blob:`, `about:`),
//!   CRLF/NUL/control characters (raw or percent-encoded), path traversal (`..`, `.`, `\`),
//!   userinfo, and non-default HTTPS ports.
//! - Keeps the `?prompt=` of a thread link beside its target, bounded and cleaned ([`DeepLinkPrompt`]).
//! - Buffers cold-start deep links and notification taps until the native UI signals
//!   [`ColdStartLinkBuffer::mark_ready`].

mod app_link;
mod approval_qr;
mod buffer;
mod parser;
mod prompt;
mod routes;

#[cfg(test)]
mod approval_qr_tests;
#[cfg(test)]
mod tests;

pub(crate) use app_link::APP_SCHEMES;
pub use app_link::{AppLink, read_app_link};
pub use approval_qr::{
    ApprovalQrScan, ApprovalQrTarget, ApprovalTranscriptError, MESH_JOIN_QR_MAX_PARSE_TTL_SEC,
    MeshJoinApproveV1, MeshJoinQrPayload, TEMP_WEB_ALLOWED_ORIGINS, TEMP_WEB_QR_MAX_PARSE_TTL_SEC,
    TEMP_WEB_SESSION_SCOPE, TempWebGrantV1, TempWebQrPayload, check_temp_web_origin,
    classify_approval_qr, is_blocked_approval_link, mesh_join_approve_v1_transcript,
    phone_bind_pair_v1_transcript, phone_bind_session_v1_transcript, temp_web_grant_v1_transcript,
};
pub use buffer::{ColdStartLinkBuffer, MAX_BUFFERED_LINKS};
pub use parser::{
    ALLOWED_UNIVERSAL_HOSTS, MAX_DEEP_LINK_URL_BYTES, PEN_PAIRING_HOSTS, is_https_pen_route,
    parse_deep_link,
};
pub use prompt::{
    DeepLinkPrompt, MAX_THREAD_LINK_PROMPT_UTF16, MAX_THREAD_PROMPT_LINK_URL_BYTES,
    RefusedPromptReason,
};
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
    Goat2Dev,
    Goat2Preview,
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
    /// The `?prompt=` of a [`DeepLinkTarget::Thread`] link. Always `None` for any other target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<DeepLinkPrompt>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<DeepLinkPrompt>,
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
