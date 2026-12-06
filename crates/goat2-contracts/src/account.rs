//! Account, owner profile, and relay entitlement wire contracts.
//!
//! Every field is bounded and validated on both read and write. Validation errors
//! use fixed messages and never echo rejected values.

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

/// Maximum number of linked external identities on one [`OwnerProfile`].
pub const MAX_ACCOUNT_IDENTITIES: usize = 16;

/// Supported external identity providers for owner sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AccountProvider {
    Google,
    Github,
    Apple,
}

impl AccountProvider {
    /// Canonical lowercase wire name for this provider.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Github => "github",
            Self::Apple => "apple",
        }
    }
}

impl fmt::Display for AccountProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AccountProvider {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "google" => Ok(Self::Google),
            "github" => Ok(Self::Github),
            "apple" => Ok(Self::Apple),
            _ => Err("unsupported account provider; expected google, github, or apple"),
        }
    }
}

/// Service plan tier reflected by an [`EntitlementSnapshot`] or [`EarlyAccessRedeemResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EntitlementTier {
    Anonymous,
    Free,
    Pro,
    Ultra,
    Team,
    Enterprise,
}

impl EntitlementTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anonymous => "anonymous",
            Self::Free => "free",
            Self::Pro => "pro",
            Self::Ultra => "ultra",
            Self::Team => "team",
            Self::Enterprise => "enterprise",
        }
    }
}

impl fmt::Display for EntitlementTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lifecycle state of the local owner account session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AccountAuthStatus {
    Anonymous,
    SignedIn,
    Expired,
    Deleting,
}

impl AccountAuthStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Anonymous => "anonymous",
            Self::SignedIn => "signedIn",
            Self::Expired => "expired",
            Self::Deleting => "deleting",
        }
    }
}

impl fmt::Display for AccountAuthStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Early-access eligibility state of a signed-in account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EarlyAccessState {
    Waitlist,
    #[serde(alias = "early_access")]
    EarlyAccess,
    Active,
}

impl EarlyAccessState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waitlist => "waitlist",
            Self::EarlyAccess => "earlyAccess",
            Self::Active => "active",
        }
    }
}

impl fmt::Display for EarlyAccessState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Normalizes and validates an early-access invite code (`GOAT-XXXX-XXXX`, 4+4 ASCII alphanumerics).
pub fn normalize_early_access_code(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.len() != 14 {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    let b = upper.as_bytes();
    if &b[0..5] != b"GOAT-" || b[9] != b'-' {
        return None;
    }
    if !b[5..9].iter().all(u8::is_ascii_alphanumeric)
        || !b[10..14].iter().all(u8::is_ascii_alphanumeric)
    {
        return None;
    }
    Some(upper)
}

/// Reports whether `s` is already in canonical `GOAT-XXXX-XXXX` early-access code form.
pub fn valid_early_access_code(s: &str) -> bool {
    normalize_early_access_code(s).is_some_and(|norm| norm == s)
}

/// Identifier validation: 1..=128 ASCII chars starting with alphanumeric, followed by
/// alphanumeric or `._:-`.
pub(crate) fn valid_account_id(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=128).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b':'))
}

/// General bounded single-line printable text without control or line-separator chars.
pub(crate) fn valid_trimmed_text(s: &str, max_chars: usize) -> bool {
    let n = s.chars().count();
    (1..=max_chars).contains(&n)
        && s.trim_matches(crate::serde_util::is_ecmascript_whitespace) == s
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// Bounded email address check (trimmed, single-line, contains `@`, no whitespace or control chars).
fn valid_email(s: &str) -> bool {
    let n = s.chars().count();
    (3..=320).contains(&n)
        && s.trim_matches(crate::serde_util::is_ecmascript_whitespace) == s
        && !s
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
        && s.split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
}

/// Bounded HTTP(S) URL without control characters or surrounding whitespace.
pub(crate) fn valid_http_url(s: &str) -> bool {
    let n = s.chars().count();
    let lower = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    (1..=2048).contains(&n)
        && (lower.starts_with("https://") || lower.starts_with("http://"))
        && s.trim_matches(crate::serde_util::is_ecmascript_whitespace) == s
        && !s
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// UTC calendar month in `YYYY-MM` format (`01`..=`12`).
fn valid_month_utc(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 7 || b[4] != b'-' {
        return false;
    }
    if !b[0..4].iter().all(u8::is_ascii_digit) || !b[5..7].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    (1..=12).contains(&month)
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

checked_string!(account_id_str, valid_account_id, "account id");
checked_opt_string!(account_id_opt, valid_account_id, "account id");
checked_opt_string!(mesh_id_opt, valid_account_id, "mesh id");
checked_string!(
    provider_sub_str,
    |s: &str| valid_trimmed_text(s, 256),
    "provider subject"
);
checked_string!(
    display_name_str,
    |s: &str| valid_trimmed_text(s, 128),
    "display name"
);
checked_opt_string!(
    display_name_opt,
    |s: &str| valid_trimmed_text(s, 128),
    "display name"
);
checked_opt_string!(email_opt, valid_email, "email address");
checked_opt_string!(http_url_opt, valid_http_url, "url");
checked_string!(month_utc_str, valid_month_utc, "monthUtc");
checked_opt_string!(rfc3339_opt, crate::serde_util::is_rfc3339, "timestamp");
checked_string!(
    early_access_code_str,
    valid_early_access_code,
    "early-access invite code"
);
checked_string!(message_str, |s: &str| valid_trimmed_text(s, 512), "message");

mod identities_vec {
    use super::*;
    pub fn serialize<S: Serializer>(v: &[AccountIdentity], s: S) -> Result<S::Ok, S::Error> {
        if v.len() > MAX_ACCOUNT_IDENTITIES {
            return Err(ser::Error::custom("too many account identities"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<AccountIdentity>, D::Error> {
        let v = Vec::<AccountIdentity>::deserialize(d)?;
        if v.len() > MAX_ACCOUNT_IDENTITIES {
            return Err(de::Error::custom("too many account identities"));
        }
        Ok(v)
    }
}

/// One linked external OAuth/OIDC identity belonging to an [`OwnerProfile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountIdentity {
    pub provider: AccountProvider,
    #[serde(with = "provider_sub_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub provider_sub: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "email_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 3, max = 320))]
    pub email: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "display_name_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 128))]
    pub display_name: Option<String>,
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub linked_at: Option<String>,
}

/// Signed-in owner profile shared across devices and CLI status reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnerProfile {
    #[serde(with = "account_id_str")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub account_id: String,
    #[serde(with = "display_name_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 128))]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "email_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 3, max = 320))]
    pub email: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "http_url_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 2048))]
    pub avatar_url: Option<String>,
    #[serde(default, with = "identities_vec")]
    #[ts(as = "Vec<AccountIdentity>")]
    #[schemars(with = "Vec<AccountIdentity>", length(max = 16))]
    pub identities: Vec<AccountIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub updated_at: Option<String>,
}

/// Relay and control-plane entitlement snapshot for an account or anonymous node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EntitlementSnapshot {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "account_id_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub account_id: Option<String>,
    pub tier: EntitlementTier,
    pub relay_allowed: bool,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub monthly_cap_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub monthly_used_bytes: u64,
    #[serde(with = "month_utc_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", regex(pattern = r"^[0-9]{4}-(0[1-9]|1[0-2])$"))]
    pub month_utc: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub control_rate_bps: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub control_burst_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub issued_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub expires_at: Option<String>,
    pub verified: bool,
}

/// Complete local account and mesh-binding state exposed to UI and CLI consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountState {
    pub status: AccountAuthStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "account_id_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub profile: Option<OwnerProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "mesh_id_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        length(min = 1, max = 128),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
    )]
    pub mesh_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "http_url_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(min = 1, max = 2048))]
    pub login_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub bound_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub entitlement: Option<EntitlementSnapshot>,
    pub anonymous_mode: bool,
}

impl AccountState {
    /// Default signed-out anonymous state (direct-only mode, no account linked).
    pub fn anonymous() -> Self {
        Self {
            status: AccountAuthStatus::Anonymous,
            account_id: None,
            profile: None,
            mesh_id: None,
            login_url: None,
            bound_at: None,
            entitlement: None,
            anonymous_mode: true,
        }
    }
}

impl Default for AccountState {
    fn default() -> Self {
        Self::anonymous()
    }
}

/// Request payload to redeem a `GOAT-XXXX-XXXX` early-access invite code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EarlyAccessRedeemRequest {
    #[serde(with = "early_access_code_str")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 14, max = 14),
        regex(pattern = r"^GOAT-[A-Z0-9]{4}-[A-Z0-9]{4}$")
    )]
    pub code: String,
}

/// Outcome of redeeming an early-access invite code via CLI, daemon, or UI.
///
/// Split device slots follow the owner tier matrix:
/// - `free`: 3 hosts, 2 phones, 200 GiB/mo, `allow_proxy = false`
/// - `pro`: 15 hosts, 5 phones, 1000 GiB/mo, `allow_proxy = false`
/// - `ultra`: 100 hosts, unlimited phones (`None`), unlimited monthly cap (`None`), `allow_proxy = false`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EarlyAccessRedeemResult {
    pub status: EarlyAccessState,
    pub relay_allowed: bool,
    pub tier: EntitlementTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub max_hosts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub max_phones: Option<u32>,
    #[serde(default)]
    pub allow_proxy: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional = nullable, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub monthly_cap_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub redeemed_at: Option<String>,
    #[serde(with = "message_str")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 512))]
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::{
        EarlyAccessRedeemRequest, EarlyAccessRedeemResult, EarlyAccessState, EntitlementTier,
        normalize_early_access_code, valid_account_id, valid_early_access_code,
    };

    #[test]
    fn early_access_code_validation_and_serde_roundtrip() {
        assert_eq!(
            normalize_early_access_code("  goat-ab12-cd34 "),
            Some("GOAT-AB12-CD34".to_owned())
        );
        assert!(valid_early_access_code("GOAT-AB12-CD34"));
        assert!(!valid_early_access_code("goat-ab12-cd34"));
        assert_eq!(normalize_early_access_code("BAD-1234-5678"), None);
        assert_eq!(normalize_early_access_code("GOAT-123-4567"), None);
        assert_eq!(normalize_early_access_code("GOAT-1234-567!"), None);

        let req = EarlyAccessRedeemRequest {
            code: "GOAT-AB12-CD34".into(),
        };
        let encoded = serde_json::to_string(&req).unwrap();
        assert_eq!(
            serde_json::from_str::<EarlyAccessRedeemRequest>(&encoded).unwrap(),
            req
        );
        assert!(serde_json::from_str::<EarlyAccessRedeemRequest>(r#"{"code":"invalid"}"#).is_err());

        // Accept snake_case alias "early_access" from Go/Worker replies for Free tier.
        let free: EarlyAccessRedeemResult = serde_json::from_str(
            r#"{"status":"early_access","relayAllowed":true,"tier":"free","maxHosts":3,"maxPhones":2,"allowProxy":false,"monthlyCapBytes":214748364800,"message":"Early access unlocked"}"#,
        )
        .unwrap();
        assert_eq!(free.status, EarlyAccessState::EarlyAccess);
        assert_eq!(free.tier, EntitlementTier::Free);
        assert_eq!(free.max_hosts, Some(3));
        assert_eq!(free.max_phones, Some(2));
        assert!(!free.allow_proxy);
        assert_eq!(free.monthly_cap_bytes, Some(200 << 30));

        // Pro tier (15 hosts, 5 phones, 1000 GiB/mo).
        let pro: EarlyAccessRedeemResult = serde_json::from_str(
            r#"{"status":"active","relayAllowed":true,"tier":"pro","maxHosts":15,"maxPhones":5,"allowProxy":false,"monthlyCapBytes":1073741824000,"message":"Pro active"}"#,
        )
        .unwrap();
        assert_eq!(pro.tier, EntitlementTier::Pro);
        assert_eq!(pro.max_hosts, Some(15));
        assert_eq!(pro.max_phones, Some(5));
        assert!(!pro.allow_proxy);
        assert_eq!(pro.monthly_cap_bytes, Some(1000 << 30));

        // Ultra tier (100 hosts, unlimited phones, unlimited relay cap, allowProxy=false).
        let ultra: EarlyAccessRedeemResult = serde_json::from_str(
            r#"{"status":"early_access","relayAllowed":true,"tier":"ultra","maxHosts":100,"allowProxy":false,"message":"Ultra unlocked"}"#,
        )
        .unwrap();
        assert_eq!(ultra.tier, EntitlementTier::Ultra);
        assert_eq!(ultra.max_hosts, Some(100));
        assert_eq!(ultra.max_phones, None);
        assert!(!ultra.allow_proxy);
        assert_eq!(ultra.monthly_cap_bytes, None);
    }

    #[test]
    fn valid_account_id_matches_canonical_pattern() {
        // Valid examples matching ^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$
        assert!(valid_account_id("a"));
        assert!(valid_account_id("9"));
        assert!(valid_account_id("acct_01JABC-123.4:sub"));
        assert!(valid_account_id(&"a".repeat(128)));

        // Invalid examples: empty, >128 chars, bad leading char, disallowed ASCII/Unicode
        assert!(!valid_account_id(""));
        assert!(!valid_account_id(&"a".repeat(129)));
        assert!(!valid_account_id(".acct"));
        assert!(!valid_account_id("-acct"));
        assert!(!valid_account_id("_acct"));
        assert!(!valid_account_id(":acct"));
        assert!(!valid_account_id("owner@example.com"));
        assert!(!valid_account_id("acct/1"));
        assert!(!valid_account_id("acct 1"));
        assert!(!valid_account_id("acct\n1"));
        assert!(!valid_account_id("acct\u{00e9}"));
    }
}
