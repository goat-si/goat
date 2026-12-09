//! Wire contracts for desktop-to-desktop Pen 2 pairing via single-use relay invite tokens
//! (`machine_invite_create` -> Pen `op: "invite"`, and `machine_join_invite` -> Pen `op: "join"`).
//! Local UI socket only. The invite token is single-use and never cached for command replay.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// A single-use Pen 2 machine invite minted by this host for another computer to join this fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineInvite {
    /// Single-use Pen 2 join token (`goat2pen1_...` or `goat2devpen1_...`).
    #[serde(deserialize_with = "invite_token")]
    #[schemars(length(min = 8, max = 512), regex(pattern = r"^[\x21-\x7e]{8,512}$"))]
    pub token: String,
    /// Relay URL embedded in the invite token.
    #[serde(
        deserialize_with = "crate::machine::read_text",
        serialize_with = "crate::machine::write_text"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub relay: String,
    /// When the invite expires (RFC 3339).
    #[serde(deserialize_with = "timestamp")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
    /// Shell one-liner for macOS / Linux to install (if needed) and join with this token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(
        length(min = 1, max = 1024),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub command: Option<String>,
    /// PowerShell one-liner for Windows to install (if needed) and join with this token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(
        length(min = 1, max = 1024),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub windows_command: Option<String>,
}

/// Result of `machine_join_invite` after this standalone machine joins another machine's fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineJoinResult {
    /// Total machines in the fleet after joining (this machine included), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machines: Option<u32>,
}

pub(crate) fn invite_token<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let trimmed = s.trim();
    if trimmed.len() >= 8
        && trimmed.len() <= 512
        && trimmed.bytes().all(|b| (33..=126).contains(&b))
    {
        Ok(trimmed.to_owned())
    } else {
        Err(serde::de::Error::custom("invalid machine invite token"))
    }
}

fn timestamp<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if crate::serde_util::is_rfc3339(&s) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid RFC 3339 timestamp"))
    }
}
