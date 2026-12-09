//! Wire contracts for approving or denying an incoming account-based Pen 2 mesh join request
//! on a locked mesh (`host_status.accountJoinApprovals` and `account_join_answer`). Local UI only.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// At most this many pending account-join requests are surfaced at once (Pen caps `pending.json` at 32).
pub const MAX_ACCOUNT_JOIN_APPROVALS: usize = 32;

/// At most this many pending mobile OAuth phone admission requests are surfaced at once.
pub const MAX_PHONE_ACCOUNT_APPROVALS: usize = 16;

/// A mobile phone signed into the same GOAT account waiting for explicit 1-click Desktop approval
/// with matching 6-digit SAS code before being listed in `phones.json`. Strictly isolated from
/// machine mesh-member joins (`AccountJoinApprovalRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneAccountApprovalRequest {
    /// Full 128-bit random request ID (`pa_<32 lowercase hex>`).
    #[serde(deserialize_with = "phone_request_id")]
    #[schemars(length(min = 35, max = 35), regex(pattern = r"^pa_[0-9a-f]{32}$"))]
    pub request_id: String,
    /// Six-digit SAS verification code bound to the Noise_IK handshake hash.
    #[serde(deserialize_with = "sas_code")]
    #[schemars(length(min = 6, max = 6), regex(pattern = r"^[0-9]{6}$"))]
    pub sas_code: String,
    /// Full Noise public-key fingerprint shown on both devices for visual verification.
    #[serde(deserialize_with = "approval_subject")]
    #[schemars(length(min = 8, max = 64), regex(pattern = r"^[0-9A-Fa-f ]{8,64}$"))]
    pub fingerprint: String,
    /// Display name of the phone requesting access.
    #[serde(
        deserialize_with = "crate::machine::read_text",
        serialize_with = "crate::machine::write_text"
    )]
    #[schemars(
        length(min = 1, max = 64),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub name: String,
    /// Sanitized phone platform (`ios`, `android`, or `mobile`).
    #[serde(deserialize_with = "phone_platform")]
    #[schemars(length(min = 1, max = 32), regex(pattern = r"^[a-z0-9._-]{1,32}$"))]
    pub platform: String,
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
    /// When the request expires if unanswered (RFC 3339).
    #[serde(deserialize_with = "timestamp")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
}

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
    /// Request denied; the joining machine's signing key is blocked for 24 hours.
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

/// Validates a full 128-bit phone admission request ID (`pa_<32 lowercase hex>`).
pub fn valid_phone_request_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 35
        && s.starts_with("pa_")
        && bytes[3..]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

fn phone_request_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let trimmed = s.trim();
    if valid_phone_request_id(trimmed) {
        Ok(trimmed.to_owned())
    } else {
        Err(serde::de::Error::custom("invalid phone account request id"))
    }
}

fn sas_code<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let trimmed = s.trim();
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        Ok(trimmed.to_owned())
    } else {
        Err(serde::de::Error::custom("invalid 6-digit sas code"))
    }
}

fn phone_platform<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let trimmed = s.trim().to_ascii_lowercase();
    if (1..=32).contains(&trimmed.len())
        && trimmed.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
    {
        Ok(trimmed)
    } else {
        Err(serde::de::Error::custom("invalid phone platform"))
    }
}

/// `host_status.phoneAccountApprovals`: at most [MAX_PHONE_ACCOUNT_APPROVALS].
pub(crate) fn phone_account_approvals<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<PhoneAccountApprovalRequest>, D::Error> {
    let v = Vec::<PhoneAccountApprovalRequest>::deserialize(d)?;
    if v.len() > MAX_PHONE_ACCOUNT_APPROVALS {
        return Err(serde::de::Error::custom("too many phone account approvals"));
    }
    Ok(v)
}
