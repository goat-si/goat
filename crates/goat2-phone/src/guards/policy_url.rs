//! Strict URL scheme validation policy for `phone.openUrl`.

use std::collections::BTreeSet;

use super::super::{GOAT_APP_LINKS, goat_link_apps, is_goat_link_rest};

/// Maximum UTF-8 byte length permitted for a `phone.openUrl` target URL.
pub const MAX_OPEN_URL_BYTES: usize = 2048;

/// Web schemes `phone.openUrl` permits by default, beside the [`GOAT_APP_LINKS`].
pub const DEFAULT_ALLOWED_URL_SCHEMES: &[&str] = &["https", "http"];

/// Schemes that are ALWAYS rejected fail-closed regardless of host configuration:
/// executable/script schemes, local file/intent/settings bridges, telephony/messaging
/// actions, and payment/banking deep-link schemes.
pub const HARD_BLOCKED_URL_SCHEMES: &[&str] = &[
    "file",
    "javascript",
    "vbscript",
    "data",
    "blob",
    "about",
    "intent",
    "android-app",
    "content",
    "tel",
    "telprompt",
    "sms",
    "smsto",
    "mms",
    "mmsto",
    "mailto",
    "facetime",
    "facetime-audio",
    "callto",
    "itms",
    "itms-apps",
    "itms-services",
    "prefs",
    "app-prefs",
    "app-settings",
    "settings",
    "shortcuts",
    "workflow",
    "cydia",
    "ftp",
    "sftp",
    "ssh",
    "adb",
    "market",
    "alipays",
    "alipay",
    "weixin",
    "wechat",
    "upwrp",
    "unionpay",
    "cmbmobilebank",
    "icbc",
    "ccb",
    "boc",
    "abchina",
    "toss",
    "supertoss",
    "kakaopay",
    "kakaobank",
];

/// Host-configurable allowlist policy for `phone.openUrl`.
///
/// Defaults strictly to `https:`, `http:` and the schemes of GOAT's own apps ([`GOAT_APP_LINKS`]).
/// Additional explicitly vetted schemes may be added via [`Self::with_vetted_scheme`], but
/// [`HARD_BLOCKED_URL_SCHEMES`] can never be admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlOpenPolicy {
    allowed_schemes: BTreeSet<String>,
}

impl Default for UrlOpenPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl UrlOpenPolicy {
    /// Creates the default strict policy: `https:`, `http:` and [`GOAT_APP_LINKS`].
    pub fn new() -> Self {
        Self {
            allowed_schemes: DEFAULT_ALLOWED_URL_SCHEMES
                .iter()
                .chain(GOAT_APP_LINKS.iter().map(|(scheme, _)| scheme))
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }

    /// Adds a vetted custom scheme if syntactically valid per RFC 3986 and not in
    /// [`HARD_BLOCKED_URL_SCHEMES`]. Hard-blocked schemes are silently ignored (fail-closed).
    pub fn with_vetted_scheme(mut self, scheme: &str) -> Self {
        if let Some(norm) = normalize_rfc3986_scheme(scheme)
            && !is_hard_blocked_scheme(&norm)
        {
            self.allowed_schemes.insert(norm);
        }
        self
    }

    /// Returns `true` when `scheme` is permitted by this policy and not hard-blocked.
    pub fn allows_scheme(&self, scheme: &str) -> bool {
        let norm = scheme.trim().to_ascii_lowercase();
        !norm.is_empty() && !is_hard_blocked_scheme(&norm) && self.allowed_schemes.contains(&norm)
    }
}

/// Structured reason why `phone.openUrl` rejected a URL before sending anything to the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlValidationError {
    Empty,
    TooLong,
    ControlOrWhitespace,
    MissingScheme,
    InvalidScheme,
    BlockedScheme { scheme: String },
    MissingHost,
    UserinfoNotAllowed,
}

impl UrlValidationError {
    /// Canonical static refusal code for wire/engine error reporting.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::BlockedScheme { .. } => "blocked_url_scheme",
            Self::Empty
            | Self::TooLong
            | Self::ControlOrWhitespace
            | Self::MissingScheme
            | Self::InvalidScheme
            | Self::MissingHost
            | Self::UserinfoNotAllowed => "invalid_url",
        }
    }
}

/// Validated URL components produced by [`validate_open_url`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedOpenUrl {
    pub normalized: String,
    pub scheme: String,
    pub host: Option<String>,
}

/// Returns `true` when `scheme` is in [`HARD_BLOCKED_URL_SCHEMES`].
pub fn is_hard_blocked_scheme(scheme: &str) -> bool {
    let norm = scheme.trim().to_ascii_lowercase();
    HARD_BLOCKED_URL_SCHEMES.contains(&norm.as_str())
}

fn normalize_rfc3986_scheme(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let mut bytes = trimmed.bytes();
    let first = bytes.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

/// Returns `true` if `ch` is an invisible Unicode format / BiDi control character (`Cf` / zero-width
/// / directional override) that could disguise or split URL hostnames or schemes.
fn is_invisible_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

fn validate_port(port_str: &str) -> Result<(), UrlValidationError> {
    if port_str.is_empty() || port_str.len() > 5 || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(UrlValidationError::MissingHost);
    }
    match port_str.parse::<u16>() {
        Ok(port) if port > 0 => Ok(()),
        _ => Err(UrlValidationError::MissingHost),
    }
}

fn validate_authority(authority: &str) -> Result<String, UrlValidationError> {
    if authority.is_empty() || authority.contains('\\') {
        return Err(UrlValidationError::MissingHost);
    }
    if authority.contains('@') {
        return Err(UrlValidationError::UserinfoNotAllowed);
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6_lit, tail)) = after_open.split_once(']') else {
            return Err(UrlValidationError::MissingHost);
        };
        if ipv6_lit.is_empty() || ipv6_lit.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(UrlValidationError::MissingHost);
        }
        if !tail.is_empty() {
            let Some(port_str) = tail.strip_prefix(':') else {
                return Err(UrlValidationError::MissingHost);
            };
            validate_port(port_str)?;
        }
        return Ok(format!("[{}]", ipv6_lit.to_ascii_lowercase()));
    }
    if authority.contains('[') || authority.contains(']') {
        return Err(UrlValidationError::MissingHost);
    }
    let (host_part, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(port_str) = port_opt {
        validate_port(port_str)?;
    }
    if host_part.is_empty() || host_part == "." || host_part == ".." {
        return Err(UrlValidationError::MissingHost);
    }
    Ok(host_part.to_ascii_lowercase())
}

/// Strictly validates `raw` against `policy` before dispatching `phone.openUrl`.
///
/// Enforces:
/// - Non-empty, `<= MAX_OPEN_URL_BYTES`, zero control chars, whitespace (including leading/trailing
///   `\r\n\t `), or invisible/BiDi Unicode format characters.
/// - Valid RFC 3986 scheme present in `policy` and never in [`HARD_BLOCKED_URL_SCHEMES`].
/// - For `http:` / `https:`: requires `://`, non-empty host (strict IPv6 `[...]` and numeric
///   `1..=65535` port validation) without backslashes, and forbids embedded `user:pass@` userinfo.
/// - For [`GOAT_APP_LINKS`]: requires `scheme://name` with a plain name, and URL characters only.
pub fn validate_open_url(
    raw: &str,
    policy: &UrlOpenPolicy,
) -> Result<ValidatedOpenUrl, UrlValidationError> {
    if raw.is_empty() {
        return Err(UrlValidationError::Empty);
    }
    if raw.len() > MAX_OPEN_URL_BYTES {
        return Err(UrlValidationError::TooLong);
    }
    if raw
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\0' || is_invisible_format_char(c))
    {
        return Err(UrlValidationError::ControlOrWhitespace);
    }
    let Some((raw_scheme, rest)) = raw.split_once(':') else {
        return Err(UrlValidationError::MissingScheme);
    };
    let Some(scheme) = normalize_rfc3986_scheme(raw_scheme) else {
        return Err(UrlValidationError::InvalidScheme);
    };
    if !policy.allows_scheme(&scheme) {
        return Err(UrlValidationError::BlockedScheme { scheme });
    }
    let host = if scheme == "http" || scheme == "https" {
        let Some(after_slashes) = rest.strip_prefix("//") else {
            return Err(UrlValidationError::MissingHost);
        };
        let authority_end = after_slashes
            .find(['/', '?', '#'])
            .unwrap_or(after_slashes.len());
        let authority = &after_slashes[..authority_end];
        Some(validate_authority(authority)?)
    } else if goat_link_apps(&scheme).is_some() {
        if !is_goat_link_rest(rest) {
            return Err(UrlValidationError::MissingHost);
        }
        None
    } else {
        if rest.is_empty() || rest.contains('\\') {
            return Err(UrlValidationError::MissingHost);
        }
        None
    };

    Ok(ValidatedOpenUrl {
        normalized: format!("{scheme}:{rest}"),
        scheme,
        host,
    })
}
