pub(super) use crate::text_util::decode_hex_pair;
use url::Url;

use super::prompt::{read_prompt, split_prompt};
use super::routes::route_segments_to_target;
use super::{AppLinkScheme, BlockedLinkReason, DeepLinkError, DeepLinkTarget, ParsedDeepLink};

/// Maximum accepted raw deep-link URL length in bytes, not counting the prompt of a thread link.
pub const MAX_DEEP_LINK_URL_BYTES: usize = 4096;

/// Maximum length of a single identifier segment (environment, thread, request, bot, etc.).
pub(super) const MAX_ID_SEGMENT_BYTES: usize = 256;

/// Allowlisted HTTPS universal-link hosts for GOAT 2.
pub const ALLOWED_UNIVERSAL_HOSTS: &[&str] = &[
    "app.trygoat.ai",
    "nightly.app.trygoat.ai",
    "trygoat.ai",
    "app.goat.si",
    "goat.si",
    "www.goat.si",
];

/// HTTPS hosts trusted for a Pen pairing link only, never for navigation.
pub const PEN_PAIRING_HOSTS: &[&str] = &["pair.goat.si", "goat2.app"];

pub(super) const DANGEROUS_SCHEMES: &[&str] = &[
    "javascript",
    "data",
    "vbscript",
    "file",
    "blob",
    "about",
    "filesystem",
];

const BLOCKED_APPROVAL_PREFIXES: &[&str] = &["approve", "mesh-join", "web-login"];

/// Whether `https://<host><path>` is where GOAT serves Pen pairing links (`…/pair?pen=<base64url>`).
pub fn is_https_pen_route(host: &str, path: &str) -> bool {
    let is = |known: &str| host.eq_ignore_ascii_case(known);
    let path = path.strip_suffix('/').unwrap_or(path);
    if path.is_empty() {
        return is("pair.goat.si");
    }
    (path.eq_ignore_ascii_case("/pair") || path.eq_ignore_ascii_case("/mobile/pair"))
        && ALLOWED_UNIVERSAL_HOSTS
            .iter()
            .chain(PEN_PAIRING_HOSTS)
            .any(|known| is(known))
}

/// Strictly parse and validate an incoming deep link or universal HTTPS link.
///
/// The free-text `prompt` of a thread link is checked apart from the rest of the URL. A prompt on any other link gets no
/// such exception: the whole URL must pass the strict checks, and the prompt is ignored.
pub fn parse_deep_link(raw_url: &str) -> Result<ParsedDeepLink, DeepLinkError> {
    if let Some(link) = split_prompt(raw_url)
        && let Ok(parsed) = parse_strict(&link.url)
        && matches!(parsed.target, DeepLinkTarget::Thread { .. })
    {
        return Ok(ParsedDeepLink {
            prompt: read_prompt(&link.prompt),
            ..parsed
        });
    }
    parse_strict(raw_url)
}

fn parse_strict(raw_url: &str) -> Result<ParsedDeepLink, DeepLinkError> {
    if raw_url.len() > MAX_DEEP_LINK_URL_BYTES {
        return Err(DeepLinkError::Malformed {
            reason: format!("URL exceeds maximum length of {MAX_DEEP_LINK_URL_BYTES} bytes"),
        });
    }

    // Reject Unicode/ASCII control characters (including CRLF, NUL, and C1 controls like U+0085)
    // before trimming so leading/trailing injected controls never silently pass.
    if contains_control_char(raw_url) || contains_encoded_control_char(raw_url) {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::UnsafeCharacters,
            detail: "URL contains forbidden control or CRLF characters".into(),
        });
    }

    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(DeepLinkError::Malformed {
            reason: "URL is empty".into(),
        });
    }

    if trimmed.contains('\\') || contains_encoded_backslash(trimmed) {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::PathTraversal,
            detail: "URL contains forbidden backslash path separator".into(),
        });
    }

    let raw_scheme = extract_raw_scheme(trimmed)?;
    let lower_scheme = raw_scheme.to_ascii_lowercase();

    if lower_scheme == "goat2-approve" {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::ExternalApprovalForbidden,
            detail: "external QR approval scheme is forbidden via OS deep links".into(),
        });
    }

    if DANGEROUS_SCHEMES.contains(&lower_scheme.as_str()) {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::DangerousScheme,
            detail: "dangerous URL scheme is forbidden".into(),
        });
    }

    let scheme = match lower_scheme.as_str() {
        "goat2" => AppLinkScheme::Goat2,
        "goat2-native" => AppLinkScheme::Goat2Native,
        "goat2-native-dev" => AppLinkScheme::Goat2NativeDev,
        "goat2-dev" => AppLinkScheme::Goat2Dev,
        "goat2-preview" => AppLinkScheme::Goat2Preview,
        "https" => AppLinkScheme::HttpsUniversal,
        _ => {
            return Err(DeepLinkError::Blocked {
                reason: BlockedLinkReason::UnsupportedScheme,
                detail: "URL scheme is not supported".into(),
            });
        }
    };

    // Require standard `scheme://...` authority syntax so opaque custom URIs cannot bypass checks.
    let after_colon = &trimmed[raw_scheme.len() + 1..];
    if !after_colon.starts_with("//") {
        return Err(DeepLinkError::Malformed {
            reason: "URL must use hierarchical `://` syntax".into(),
        });
    }

    // Reject path traversal sequences on the raw path/authority slice before `url::Url` normalizes
    // `..` away.
    let raw_before_query = after_colon.split(['?', '#']).next().unwrap_or(after_colon);
    check_raw_traversal(raw_before_query)?;

    let parsed = Url::parse(trimmed).map_err(|_| DeepLinkError::Malformed {
        reason: "URL syntax could not be parsed".into(),
    })?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "URL userinfo is forbidden".into(),
        });
    }

    let segments = extract_route_segments(scheme, &parsed)?;
    if segments.is_empty() {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "URL has no route target".into(),
        });
    }

    let head = segments[0].to_ascii_lowercase();
    if is_blocked_approval_route(&segments) {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::ExternalApprovalForbidden,
            detail: "external approval deep links are forbidden".into(),
        });
    }

    let target = route_segments_to_target(&head, &segments[1..], &parsed)?;
    Ok(ParsedDeepLink {
        scheme,
        target,
        prompt: None,
    })
}

pub(super) fn blocked(reason: BlockedLinkReason, detail: &str) -> DeepLinkError {
    DeepLinkError::Blocked {
        reason,
        detail: detail.into(),
    }
}

pub(super) fn malformed(reason: &str) -> DeepLinkError {
    DeepLinkError::Malformed {
        reason: reason.into(),
    }
}

pub(super) fn contains_control_char(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Reject residual percent-encoded traversal, separator, or control sequences (e.g. `%2e`, `%2f`,
/// `%5c`, `%00`, `%0d`, `%0a`) that survive one decoding pass due to double-encoding (`%252e%252e`).
pub(super) fn contains_dangerous_residual_escape(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'%'
            && let Some(decoded) = decode_hex_pair(bytes[i + 1], bytes[i + 2])
            && (decoded < 0x20 || decoded == 0x7F || matches!(decoded, b'.' | b'/' | b'\\' | b'%'))
        {
            return true;
        }
        i += 1;
    }
    false
}

pub(super) fn contains_encoded_control_char(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'%'
            && let Some(decoded) = decode_hex_pair(bytes[i + 1], bytes[i + 2])
            && (decoded < 0x20 || decoded == 0x7F)
        {
            return true;
        }
        i += 1;
    }
    false
}

pub(super) fn contains_encoded_backslash(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'%' && decode_hex_pair(bytes[i + 1], bytes[i + 2]) == Some(b'\\') {
            return true;
        }
        i += 1;
    }
    false
}

pub(super) fn extract_raw_scheme(s: &str) -> Result<&str, DeepLinkError> {
    let Some(colon_idx) = s.find(':') else {
        return Err(DeepLinkError::Malformed {
            reason: "URL is missing a scheme".into(),
        });
    };
    let scheme = &s[..colon_idx];
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return Err(DeepLinkError::Malformed {
            reason: "URL scheme is empty".into(),
        });
    };
    if !first.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return Err(DeepLinkError::Malformed {
            reason: "URL scheme contains invalid characters".into(),
        });
    }
    Ok(scheme)
}

fn check_raw_traversal(raw_authority_and_path: &str) -> Result<(), DeepLinkError> {
    let trimmed = raw_authority_and_path.trim_start_matches('/');
    for raw_seg in trimmed.split('/') {
        if raw_seg.is_empty() {
            continue;
        }
        let decoded = percent_decode_segment(raw_seg)?;
        if decoded == "."
            || decoded == ".."
            || decoded.contains('/')
            || decoded.contains('\\')
            || contains_dangerous_residual_escape(&decoded)
        {
            return Err(DeepLinkError::Blocked {
                reason: BlockedLinkReason::PathTraversal,
                detail: "URL path contains traversal or encoded separator segment".into(),
            });
        }
    }
    Ok(())
}

pub(super) fn percent_decode_segment(raw: &str) -> Result<String, DeepLinkError> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(DeepLinkError::Malformed {
                    reason: "incomplete percent-encoding sequence".into(),
                });
            }
            let Some(val) = decode_hex_pair(bytes[i + 1], bytes[i + 2]) else {
                return Err(DeepLinkError::Malformed {
                    reason: "invalid percent-encoding hex digits".into(),
                });
            };
            if val < 0x20 || val == 0x7F {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UnsafeCharacters,
                    detail: "percent-encoded control character is forbidden".into(),
                });
            }
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| DeepLinkError::Malformed {
        reason: "percent-decoded path segment is not valid UTF-8".into(),
    })?;
    if contains_control_char(&decoded) {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::UnsafeCharacters,
            detail: "percent-decoded segment contains Unicode control characters".into(),
        });
    }
    Ok(decoded)
}

fn extract_route_segments(
    scheme: AppLinkScheme,
    parsed: &Url,
) -> Result<Vec<String>, DeepLinkError> {
    let mut out = Vec::new();
    match scheme {
        AppLinkScheme::HttpsUniversal => {
            if parsed.port().is_some() {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UntrustedHost,
                    detail: "custom ports are forbidden on universal links".into(),
                });
            }
            let host = parsed
                .host_str()
                .map(str::to_ascii_lowercase)
                .ok_or_else(|| DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UntrustedHost,
                    detail: "universal link is missing a host".into(),
                })?;
            if is_https_pen_route(&host, parsed.path()) {
                return Ok(vec!["pair".into()]);
            }
            if !ALLOWED_UNIVERSAL_HOSTS.contains(&host.as_str()) {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UntrustedHost,
                    detail: "universal link host is not allowlisted".into(),
                });
            }
        }
        AppLinkScheme::Goat2
        | AppLinkScheme::Goat2Native
        | AppLinkScheme::Goat2NativeDev
        | AppLinkScheme::Goat2Dev
        | AppLinkScheme::Goat2Preview => {
            if parsed.port().is_some() {
                return Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::MalformedTarget,
                    detail: "custom ports are forbidden on app-scheme deep links".into(),
                });
            }
            if let Some(host) = parsed.host_str()
                && !host.is_empty()
            {
                let decoded_host = percent_decode_segment(host)?;
                validate_segment_safety(&decoded_host)?;
                out.push(decoded_host);
            }
        }
    }

    if let Some(raw_segments) = parsed.path_segments() {
        for raw_seg in raw_segments {
            if raw_seg.is_empty() {
                continue;
            }
            let decoded = percent_decode_segment(raw_seg)?;
            validate_segment_safety(&decoded)?;
            out.push(decoded);
        }
    }

    Ok(out)
}

pub(super) fn validate_segment_safety(segment: &str) -> Result<(), DeepLinkError> {
    if segment.is_empty() || segment.len() > MAX_ID_SEGMENT_BYTES {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            detail: "path segment length is invalid".into(),
        });
    }
    if contains_control_char(segment) {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::UnsafeCharacters,
            detail: "path segment contains control characters".into(),
        });
    }
    if segment == "."
        || segment == ".."
        || segment.contains('/')
        || segment.contains('\\')
        || contains_dangerous_residual_escape(segment)
    {
        return Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::PathTraversal,
            detail: "path segment contains traversal or encoded separator".into(),
        });
    }
    Ok(())
}

fn is_blocked_approval_route(segments: &[String]) -> bool {
    let Some(first) = segments.first() else {
        return false;
    };
    let head = first.to_ascii_lowercase();
    if BLOCKED_APPROVAL_PREFIXES.contains(&head.as_str()) {
        return true;
    }
    if let Some(pos) = segments.iter().position(|seg| seg == "--")
        && let Some(after) = segments.get(pos + 1)
    {
        let after_lower = after.to_ascii_lowercase();
        if BLOCKED_APPROVAL_PREFIXES.contains(&after_lower.as_str()) {
            return true;
        }
    }
    false
}
