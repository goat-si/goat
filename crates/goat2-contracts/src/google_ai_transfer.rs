//! Google Workspace AI-transfer policy: what a person sees and answers before Google Workspace
//! connector data may reach an AI provider. The host decides and enforces; clients only show it.
//!
//! Secret invariant: no key, token or email appears here. Account ids and fingerprints are digests.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// HTTP path that records or withdraws consent for one connector and fingerprint.
pub const GOOGLE_AI_TRANSFER_CONSENT_PATH: &str = "/api/connectors/google-ai-transfer/consent";
/// HTTP path that records or clears the paid-billing attestation of one exact Gemini API key.
pub const GOOGLE_AI_TRANSFER_PAID_KEY_PATH: &str =
    "/api/connectors/google-ai-transfer/paid-gemini-key";

/// HTTP path that lists the chats whose Google Workspace mark limits where they may be sent (GET).
pub const GOOGLE_WORKSPACE_MARKS_PATH: &str = "/api/connectors/google-workspace-marks";
/// HTTP path that looks through one marked chat again, and clears what the person asks to clear (POST).
pub const GOOGLE_WORKSPACE_MARK_REVIEW_PATH: &str = "/api/connectors/google-workspace-marks/review";

/// The fingerprint a client sent is not the current one (409).
pub const GOOGLE_AI_TRANSFER_FINGERPRINT_STALE: &str = "google_ai_transfer_fingerprint_stale";
/// The provider sign-in may not receive Google Workspace data (403).
pub const GOOGLE_AI_TRANSFER_BLOCKED: &str = "google_ai_transfer_blocked";
/// No stored consent for this connector and fingerprint (403).
pub const GOOGLE_AI_TRANSFER_CONSENT_REQUIRED: &str = "google_ai_transfer_consent_required";
/// A mark was not cleared: the chat really holds this data, or the person has not confirmed that
/// GOAT can no longer check it (409).
pub const GOOGLE_WORKSPACE_MARK_KEPT: &str = "google_workspace_mark_kept";
/// The host could not read or write what the check needs (503).
pub const GOOGLE_AI_TRANSFER_UNAVAILABLE: &str = "google_ai_transfer_unavailable";

/// Values of [GoogleAiTransferPolicyState::reason]. Clients pick their text from these, never from
/// the policy: a blocked Grok account also carries free_gemini_blocked.
pub mod google_ai_transfer_reason {
    pub const GEMINI_API_KEY_UNVERIFIED_BILLING: &str = "gemini_api_key_unverified_billing";
    pub const ANTIGRAVITY_PERSONAL_TELEMETRY_UNVERIFIED: &str =
        "antigravity_personal_telemetry_unverified";
    pub const GEMINI_KEY_NOT_RULED_OUT: &str = "gemini_key_not_ruled_out";
    pub const UNVERIFIED_PROVIDER_TRAINING_POLICY: &str = "unverified_provider_training_policy";
    pub const UNKNOWN_PROVIDER_OR_PLAN: &str = "unknown_provider_or_plan";
}

/// How the host treats one provider sign-in for Google Workspace data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoogleAiTransferPolicy {
    PersonalPlanConfirm,
    FreeGeminiBlocked,
    CommercialOrApiConfirm,
    LocalOnly,
}

/// The policy of one provider sign-in, as shown to a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAiTransferPolicyState {
    pub policy: GoogleAiTransferPolicy,
    /// Provider type, for example antigravity or codex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_id: Option<String>,
    /// Exact provider instance, or a reserved id for a voice or media key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_instance_id: Option<String>,
    /// Opaque digest of the account; never an email or a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    /// Normalised plan or sign-in kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_tier: Option<String>,
    /// Digest a consent or attestation is bound to. Absent when the sign-in cannot be identified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fingerprint: Option<String>,
    /// One of [google_ai_transfer_reason], when there is something to explain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// True when the host can read the exact Gemini key, so a person can attest it is paid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub can_attest_paid_gemini_key: Option<bool>,
    /// True when a paid attestation of the current key is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub paid_gemini_key_attested: Option<bool>,
}

/// Request body for [GOOGLE_AI_TRANSFER_CONSENT_PATH].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAiTransferConsentRequest {
    pub connector_id: String,
    pub fingerprint: String,
    pub consented: bool,
}

/// Request body for [GOOGLE_AI_TRANSFER_PAID_KEY_PATH].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAiTransferPaidKeyRequest {
    pub provider_instance_id: String,
    pub fingerprint: String,
    pub attested: bool,
}

/// One chat that is marked as holding Google Workspace data, where the mark limits it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleWorkspaceMark {
    pub thread_id: crate::ThreadId,
    pub title: String,
    pub connectors: Vec<String>,
}

/// Answer of [GOOGLE_WORKSPACE_MARKS_PATH].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleWorkspaceMarks {
    pub marks: Vec<GoogleWorkspaceMark>,
}

/// Where a fresh look through the history finds the data of one connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoogleWorkspaceMarkBasis {
    /// The chat used the connector itself, or GOAT noted the data as it came in.
    UsedHere,
    /// It came with a message, a result or the history of another chat.
    Received,
    /// Nothing brought it here. Every use GOAT finds happened after the last thing that arrived.
    NotFound,
    /// Nothing is left that shows it, and part of the history is gone, so GOAT cannot rule it out.
    Unproven,
}

/// What a fresh look says about one connector of the mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleWorkspaceMarkFinding {
    pub connector_id: String,
    pub basis: GoogleWorkspaceMarkBasis,
    /// The chat it came from, for `received`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_thread_id: Option<crate::ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_title: Option<String>,
}

/// Answer of [GOOGLE_WORKSPACE_MARK_REVIEW_PATH]: the mark as it is now, after any clearing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleWorkspaceMarkReview {
    pub thread_id: crate::ThreadId,
    pub findings: Vec<GoogleWorkspaceMarkFinding>,
}

/// Request body for [GOOGLE_WORKSPACE_MARK_REVIEW_PATH].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleWorkspaceMarkReviewRequest {
    pub thread_id: crate::ThreadId,
    /// Connectors to take off the mark. Absent only looks. One that was used here or received is
    /// refused, and then nothing is cleared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub clear: Vec<String>,
    /// The person says that the chat holds none of it, for connectors GOAT can no longer check.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub accept_unproven: bool,
}
