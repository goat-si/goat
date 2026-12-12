//! Wire contracts for ephemeral QR-approved temporary web sessions (`temporary_web_session`).
//!
//! Temporary web sessions hold strictly read-only scopes ([crate::TEMPORARY_WEB_SESSION_SCOPES]),
//! a hard non-extendable TTL (1–4 hours), and appear in Active web sessions on Desktop and Mobile
//! for 1-tap instant revocation.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

/// Maximum concurrent active temporary web sessions tracked per host.
pub const MAX_TEMPORARY_WEB_SESSIONS: usize = 16;

/// Opaque URL-safe base64url session id (`12..=64` ASCII `[A-Za-z0-9_-]`).
pub fn valid_web_session_id(s: &str) -> bool {
    (12..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Canonical HTTPS origin (or loopback HTTP origin for tests): printable ASCII, no spaces/controls.
pub fn valid_web_session_origin(s: &str) -> bool {
    (8..=256).contains(&s.len())
        && (s.starts_with("https://")
            || s.starts_with("http://127.0.0.1")
            || s.starts_with("http://localhost"))
        && s.bytes().all(|b| (33..=126).contains(&b))
        && !s.contains('?')
        && !s.contains('#')
}

/// Display label (browser/OS or observed IP/region): 1..=96 chars, trimmed, no controls.
pub fn valid_web_session_label(s: &str) -> bool {
    let n = s.chars().count();
    (1..=96).contains(&n)
        && s.trim() == s
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn read_session_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if valid_web_session_id(&s) {
        Ok(s)
    } else {
        Err(de::Error::custom("invalid temporary web session id"))
    }
}

fn write_session_id<S: Serializer>(s: &str, ser: S) -> Result<S::Ok, S::Error> {
    if valid_web_session_id(s) {
        ser.serialize_str(s)
    } else {
        Err(ser::Error::custom("invalid temporary web session id"))
    }
}

fn read_origin<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if valid_web_session_origin(&s) {
        Ok(s)
    } else {
        Err(de::Error::custom("invalid temporary web session origin"))
    }
}

fn write_origin<S: Serializer>(s: &str, ser: S) -> Result<S::Ok, S::Error> {
    if valid_web_session_origin(s) {
        ser.serialize_str(s)
    } else {
        Err(ser::Error::custom("invalid temporary web session origin"))
    }
}

fn read_opt_label<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Option::<String>::deserialize(d)? {
        None => Ok(None),
        Some(s) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else if valid_web_session_label(t) {
                Ok(Some(t.to_owned()))
            } else {
                Err(de::Error::custom("invalid temporary web session label"))
            }
        }
    }
}

fn write_opt_label<S: Serializer>(v: &Option<String>, ser: S) -> Result<S::Ok, S::Error> {
    match v {
        None => ser.serialize_none(),
        Some(s) if valid_web_session_label(s) => ser.serialize_str(s),
        Some(_) => Err(ser::Error::custom("invalid temporary web session label")),
    }
}

/// One active ephemeral temporary web session listed in Settings > Account (`Active web sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporaryWebSessionRow {
    #[serde(
        deserialize_with = "read_session_id",
        serialize_with = "write_session_id"
    )]
    #[schemars(length(min = 12, max = 64), regex(pattern = r"^[A-Za-z0-9_-]{12,64}$"))]
    pub session_id: String,
    #[serde(deserialize_with = "read_origin", serialize_with = "write_origin")]
    #[schemars(length(min = 8, max = 256))]
    pub origin: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_opt_label",
        serialize_with = "write_opt_label"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 96))]
    pub browser_label: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_opt_label",
        serialize_with = "write_opt_label"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 96))]
    pub ip_region: Option<String>,
    #[serde(
        deserialize_with = "crate::phone::read_phone_id",
        serialize_with = "crate::phone::write_phone_id"
    )]
    #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
    pub approver_phone_id: String,
    #[serde(
        deserialize_with = "crate::phone::read_time",
        serialize_with = "crate::phone::write_time"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub created_at: String,
    #[serde(
        deserialize_with = "crate::phone::read_time",
        serialize_with = "crate::phone::write_time"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
    #[serde(
        deserialize_with = "crate::phone::read_time",
        serialize_with = "crate::phone::write_time"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub last_active_at: String,
    pub connected: bool,
}

/// Real-time alert emitted to Desktop UI and connected Owner phones whenever a temporary web
/// session starts on this host, enabling immediate review and 1-tap remote revocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemporaryWebSessionAlert {
    #[serde(
        deserialize_with = "read_session_id",
        serialize_with = "write_session_id"
    )]
    #[schemars(length(min = 12, max = 64), regex(pattern = r"^[A-Za-z0-9_-]{12,64}$"))]
    pub session_id: String,
    #[serde(deserialize_with = "read_origin", serialize_with = "write_origin")]
    #[schemars(length(min = 8, max = 256))]
    pub origin: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_opt_label",
        serialize_with = "write_opt_label"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 96))]
    pub browser_label: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_opt_label",
        serialize_with = "write_opt_label"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 96))]
    pub ip_region: Option<String>,
    #[serde(
        deserialize_with = "crate::phone::read_time",
        serialize_with = "crate::phone::write_time"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub created_at: String,
    #[serde(
        deserialize_with = "crate::phone::read_time",
        serialize_with = "crate::phone::write_time"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
}
