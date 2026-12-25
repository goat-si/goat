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

/// The fingerprint a client sent is not the current one (409).
pub const GOOGLE_AI_TRANSFER_FINGERPRINT_STALE: &str = "google_ai_transfer_fingerprint_stale";
/// The provider sign-in may not receive Google Workspace data (403).
pub const GOOGLE_AI_TRANSFER_BLOCKED: &str = "google_ai_transfer_blocked";
/// No stored consent for this connector and fingerprint (403).
pub const GOOGLE_AI_TRANSFER_CONSENT_REQUIRED: &str = "google_ai_transfer_consent_required";
/// The host could not read or write what the check needs (503).
pub const GOOGLE_AI_TRANSFER_UNAVAILABLE: &str = "google_ai_transfer_unavailable";

/// Values of [GoogleAiTransferPolicyState::reason]. Clients pick their text from these, never from
/// the policy: a blocked Cursor account also carries free_gemini_blocked.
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
