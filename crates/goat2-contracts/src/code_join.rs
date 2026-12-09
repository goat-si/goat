//! Wire contracts for joining with a six-digit code shown on both screens, without an account or a relay (PRD part10
//! identity.md J2 "코드로 들어가기" / J4 dock, index.md done condition 2; Pen contract v1.10 "Code join"). The new machine
//! starts with `code_join_start` on a tailnet address from `tailnet_peers_list` and ends with `code_join_finish` once its
//! person confirmed or rejected the code; the machine it joins through lists the waiting machine in
//! `host_status.codeJoins` and answers with `code_join_answer`. Local UI only. GOAT 1 had no code join for a desktop
//! (its equivalent was a pairing link or code, WelcomeWizard.tsx:568-608 @ 916b5ccc1b2).

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// At most this many machines wait at once (Pen holds at most 4 pending code joins).
pub const MAX_CODE_JOINS: usize = 4;

/// A machine waiting to join this fleet through this machine, as the Home's dock (J4) shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeJoinRequest {
    /// Pen's id for the request (canonical b64 of 12 bytes): what `code_join_answer.id` takes.
    #[serde(deserialize_with = "request_id")]
    #[schemars(length(min = 16, max = 16), regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
    pub id: String,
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
    /// The six-digit code both screens show.
    #[serde(deserialize_with = "six_digits")]
    #[schemars(regex(pattern = r"^[0-9]{6}$"))]
    pub code: String,
    /// When the request ends unanswered (RFC 3339, 10 minutes after it came).
    #[serde(deserialize_with = "timestamp")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
    /// The joining machine's person already confirmed that the codes match.
    pub confirmed: bool,
}

/// Result of `code_join_start`: the code to show on the new machine (J3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeJoinStarted {
    /// This host's handle for the waiting join: what `code_join_finish.joinId` takes.
    #[serde(deserialize_with = "request_id")]
    #[schemars(length(min = 16, max = 16), regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
    pub join_id: String,
    #[serde(deserialize_with = "six_digits")]
    #[schemars(regex(pattern = r"^[0-9]{6}$"))]
    pub code: String,
    /// The Pen node id of the machine joined through.
    #[serde(deserialize_with = "crate::machine::read_id")]
    #[schemars(length(min = 1, max = 256))]
    pub node_id: String,
}

/// How a code join ended for the new machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodeJoinOutcome {
    /// This machine is a member now.
    Joined,
    /// The other machine's person declined.
    Declined,
    /// Nobody accepted within 10 minutes.
    Expired,
    /// This machine's person said the codes differ, or cancelled.
    Cancelled,
    /// Anything else; `message` says what.
    Failed,
}

/// Result of `code_join_finish`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeJoinResult {
    pub outcome: CodeJoinOutcome,
    /// Machines in the fleet now, this one included (joined only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub machines: Option<u32>,
    /// What went wrong (failed only), at most 300 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[schemars(length(min = 1, max = 300))]
    pub message: Option<String>,
}

/// What `code_join_answer` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodeJoinAnswerState {
    Accepted,
    Declined,
    /// No such request any more (answered, cancelled or expired).
    Absent,
}

/// Result of `code_join_answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeJoinAnswer {
    #[serde(deserialize_with = "request_id")]
    #[schemars(length(min = 16, max = 16), regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
    pub id: String,
    pub state: CodeJoinAnswerState,
}

pub(crate) fn valid_request_id(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn request_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if valid_request_id(&s) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid code join id"))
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

pub(crate) fn six_digits<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit()) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid code"))
    }
}

/// `host_status.codeJoins`: at most [MAX_CODE_JOINS].
pub(crate) fn code_joins<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<CodeJoinRequest>, D::Error> {
    let v = Vec::<CodeJoinRequest>::deserialize(d)?;
    if v.len() > MAX_CODE_JOINS {
        return Err(serde::de::Error::custom("too many code joins"));
    }
    Ok(v)
}

/// Longest `code_join_start.address` in characters (as the schema's maxLength counts): a 253-byte MagicDNS name, its
/// trailing dot and a five-digit port.
pub const MAX_JOIN_ADDRESS: usize = 260;

/// `code_join_start.address`: 1 to [MAX_JOIN_ADDRESS] characters with no control or line separator characters. The wire
/// refuses only what can never be an address; the host's `code_join_address` (goat2-host-api) takes a canonical IP
/// literal in Pen's ranges or a `<node>.<tailnet>.ts.net:<port>` name and refuses anything else with a
/// `details.refusal` code a person can act on.
pub(crate) fn join_address<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let ok = !s.is_empty()
        && s.chars().count() <= MAX_JOIN_ADDRESS
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
    if ok {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid address"))
    }
}

/// `code_join_start.name`: absent, or a Pen node name (1 to 32 of `[a-z0-9._-]`, starting with a letter or digit).
pub(crate) fn join_name_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    let ok = (1..=32).contains(&s.len())
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    if ok {
        Ok(Some(s))
    } else {
        Err(serde::de::Error::custom("invalid machine name"))
    }
}
