//! R-D phones (docs/design/mesh-phones.md, owner-approved plan 2026-11-30): a phone is a goat2 service client of
//! one machine, paired from that machine's desktop ("Pair a device" under Settings > Machines > "Devices that can
//! connect", R-E). These types reach the local UI socket only: the phone list, pairings waiting for the person, and
//! the invite a QR shows. Every value is bounded and checked on read and on write, so a host cannot send what every
//! reader refuses; refusals never echo the value (the QR text holds the invite secret).

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

/// A machine lists at most this many phones (Pen's client list cap, pen/protocol/CONTRACT.md "Ops on the
/// registration"); the pairing UI shows it.
pub const MAX_PHONES: usize = 8;

/// 26 lowercase base32 characters: a phone id (the Pen client list id) or a pairing id, both host-made.
fn valid_id26(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
}
/// 16 base64url characters (12 bytes): a Pen service invite id.
fn valid_invite_id(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
/// Six decimal digits: the pairing code both screens show (CONTRACT.md "Service invites", the sas code).
fn valid_code(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|c| c.is_ascii_digit())
}
/// 1 to 64 characters, trimmed, no control or line-separator characters: the name a phone gave itself
/// (display only: nothing is keyed on it). Public so a host checks a pairing request by the frame's own rule.
pub fn valid_name(s: &str) -> bool {
    let n = s.chars().count();
    (1..=64).contains(&n)
        && s.trim() == s
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}
/// 1 to 32 of a-z 0-9 . _ -, starting with a letter or digit: the phone's platform ("ios", "android").
pub fn valid_platform(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=32).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}
/// 1 to 2048 printable ASCII characters without spaces: the QR text.
fn valid_qr(s: &str) -> bool {
    (1..=2048).contains(&s.len()) && s.bytes().all(|c| (33..=126).contains(&c))
}

macro_rules! checked_str {
    ($read:ident, $write:ident, $check:expr, $what:literal) => {
        pub(crate) fn $read<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
            let s = String::deserialize(d)
                .map_err(|_| de::Error::custom(concat!("invalid ", $what)))?;
            if $check(&s) {
                Ok(s)
            } else {
                Err(de::Error::custom(concat!("invalid ", $what)))
            }
        }
        pub(crate) fn $write<S: Serializer>(s: &str, ser: S) -> Result<S::Ok, S::Error> {
            if $check(s) {
                ser.serialize_str(s)
            } else {
                Err(ser::Error::custom(concat!("invalid ", $what)))
            }
        }
    };
}
checked_str!(read_phone_id, write_phone_id, valid_id26, "phone id");
checked_str!(
    read_invite_id,
    write_invite_id,
    valid_invite_id,
    "invite id"
);
checked_str!(read_code, write_code, valid_code, "pairing code");
checked_str!(read_name, write_name, valid_name, "phone name");
checked_str!(
    read_platform,
    write_platform,
    valid_platform,
    "phone platform"
);
checked_str!(read_qr, write_qr, valid_qr, "pairing QR");
checked_str!(
    read_time,
    write_time,
    crate::serde_util::is_rfc3339,
    "timestamp"
);

/// One paired phone of this machine, as the local UI lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneRow {
    /// The Pen client list id (26 lowercase base32 characters, host-made).
    #[serde(deserialize_with = "read_phone_id", serialize_with = "write_phone_id")]
    #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
    pub id: String,
    /// The name the phone sent when it paired; display only, never keyed on.
    #[serde(deserialize_with = "read_name", serialize_with = "write_name")]
    #[schemars(
        length(min = 1, max = 64),
        regex(
            pattern = r"^[^\u0000-\u001f\u007f-\u009f\u2028\u2029\s](?:[^\u0000-\u001f\u007f-\u009f\u2028\u2029]*[^\u0000-\u001f\u007f-\u009f\u2028\u2029\s])?$"
        )
    )]
    pub name: String,
    #[serde(deserialize_with = "read_platform", serialize_with = "write_platform")]
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9._-]{0,31}$"))]
    pub platform: String,
    #[serde(deserialize_with = "read_time", serialize_with = "write_time")]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub paired_at: String,
    /// When this machine last served the phone a stream; absent when it never has (absent-only).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_opt_time",
        serialize_with = "write_opt_time"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub last_seen_at: Option<String>,
    /// The phone has a stream open to this machine now.
    pub connected: bool,
}

fn read_opt_time<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    read_time(d).map(Some)
}
fn write_opt_time<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(t) => write_time(t, s),
        None => Err(ser::Error::custom("invalid timestamp")),
    }
}

/// The whole phone list: at most [MAX_PHONES], sorted by id, ids unique; checked on read and on write.
pub(crate) fn read_phones<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PhoneRow>, D::Error> {
    let phones = Vec::<PhoneRow>::deserialize(d)?;
    if phones_ok(&phones) {
        Ok(phones)
    } else {
        Err(de::Error::custom("invalid phone list"))
    }
}
pub(crate) fn write_phones<S: Serializer>(phones: &[PhoneRow], s: S) -> Result<S::Ok, S::Error> {
    if phones_ok(phones) {
        phones.serialize(s)
    } else {
        Err(ser::Error::custom("invalid phone list"))
    }
}
fn phones_ok(phones: &[PhoneRow]) -> bool {
    phones.len() <= MAX_PHONES && phones.windows(2).all(|w| w[0].id < w[1].id)
}

/// The phone ids of remove_phones: 1 to [MAX_PHONES], each a phone id, no id twice (any order); checked on read and
/// on write.
pub(crate) fn read_phone_ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let ids = Vec::<String>::deserialize(d).map_err(|_| de::Error::custom("invalid phone ids"))?;
    if phone_ids_ok(&ids) {
        Ok(ids)
    } else {
        Err(de::Error::custom("invalid phone ids"))
    }
}
pub(crate) fn write_phone_ids<S: Serializer>(ids: &[String], s: S) -> Result<S::Ok, S::Error> {
    if phone_ids_ok(ids) {
        ids.serialize(s)
    } else {
        Err(ser::Error::custom("invalid phone ids"))
    }
}
fn phone_ids_ok(ids: &[String]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    (1..=MAX_PHONES).contains(&ids.len())
        && ids
            .iter()
            .all(|id| valid_id26(id) && seen.insert(id.as_str()))
}

/// What create_phone_invite answers (command_result.value.phoneInvite). The QR text carries the invite secret: it
/// travels on the local UI socket only, is never logged, never stored in UI state and never echoed in a refusal; its
/// Debug shows the QR as "<redacted>", so no Debug of a command result or frame carries it (lane C P1).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneInvite {
    /// The Pen service invite id; a phone_pairing names the invite its phone used.
    #[serde(
        deserialize_with = "read_invite_id",
        serialize_with = "write_invite_id"
    )]
    #[schemars(regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
    pub invite_id: String,
    /// The text the QR encodes (v1's pair QR format, decoded on the phone by decodePairQr).
    #[serde(deserialize_with = "read_qr", serialize_with = "write_qr")]
    #[schemars(length(min = 1, max = 2048), regex(pattern = r"^[!-~]+$"))]
    pub qr: String,
    /// When the invite stops pairing (at most 10 minutes after it was made: Pen's limit).
    #[serde(deserialize_with = "read_time", serialize_with = "write_time")]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: String,
}

impl std::fmt::Debug for PhoneInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhoneInvite")
            .field("invite_id", &self.invite_id)
            .field("qr", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Present on host_status when this host serves phones (R-E's pairing controls stay Planned without it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneCapacity {
    /// The most phones this machine lists, 1 to [MAX_PHONES]; the pairing UI shows it. Checked on read and write.
    #[serde(deserialize_with = "read_capacity", serialize_with = "write_capacity")]
    #[schemars(range(min = 1, max = 8))]
    pub max: u8,
}

fn capacity_ok(n: u8) -> bool {
    (1..=MAX_PHONES).contains(&usize::from(n))
}
fn read_capacity<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let n = u8::deserialize(d).map_err(|_| de::Error::custom("invalid phone capacity"))?;
    if capacity_ok(n) {
        Ok(n)
    } else {
        Err(de::Error::custom("invalid phone capacity"))
    }
}
fn write_capacity<S: Serializer>(n: &u8, s: S) -> Result<S::Ok, S::Error> {
    if capacity_ok(*n) {
        s.serialize_u8(*n)
    } else {
        Err(ser::Error::custom("invalid phone capacity"))
    }
}

crate::open_enum! { pub enum PhonePairingOutcome { Accepted => "accepted", Declined => "declined", Expired => "expired", Full => "full", } }

crate::open_enum! {
    /// Why this machine's live phone invite stopped pairing (phone_invite_ended): `replaced` by a newer invite (another
    /// window, `goat2 connect invite`), `expired` at its end time, `cancelled` by cancel_phone_invite, `used` by an
    /// accepted pairing (single use), `ended` when the host lost it otherwise (the Pen registration ended, or an invite
    /// op on the node ended without an answer). A client treats an unknown value as ended.
    pub enum PhoneInviteEndReason { Replaced => "replaced", Expired => "expired", Cancelled => "cancelled", Used => "used", Ended => "ended", }
}

/// Maximum number of scope strings carried on one paired device record or `phone_hello`.
pub const MAX_PHONE_SCOPES: usize = 64;

/// JSON Schema regex matching [valid_scope] (3..=64 ASCII `[a-z0-9:_-]`, starting `[a-z]`, ending
/// `[a-z0-9_-]`, and containing at least one `:`).
pub const SCOPE_PATTERN: &str = r"^[a-z][a-z0-9_-]*:[a-z0-9:_-]*[a-z0-9_-]$";

/// JSON Schema for bounded `phone_hello.scopes`: absent-only array of up to [MAX_PHONE_SCOPES]
/// unique scope tokens matching [valid_scope].
pub fn scopes_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "maxItems": MAX_PHONE_SCOPES,
        "uniqueItems": true,
        "items": {
            "type": "string",
            "minLength": 3,
            "maxLength": 64,
            "pattern": SCOPE_PATTERN
        }
    })
}

/// GOAT 1 `AuthStandardClientScopes` (`packages/contracts/src/auth.ts:182-201`): the default scope
/// set granted to every owner-paired Pen device (phone, iPad, another Mac's GOAT).
pub const AUTH_STANDARD_CLIENT_SCOPES: &[&str] = &[
    "memory:read",
    "memory:write",
    "orchestration:read",
    "orchestration:operate",
    "settings:write",
    "providers:manage",
    "environment:maintain",
    "preview:operate",
    "diagnostics:read",
    "terminal:read",
    "terminal:operate",
    "source-control:write",
    "filesystem:read",
    "filesystem:write",
    "relay:read",
    "access:read",
    "access:write",
    "relay:write",
];

/// Strictly read-only least-privilege scopes granted to ephemeral QR-approved temporary web
/// sessions (`PhoneTrustLevel::TemporaryWeb`). Omits `orchestration:operate`, `settings:write`,
/// `filesystem:write`, `terminal:*`, `source-control:write`, and `memory:write` so a temporary
/// browser session can never direct agents, mutate state, or access secrets.
pub const TEMPORARY_WEB_SESSION_SCOPES: &[&str] = &[
    "orchestration:read",
    "diagnostics:read",
    "filesystem:read",
    "memory:read",
];

/// Trust level recorded by the host on a paired Pen device or ephemeral temporary web session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhoneTrustLevel {
    #[default]
    Owner,
    /// Ephemeral QR-approved temporary browser session (`temporary_web_session`): strictly
    /// read-only scopes, non-extendable short TTL, instant remote revocation.
    #[serde(rename = "temporary_web_session")]
    TemporaryWeb,
}

/// Scope token syntax (`<domain>:<action>`, 1..=64 ASCII `[a-z0-9:_-]`, containing at least one `:`).
pub fn valid_scope(s: &str) -> bool {
    let b = s.as_bytes();
    (3..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[b.len() - 1] != b':'
        && b.contains(&b':')
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b':' | b'_' | b'-')
        })
}

fn scopes_ok(scopes: &[String]) -> bool {
    if scopes.len() > MAX_PHONE_SCOPES {
        return false;
    }
    let mut seen = std::collections::BTreeSet::new();
    scopes
        .iter()
        .all(|s| valid_scope(s) && seen.insert(s.as_str()))
}

pub(crate) fn read_opt_trust_level<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<PhoneTrustLevel>, D::Error> {
    PhoneTrustLevel::deserialize(d).map(Some)
}

pub(crate) fn write_opt_trust_level<S: Serializer>(
    v: &Option<PhoneTrustLevel>,
    s: S,
) -> Result<S::Ok, S::Error> {
    match v {
        Some(t) => t.serialize(s),
        None => Err(ser::Error::custom("invalid phone trust level")),
    }
}

pub(crate) fn read_opt_scopes<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let scopes =
        Vec::<String>::deserialize(d).map_err(|_| de::Error::custom("invalid phone scope list"))?;
    if scopes_ok(&scopes) {
        Ok(Some(scopes))
    } else {
        Err(de::Error::custom("invalid phone scope list"))
    }
}

pub(crate) fn write_opt_scopes<S: Serializer>(
    v: &Option<Vec<String>>,
    s: S,
) -> Result<S::Ok, S::Error> {
    match v {
        Some(scopes) if scopes_ok(scopes) => scopes.serialize(s),
        _ => Err(ser::Error::custom("invalid phone scope list")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds() {
        assert!(valid_id26("aaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert!(!valid_id26("aaaaaaaaaaaaaaaaaaaaaaaaa1"));
        assert!(valid_invite_id("0Fh_z1uKAGoODu_-"));
        assert!(!valid_invite_id("0Fh_z1uKAGoODu_"));
        assert!(valid_code("012345") && !valid_code("12345a"));
        assert!(
            valid_name("Jun's iPhone")
                && !valid_name(" x")
                && !valid_name("a\nb")
                && !valid_name("")
        );
        assert!(valid_platform("ios") && !valid_platform("iOS"));
        assert!(valid_qr("goat2-pair:abc") && !valid_qr("a b"));
        assert!(AUTH_STANDARD_CLIENT_SCOPES.iter().all(|s| valid_scope(s)));
        assert!(!valid_scope("no-colon") && !valid_scope(":lead") && !valid_scope("trail:"));
    }
}
