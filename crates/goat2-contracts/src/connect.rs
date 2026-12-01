//! Connectivity, invite, and account-link CLI/daemon wire contracts.
//!
//! Secret-bearing fields (`ConnectInvite::code`, `ConnectInvite::uri`) are redacted in
//! `Debug` and never echoed in serde validation errors.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

use crate::account::{
    AccountProvider, AccountState, valid_account_id, valid_http_url, valid_trimmed_text,
};

/// Effective transport/relay posture of this machine's Pen node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConnectRelayMode {
    DirectOnly,
    DirectAndRelay,
    Offline,
    DisabledAnonymous,
}

impl ConnectRelayMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectOnly => "directOnly",
            Self::DirectAndRelay => "directAndRelay",
            Self::Offline => "offline",
            Self::DisabledAnonymous => "disabledAnonymous",
        }
    }
}

impl fmt::Display for ConnectRelayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lifecycle state of a mesh/device invite token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConnectInviteStatus {
    Active,
    Used,
    Expired,
    Revoked,
}

impl ConnectInviteStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Used => "used",
            Self::Expired => "expired",
            Self::Revoked => "revoked",
        }
    }
}

impl fmt::Display for ConnectInviteStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Printable non-whitespace ASCII string for invite codes and URIs (1..=2048 bytes).
fn valid_invite_secret(s: &str) -> bool {
    (1..=2048).contains(&s.len()) && s.bytes().all(|b| (33..=126).contains(&b))
}

/// WebSocket URL (`ws://` or `wss://`), bounded, single-line, no control chars or whitespace.
fn valid_ws_url(s: &str) -> bool {
    let n = s.chars().count();
    let lower = s.get(..6).unwrap_or(s).to_ascii_lowercase();
    (1..=512).contains(&n)
        && (lower.starts_with("ws://") || lower.starts_with("wss://"))
        && s.trim_matches(crate::serde_util::is_ecmascript_whitespace) == s
        && !s
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// Bounded data-directory path (1..=4096 chars, no control or line-separator chars).
fn valid_data_dir(s: &str) -> bool {
    let n = s.chars().count();
    (1..=4096).contains(&n)
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

macro_rules! checked_string {
    ($mod_name:ident, $check:expr, $what:literal) => {
        mod $mod_name {
            use super::*;
            pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
                if $check(v) {
                    s.serialize_str(v)
                } else {
                    Err(ser::Error::custom(concat!("invalid ", $what)))
                }
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
                let v = String::deserialize(d)
                    .map_err(|_| de::Error::custom(concat!("invalid ", $what)))?;
                if $check(&v) {
                    Ok(v)
                } else {
                    Err(de::Error::custom(concat!("invalid ", $what)))
                }
            }
        }
    };
}

macro_rules! checked_opt_string {
    ($mod_name:ident, $check:expr, $what:literal) => {
        mod $mod_name {
            use super::*;
            pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
                match v {
                    Some(val) if $check(val) => s.serialize_some(val),
                    Some(_) => Err(ser::Error::custom(concat!("invalid ", $what))),
                    None => s.serialize_none(),
                }
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(
                d: D,
            ) -> Result<Option<String>, D::Error> {
                let v = Option::<String>::deserialize(d)
                    .map_err(|_| de::Error::custom(concat!("invalid ", $what)))?;
                match v {
                    Some(val) if $check(&val) => Ok(Some(val)),
                    Some(_) => Err(de::Error::custom(concat!("invalid ", $what))),
                    None => Ok(None),
                }
            }
        }
    };
}

checked_string!(id_str, valid_account_id, "identifier");
checked_opt_string!(id_opt, valid_account_id, "identifier");
checked_string!(invite_code_str, valid_invite_secret, "invite code");
checked_opt_string!(invite_uri_opt, valid_invite_secret, "invite uri");
checked_string!(rfc3339_str, crate::serde_util::is_rfc3339, "timestamp");
checked_opt_string!(rfc3339_opt, crate::serde_util::is_rfc3339, "timestamp");
checked_opt_string!(owner_opt, |s: &str| valid_trimmed_text(s, 64), "host owner");
checked_opt_string!(
    version_opt,
    |s: &str| valid_trimmed_text(s, 128),
    "host version"
);
checked_opt_string!(ws_url_opt, valid_ws_url, "websocket url");
checked_string!(data_dir_str, valid_data_dir, "data directory");
checked_opt_string!(
    reason_opt,
    |s: &str| valid_trimmed_text(s, 512),
    "status reason"
);
checked_string!(
    hint_str,
    |s: &str| valid_trimmed_text(s, 512),
    "status hint"
);
checked_opt_string!(
    name_opt,
    |s: &str| valid_trimmed_text(s, 256),
    "machine name"
);
checked_string!(
    action_str,
    |s: &str| valid_trimmed_text(s, 64),
    "action name"
);
checked_string!(message_str, |s: &str| valid_trimmed_text(s, 512), "message");
checked_string!(http_url_str, valid_http_url, "login url");
checked_opt_string!(http_url_opt, valid_http_url, "verification url");
checked_opt_string!(
    user_code_opt,
    |s: &str| valid_trimmed_text(s, 64),
    "user code"
);

/// One mesh/device invite issued by this machine's Pen node.
///
/// Its `Debug` representation redacts `code` and `uri` so invite secrets are never logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectInvite {
    #[serde(with = "id_str")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub invite_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub mesh_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub node_id: Option<String>,
    #[serde(with = "invite_code_str")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 1, max = 2048),
        regex(pattern = r"^[!-~]+$")
    )]
    pub code: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "invite_uri_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 2048),
        regex(pattern = r"^[!-~]+$")
    )]
    pub uri: Option<String>,
    #[serde(with = "rfc3339_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub created_at: String,
    #[serde(with = "rfc3339_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
    pub single_use: bool,
    pub status: ConnectInviteStatus,
}

impl fmt::Debug for ConnectInvite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectInvite")
            .field("invite_id", &self.invite_id)
            .field("mesh_id", &self.mesh_id)
            .field("node_id", &self.node_id)
            .field("code", &"<redacted>")
            .field("uri", &self.uri.as_ref().map(|_| "<redacted>"))
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .field("single_use", &self.single_use)
            .field("status", &self.status)
            .finish()
    }
}

/// Combined host-attachment, Pen mesh, and account connectivity status for `goat2 connect status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectStatus {
    pub host_running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "owner_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 64))]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "version_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 128))]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "ws_url_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 512))]
    pub ws_url: Option<String>,
    #[serde(with = "data_dir_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    pub data_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "reason_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 512))]
    pub reason: Option<String>,
    #[serde(with = "hint_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 512))]
    pub hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub pen_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub mesh_id: Option<String>,
    pub relay_mode: ConnectRelayMode,
    pub linked_machines: u32,
    pub paired_devices: u32,
    pub account: AccountState,
}

/// Structured result of `goat2 connect join`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectJoinResult {
    pub joined: bool,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub mesh_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "name_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 256))]
    pub name: Option<String>,
    pub member_count: u32,
}

/// Structured result of `goat2 connect login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectLoginStart {
    pub provider: AccountProvider,
    #[serde(with = "http_url_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 2048))]
    pub login_url: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "http_url_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 2048))]
    pub verification_uri: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "user_code_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 64))]
    pub user_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: Option<String>,
    pub account: AccountState,
}

/// Structured result of `goat2 connect revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectRevokeResult {
    #[serde(with = "id_str")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub target_id: String,
    pub revoked: bool,
    #[serde(with = "action_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 64))]
    pub target_kind: String,
    #[serde(with = "message_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 512))]
    pub message: String,
}

/// Structured result of state-changing connect actions (`logout`, `unbind`, `leave`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectActionResult {
    #[serde(with = "action_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 64))]
    pub action: String,
    pub ok: bool,
    #[serde(with = "message_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 512))]
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub mesh_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub target_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub account: Option<AccountState>,
}
