//! Strict `LinkTarget` security gate for mobile FFI (`markdown_ffi`).
//!
//! Enforces a single decoding and validation policy across both Markdown links (`[label](href)`,
//! autolinks) and image sources (`![alt](src)`):
//! - Dangerous schemes (`javascript:`, `vbscript:`, `data:`, `file:`) are always blocked with
//!   [`BlockedReason::DangerousScheme`], whether literal, mixed-case, whitespace/control/format
//!   obfuscated, or percent-encoded (e.g. `java%73cript:`, `file%3A///...`, `%6a%61...`).
//! - Raw or percent-encoded control / invisible obfuscation characters (`%00`..`%1F`, `%7F`, C0/C1,
//!   CR/LF, NUL, BOM, bidi overrides) are blocked both before and after core decoding so no
//!   classified [`LinkTarget`] field can ever contain control characters.
//! - `LinkTarget::Web` URLs are validated with [`url::Url::parse`] requiring a valid `http`/`https`
//!   scheme and non-empty host (matching GOAT 1's `new URL()` gate).
//! - Image sources allow only validated `LinkTarget::Web` destinations.

use goat2_client_markdown::{BlockedReason, LinkTarget, classify_link};

/// Returns `true` if `c` is an invisible formatting or zero-width character commonly used to
/// obfuscate URL schemes (BOM, zero-width space/joiners, bidi controls, soft hyphen).
fn is_invisible_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
    )
}

fn contains_control_or_obfuscation(raw: &str) -> bool {
    raw.chars()
        .any(|c| c.is_control() || is_invisible_format_char(c))
}

/// Decodes valid `%XX` byte sequences for security probing (non-UTF-8 bytes are mapped lossily so
/// control bytes like `%00` or `%0D` are always surfaced).
fn percent_decode_for_probe(s: &str) -> (String, bool) {
    if !s.contains('%') {
        return (s.to_owned(), false);
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut saw_encoded_control = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) = (
                bytes.get(i + 1).and_then(|&b| (b as char).to_digit(16)),
                bytes.get(i + 2).and_then(|&b| (b as char).to_digit(16)),
            )
        {
            let val = (h * 16 + l) as u8;
            if val < 0x20 || val == 0x7f {
                saw_encoded_control = true;
            }
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    (
        String::from_utf8_lossy(&out).into_owned(),
        saw_encoded_control,
    )
}

/// Strips whitespace, control characters, and invisible format characters to expose any obfuscated
/// leading URL scheme.
fn normalize_for_scheme_probe(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !c.is_control() && !is_invisible_format_char(c) && !c.is_whitespace())
        .collect()
}

fn probe_scheme(normalized: &str) -> Option<(&str, &str)> {
    let colon = normalized.find(':')?;
    let scheme = &normalized[..colon];
    let rest = &normalized[colon + 1..];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    {
        return None;
    }
    Some((scheme, rest))
}

fn is_dangerous_scheme(scheme: &str) -> bool {
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "javascript" | "vbscript" | "data" | "file"
    )
}

fn has_dangerous_scheme(candidate: &str) -> bool {
    let probe = normalize_for_scheme_probe(candidate);
    probe_scheme(&probe).is_some_and(|(scheme, _)| is_dangerous_scheme(scheme))
}

fn is_allowed_scheme(scheme: &str) -> bool {
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http"
            | "https"
            | "mailto"
            | "goat-thread"
            | "codex"
            | "t3-thread"
            | "goat-citation"
            | "t3-citation"
            | "goat-context"
            | "t3-context"
            | "goat-artifact"
    )
}

fn is_position_only_rest(rest: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit());
    if let Some((a, b)) = rest.split_once(':') {
        return digits(a) && digits(b);
    }
    if let Some((a, b)) = rest.split_once('-') {
        return digits(a) && digits(b);
    }
    digits(rest)
}

fn has_unsupported_decoded_scheme(candidate: &str) -> bool {
    let probe = normalize_for_scheme_probe(candidate);
    let Some((scheme, rest)) = probe_scheme(&probe) else {
        return false;
    };
    if is_dangerous_scheme(scheme) || is_allowed_scheme(scheme) {
        return false;
    }
    // Preserve Windows drive paths (`C:\foo`, `C:/foo`) and actual file positions (`main.rs:42`),
    // while still blocking encoded numeric schemes such as `tel%3A123` and `ftp%3A42`.
    if scheme.len() == 1 && (rest.starts_with('/') || rest.starts_with('\\')) {
        return false;
    }
    if !rest.starts_with("//")
        && is_position_only_rest(rest)
        && matches!(classify_link(&probe), LinkTarget::File { .. })
    {
        return false;
    }
    true
}

fn is_valid_http_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    // Require a real authority/host (rejects `https:`, `https://`, `http:/local`, `https:///x`).
    let after_scheme = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"))
        .or_else(|| {
            let lower = raw.get(..8).unwrap_or(raw).to_ascii_lowercase();
            if lower.starts_with("http://") {
                raw.get(7..)
            } else if lower.starts_with("https://") {
                raw.get(8..)
            } else {
                None
            }
        });
    let Some(rest) = after_scheme else {
        return false;
    };
    if rest.is_empty() || rest.starts_with(['/', '\\']) {
        return false;
    }
    parsed.host_str().is_some_and(|host| !host.is_empty())
}

/// Post-decode invariant check guaranteeing no control/invisible character, malformed Web URL, or
/// encoded dangerous scheme ever escapes classification.
fn enforce_post_decode_invariants(target: LinkTarget) -> LinkTarget {
    let dangerous = || LinkTarget::Blocked {
        reason: BlockedReason::DangerousScheme,
    };
    match target {
        LinkTarget::Web { url } => {
            if contains_control_or_obfuscation(&url) {
                return dangerous();
            }
            if !is_valid_http_url(&url) {
                return LinkTarget::Blocked {
                    reason: BlockedReason::UnsupportedScheme,
                };
            }
            LinkTarget::Web { url }
        }
        LinkTarget::Email { address } => {
            if address.is_empty() || contains_control_or_obfuscation(&address) {
                dangerous()
            } else {
                LinkTarget::Email { address }
            }
        }
        LinkTarget::Thread { thread_id } => {
            if contains_control_or_obfuscation(&thread_id) {
                dangerous()
            } else {
                LinkTarget::Thread { thread_id }
            }
        }
        LinkTarget::Citation { href } => {
            if contains_control_or_obfuscation(&href) {
                dangerous()
            } else {
                LinkTarget::Citation { href }
            }
        }
        LinkTarget::Context { href } => {
            if contains_control_or_obfuscation(&href) {
                dangerous()
            } else {
                LinkTarget::Context { href }
            }
        }
        LinkTarget::File {
            path,
            line,
            column,
            end_line,
            network,
        } => {
            if contains_control_or_obfuscation(&path) || has_dangerous_scheme(&path) {
                dangerous()
            } else {
                LinkTarget::File {
                    path,
                    line,
                    column,
                    end_line,
                    network,
                }
            }
        }
        LinkTarget::Anchor { fragment } => {
            if contains_control_or_obfuscation(&fragment) {
                dangerous()
            } else {
                LinkTarget::Anchor { fragment }
            }
        }
        LinkTarget::Relative { href } => {
            let (decoded, saw_ctrl) = percent_decode_for_probe(&href);
            if saw_ctrl
                || contains_control_or_obfuscation(&href)
                || contains_control_or_obfuscation(&decoded)
                || has_dangerous_scheme(&href)
                || has_dangerous_scheme(&decoded)
            {
                dangerous()
            } else if has_unsupported_decoded_scheme(&href)
                || has_unsupported_decoded_scheme(&decoded)
            {
                LinkTarget::Blocked {
                    reason: BlockedReason::UnsupportedScheme,
                }
            } else {
                LinkTarget::Relative { href }
            }
        }
        LinkTarget::Blocked { reason } => LinkTarget::Blocked { reason },
    }
}

/// Strict mobile link classification gate.
pub fn classify_link_strict(href: &str) -> LinkTarget {
    let trimmed = href.trim_matches(|c: char| c == ' ');
    if trimmed.is_empty() {
        return LinkTarget::Blocked {
            reason: BlockedReason::Empty,
        };
    }

    let probe = normalize_for_scheme_probe(trimmed);
    if probe.is_empty() {
        return LinkTarget::Blocked {
            reason: BlockedReason::Empty,
        };
    }

    // 1. Inspect both raw-normalized and percent-decoded forms for dangerous schemes and controls.
    let (decoded, saw_encoded_control) = percent_decode_for_probe(trimmed);
    if has_dangerous_scheme(trimmed) || has_dangerous_scheme(&decoded) {
        return LinkTarget::Blocked {
            reason: BlockedReason::DangerousScheme,
        };
    }

    // 2. Reject any raw or percent-encoded control / invisible format character.
    if saw_encoded_control
        || contains_control_or_obfuscation(trimmed)
        || contains_control_or_obfuscation(&decoded)
    {
        return LinkTarget::Blocked {
            reason: BlockedReason::DangerousScheme,
        };
    }

    // 3. Delegate to the core classifier and enforce post-decode invariants on every target field.
    enforce_post_decode_invariants(classify_link(trimmed))
}

/// Strict mobile image-source classification gate.
///
/// Applies the exact same dangerous-scheme, control-character, and URL-validity gate as
/// [`classify_link_strict`], and restricts image loading to valid `http://`/`https://` URLs.
pub fn classify_image_source_strict(src: &str) -> LinkTarget {
    match classify_link_strict(src) {
        LinkTarget::Web { url } => LinkTarget::Web { url },
        LinkTarget::Blocked { reason } => LinkTarget::Blocked { reason },
        LinkTarget::File { .. }
        | LinkTarget::Email { .. }
        | LinkTarget::Thread { .. }
        | LinkTarget::Citation { .. }
        | LinkTarget::Context { .. }
        | LinkTarget::Anchor { .. }
        | LinkTarget::Relative { .. } => LinkTarget::Blocked {
            reason: BlockedReason::UnsupportedScheme,
        },
    }
}
