//! Strict URL scheme validation policy for `phone.openUrl`.

use std::collections::BTreeSet;

/// Maximum UTF-8 byte length permitted for a `phone.openUrl` target URL.
pub const MAX_OPEN_URL_BYTES: usize = 2048;

/// Default allowlisted URL schemes permitted by `phone.openUrl`.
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
/// Defaults strictly to `https:` and `http:`. Additional explicitly vetted schemes may be added
/// via [`Self::with_vetted_scheme`], but [`HARD_BLOCKED_URL_SCHEMES`] can never be admitted.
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
    /// Creates the default strict policy allowing only `https:` and `http:`.
    pub fn new() -> Self {
        Self {
            allowed_schemes: DEFAULT_ALLOWED_URL_SCHEMES
                .iter()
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

/// Strictly validates `raw` against `policy` before dispatching `phone.openUrl`.
///
/// Enforces:
/// - Non-empty, `<= MAX_OPEN_URL_BYTES`, zero ASCII control chars or embedded whitespace.
/// - Valid RFC 3986 scheme present in `policy` and never in [`HARD_BLOCKED_URL_SCHEMES`].
/// - For `http:` / `https:`: requires `://`, non-empty host without backslashes, and forbids
///   embedded `user:pass@` userinfo credentials.
pub fn validate_open_url(
    raw: &str,
    policy: &UrlOpenPolicy,
) -> Result<ValidatedOpenUrl, UrlValidationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(UrlValidationError::Empty);
    }
    if trimmed.len() > MAX_OPEN_URL_BYTES {
        return Err(UrlValidationError::TooLong);
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\0')
    {
        return Err(UrlValidationError::ControlOrWhitespace);
    }
    let Some((raw_scheme, rest)) = trimmed.split_once(':') else {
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
        if authority.is_empty() || authority.contains('\\') {
            return Err(UrlValidationError::MissingHost);
        }
        if authority.contains('@') {
            return Err(UrlValidationError::UserinfoNotAllowed);
        }
        let host_part = if authority.starts_with('[') {
            let Some(close_idx) = authority.find(']') else {
                return Err(UrlValidationError::MissingHost);
            };
            &authority[..=close_idx]
        } else {
            authority.split(':').next().unwrap_or_default()
        };
        if host_part.is_empty() || host_part == "." || host_part == ".." {
            return Err(UrlValidationError::MissingHost);
        }
        Some(host_part.to_ascii_lowercase())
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
