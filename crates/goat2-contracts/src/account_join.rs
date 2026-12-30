//! Wire contracts for approving or denying an incoming account-based Pen 2 mesh join request
//! on a locked mesh (`host_status.accountJoinApprovals` and `account_join_answer`). Local UI only.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// At most this many pending account-join requests are surfaced at once (Pen caps `pending.json` at 32).
pub const MAX_ACCOUNT_JOIN_APPROVALS: usize = 32;

/// A machine signed into the same GOAT account waiting for approval to join this locked Pen 2 mesh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountJoinApprovalRequest {
    /// Short fingerprint ID ("XXXX XXXX", 9 chars) accepted by `account_join_answer.id`.
    #[serde(deserialize_with = "approval_subject")]
    #[schemars(length(min = 8, max = 64), regex(pattern = r"^[0-9A-Fa-f ]{8,64}$"))]
    pub id: String,
    /// Full Noise public-key fingerprint shown on both machines for visual verification.
    #[serde(deserialize_with = "approval_subject")]
    #[schemars(length(min = 8, max = 64), regex(pattern = r"^[0-9A-Fa-f ]{8,64}$"))]
    pub fingerprint: String,
    /// The joining machine's Pen name.
    #[serde(
        deserialize_with = "crate::machine::read_text",
        serialize_with = "crate::machine::write_text"
    )]
    #[schemars(
        length(min = 1, max = 64),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub name: String,
    /// The joining machine's Pen node id.
    #[serde(deserialize_with = "crate::machine::read_id")]
    #[schemars(length(min = 1, max = 256))]
    pub node_id: String,
    /// Signed-in account email verified in the assertion, if present.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_email"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 254))]
    pub email: Option<String>,
    /// When the request was queued (RFC 3339).
    #[serde(deserialize_with = "timestamp")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub requested_at: String,
    /// When the request expires if unanswered (RFC 3339, 24 hours after `requestedAt`).
    #[serde(deserialize_with = "timestamp")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
}

/// Outcome of `account_join_answer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountJoinAnswerState {
    /// Request approved; the joining machine was admitted to the Pen 2 mesh.
    Approved,
    /// Request denied; the joining machine's signing key is blocked for 15 minutes, then 2 hours and then 24 hours for
    /// further denials within a day.
    Denied,
    /// No matching pending request remains (already answered or expired).
    Absent,
}

/// Result of `account_join_answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountJoinAnswer {
    #[serde(deserialize_with = "approval_subject")]
    #[schemars(length(min = 8, max = 64), regex(pattern = r"^[0-9A-Fa-f ]{8,64}$"))]
    pub id: String,
    pub state: AccountJoinAnswerState,
}

/// Why an account join ended refused (`meshJoin.refusalCode`). For display only: a member's own text is behind some of
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountJoinRefusalCode {
    /// A machine of the account denied this one; `meshJoin.deniedUntilMs` says until when.
    DeniedByMember,
    /// This machine's key was revoked in the account's mesh.
    Revoked,
    /// No listed machine that answered is a member of the account's mesh.
    NotMember,
    /// The account, its login service or its mesh are not the ones the answering machine belongs to.
    BindingMismatch,
    /// The account is being deleted.
    AccountDeleting,
    /// Anything else, a code of a newer Pen included.
    #[serde(other)]
    Other,
}

/// One denial in force on this machine (`GET /api/account/denied`). It carries no key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountJoinDenial {
    /// Short fingerprint ID ("XXXX XXXX"), accepted by `POST /api/account/denied/clear`.
    #[serde(deserialize_with = "approval_subject")]
    #[schemars(length(min = 8, max = 64), regex(pattern = r"^[0-9A-Fa-f ]{8,64}$"))]
    pub id: String,
    /// The denied machine's or phone's full fingerprint.
    #[serde(deserialize_with = "approval_subject")]
    #[schemars(length(min = 8, max = 64), regex(pattern = r"^[0-9A-Fa-f ]{8,64}$"))]
    pub fingerprint: String,
    /// Its name; empty for a denial an older Pen made.
    pub name: String,
    /// When the denial ends (Unix ms).
    #[ts(type = "number")]
    pub denied_until_ms: i64,
    /// Which denial within a day it is: 1 lasts 15 minutes, 2 lasts 2 hours, more last 24 hours.
    pub strikes: u32,
}

/// A fleet reset on another machine took this one off its account (`fleetResetDisplaced` of the account status).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FleetResetDisplaced {
    /// When (Unix ms).
    #[ts(type = "number")]
    pub displaced_at_ms: i64,
    /// The machine that did it, as text.
    pub actor_node_name: String,
}

pub(crate) fn valid_approval_subject(s: &str) -> bool {
    let trimmed = s.trim();
    if !(8..=64).contains(&trimmed.len()) {
        return false;
    }
    let hex_count = trimmed.bytes().filter(|b| b.is_ascii_hexdigit()).count();
    hex_count >= 8 && trimmed.bytes().all(|b| b.is_ascii_hexdigit() || b == b' ')
}

pub(crate) fn approval_subject<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if valid_approval_subject(&s) {
        Ok(s.trim().to_owned())
    } else {
        Err(serde::de::Error::custom("invalid account join approval id"))
    }
}

fn optional_email<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let opt = Option::<String>::deserialize(d)?;
    match opt {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() > 254 || trimmed.chars().any(char::is_control) {
                return Err(serde::de::Error::custom("invalid email"));
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

fn timestamp<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if crate::serde_util::is_rfc3339(&s) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("not an RFC 3339 timestamp"))
    }
}

/// `host_status.accountJoinApprovals`: at most [MAX_ACCOUNT_JOIN_APPROVALS].
pub(crate) fn account_join_approvals<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<AccountJoinApprovalRequest>, D::Error> {
    let v = Vec::<AccountJoinApprovalRequest>::deserialize(d)?;
    if v.len() > MAX_ACCOUNT_JOIN_APPROVALS {
        return Err(serde::de::Error::custom("too many account join approvals"));
    }
    Ok(v)
}

/// At most this many pending phone account-admit requests are surfaced over `host_status`.
pub const MAX_PHONE_ACCOUNT_ADMITS: usize = 16;

/// At most this many pending phone sign-key bind confirmations are surfaced over `host_status`.
pub const MAX_PHONE_SIGN_KEY_BINDS: usize = 16;

/// A phone signed into the same GOAT account waiting for 1-click LocalUiOnly approval with a 6-digit SAS code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneAccountAdmitRequest {
    pub id: String,
    pub device_name: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub email: Option<String>,
    pub code: String,
    pub fingerprint: String,
    #[ts(type = "number")]
    pub at: u64,
    #[ts(type = "number")]
    pub expires_at: u64,
}

/// A paired owner phone waiting for explicit LocalUiOnly confirmation to pin its biometric approval signing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingPhoneSignKeyBind {
    pub bind_id: String,
    pub phone_id: String,
    pub phone_name: String,
    pub noise_pub: String,
    pub sign_pub: String,
    #[ts(type = "number")]
    pub pairing_gen: u64,
    #[ts(type = "number")]
    pub created_at_ms: u64,
    #[ts(type = "number")]
    pub expires_at_ms: u64,
}

/// `host_status.phoneAccountAdmits`: at most [MAX_PHONE_ACCOUNT_ADMITS].
pub(crate) fn phone_account_admits<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<PhoneAccountAdmitRequest>, D::Error> {
    let v = Vec::<PhoneAccountAdmitRequest>::deserialize(d)?;
    if v.len() > MAX_PHONE_ACCOUNT_ADMITS {
        return Err(serde::de::Error::custom("too many phone account admits"));
    }
    Ok(v)
}

/// `host_status.phoneSignKeyBinds`: at most [MAX_PHONE_SIGN_KEY_BINDS].
pub(crate) fn phone_sign_key_binds<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<PendingPhoneSignKeyBind>, D::Error> {
    let v = Vec::<PendingPhoneSignKeyBind>::deserialize(d)?;
    if v.len() > MAX_PHONE_SIGN_KEY_BINDS {
        return Err(serde::de::Error::custom("too many phone sign-key binds"));
    }
    Ok(v)
}
