//! What the human approval gate (goat2-host-mcp human_approval_lease) needs from the rest of the host, and what it
//! answers. The types that travel are goat2-contracts human_approval.

use goat2_contracts::human_approval::{
    ApprovalDisplayField, ApprovalFormatError, ApprovalRequester, ApprovalRiskClass,
    MAX_APPROVAL_ID_CHARS, UvMethod, check_identifier,
};
use serde_json::Value;

/// The device id of the key for a person's click in the app of the machine that made the offer. The host makes that key
/// itself, keeps it in memory and signs only after it read the click in the thread's log (goat2-host-mcp-dispatch
/// mcp/control_plane/approval.rs). No enrolment may use this id.
pub const LOCAL_APP_DEVICE: &str = "local_app";

/// One enrolled approval key. Two reads are the same enrolment only when every field is equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApproverKey {
    pub public_key: [u8; 32],
    /// How the key store releases this key, as recorded when it was enrolled. None when that was never proven, and such
    /// a key approves nothing. The method a device claims in its answer never fills this in.
    pub uv_method: Option<UvMethod>,
    /// Node id or phone id of the device that holds the key, or [LOCAL_APP_DEVICE]. Must be a non-empty valid identifier.
    pub device_id: String,
    /// Changes when the device is paired again.
    pub enrollment: u64,
}

impl ApproverKey {
    /// True only when `device_id` is a non-empty, trimmed, control-free approval identifier.
    pub fn has_valid_device_id(&self) -> bool {
        !self.device_id.trim().is_empty()
            && check_identifier("deviceId", &self.device_id, MAX_APPROVAL_ID_CHARS).is_ok()
    }
}

/// The people's devices that may approve on this machine. Lists owner devices only, and drops a device as soon as it is
/// removed or loses that trust.
pub trait ApproverKeys: Send + Sync {
    fn approver_key(&self, key_id: &str) -> Option<ApproverKey>;
}

/// What this machine says about one call, worked out from the arguments it would run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionDescription {
    pub risk_class: ApprovalRiskClass,
    /// What a lease grant is limited to. It has to name everything in the arguments that matters to the person, because
    /// a grant covers every call with the same subject.
    pub subject: String,
    /// Holds no secret and no text the agent wrote about its own request.
    pub display_fields: Vec<ApprovalDisplayField>,
    pub sink_digest: Option<[u8; 32]>,
    /// Revision of the state the call changes. It never repeats for different states while the host runs.
    pub state_revision: u64,
}

/// The actions a person may approve on this machine. The caller of an action supplies none of this.
pub trait ApprovalPolicy: Send + Sync {
    /// None refuses the call: an action nobody described cannot be approved.
    fn describe(&self, action: &str, args: &Value) -> Option<ActionDescription>;
}

/// This machine's clocks.
pub trait ApprovalClock: Send + Sync {
    /// Unix milliseconds.
    fn now_ms(&self) -> i64;
    /// Milliseconds that no clock change moves back.
    fn monotonic_ms(&self) -> i64;
}

/// [ApprovalClock] of the running process.
pub struct SystemApprovalClock(std::time::Instant);

impl SystemApprovalClock {
    pub fn new() -> Self {
        Self(std::time::Instant::now())
    }
}

impl ApprovalClock for SystemApprovalClock {
    fn now_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    fn monotonic_ms(&self) -> i64 {
        i64::try_from(self.0.elapsed().as_millis()).unwrap_or(i64::MAX)
    }
}

/// One call that wants a person's approval. The host fills in the requester from the authenticated caller.
#[derive(Clone, PartialEq)]
pub struct ActionRequest {
    pub requester: ApprovalRequester,
    pub action: String,
    pub args: Value,
}

impl std::fmt::Debug for ActionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionRequest")
            .field("requester", &self.requester)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

/// Why the gate refused. Only [HumanApprovalError::code] and fixed text leave it, never a value from the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HumanApprovalError {
    #[error(transparent)]
    Format(#[from] ApprovalFormatError),
    #[error("this machine does not offer the action for approval")]
    ActionNotApprovable,
    #[error("too many approvals are waiting")]
    TooManyOpenOffers,
    #[error("the offer was made by another machine or key")]
    WrongTarget,
    #[error("the offer is not signed by this machine")]
    OfferSignatureInvalid,
    #[error("the offer was made before this host started")]
    BootMismatch,
    #[error("the offer has expired")]
    OfferExpired,
    #[error("the offer was already answered")]
    OfferReplayed,
    #[error("the call is not the one that was offered")]
    RequestMismatch,
    #[error("the state changed after the offer was made")]
    StateChanged,
    #[error("the answer is for another offer")]
    ApprovalOfferMismatch,
    #[error("the answering key is not enrolled on this machine")]
    ApproverUnknown,
    #[error("the answer is not signed by the enrolled key")]
    ApprovalSignatureInvalid,
    #[error("the answer names another way of releasing the key than the enrolled one")]
    UvMethodMismatch,
    #[error("this approval needs a key that asks the person each time")]
    UserPresenceRequired,
    #[error("the machine that asks cannot approve its own request")]
    SelfApproval,
    #[error("the person declined")]
    Rejected,
    #[error("a lease cannot cover this action")]
    LeaseNotAllowed,
    #[error("no such lease")]
    LeaseNotFound,
    #[error("the lease is not the one that was offered")]
    LeaseMismatch,
    #[error("the lease has expired")]
    LeaseExpired,
    #[error("the lease was revoked")]
    LeaseRevoked,
    #[error("the lease does not cover this call")]
    GrantMissing,
    #[error("the lease has no uses left for this call")]
    GrantSpent,
    #[error("the audit log could not be written")]
    AuditUnavailable,
}

impl HumanApprovalError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Format(_) => "approval_format_invalid",
            Self::ActionNotApprovable => "approval_action_unlisted",
            Self::TooManyOpenOffers => "approval_offers_full",
            Self::WrongTarget => "approval_wrong_target",
            Self::OfferSignatureInvalid => "approval_offer_signature_invalid",
            Self::BootMismatch => "approval_boot_mismatch",
            Self::OfferExpired => "approval_offer_expired",
            Self::OfferReplayed => "approval_offer_replayed",
            Self::RequestMismatch => "approval_request_mismatch",
            Self::StateChanged => "approval_state_changed",
            Self::ApprovalOfferMismatch => "approval_offer_mismatch",
            Self::ApproverUnknown => "approval_approver_unknown",
            Self::ApprovalSignatureInvalid => "approval_signature_invalid",
            Self::UvMethodMismatch => "approval_uv_method_mismatch",
            Self::UserPresenceRequired => "approval_user_presence_required",
            Self::SelfApproval => "approval_self_approval",
            Self::Rejected => "approval_rejected",
            Self::LeaseNotAllowed => "approval_lease_not_allowed",
            Self::LeaseNotFound => "approval_lease_not_found",
            Self::LeaseMismatch => "approval_lease_mismatch",
            Self::LeaseExpired => "approval_lease_expired",
            Self::LeaseRevoked => "approval_lease_revoked",
            Self::GrantMissing => "approval_grant_missing",
            Self::GrantSpent => "approval_grant_spent",
            Self::AuditUnavailable => "approval_audit_unavailable",
        }
    }
}
