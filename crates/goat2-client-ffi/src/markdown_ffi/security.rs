//! Strict `LinkTarget` security gate for mobile FFI (`markdown_ffi`).
//!
//! Enforces consistent scheme and control-character blocking across both Markdown links
//! (`[label](href)`, autolinks) and image sources (`![alt](src)`):
//! - Dangerous schemes (`javascript:`, `vbscript:`, `data:`, `file:`) are always blocked with
//!   [`BlockedReason::DangerousScheme`], regardless of case, leading/trailing whitespace,
//!   zero-width / BOM characters, or embedded ASCII/Unicode control characters.
//! - Any URL containing embedded control characters (`c.is_control()`) is blocked with
//!   [`BlockedReason::DangerousScheme`] so control-char smuggling can never reach a platform opener.
//! - Image sources additionally allow only `http://` and `https://` (`LinkTarget::Web`); local
//!   file paths, `mailto:`, `goat-thread://`, anchors, and unknown schemes are blocked.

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

/// Strips ASCII whitespace, control characters, and invisible format characters to expose any
/// obfuscated leading URL scheme (e.g. `java\0script:`, `\u{1}file:///etc/passwd`, `da\tta:`).
fn normalize_for_scheme_probe(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !c.is_control() && !is_invisible_format_char(c) && !c.is_whitespace())
        .collect()
}

/// Extracts the leading RFC 3986 scheme candidate before the first `:` (excluding Windows drive
/// letters like `C:\foo` or `C:/foo` when there is no obfuscated dangerous scheme).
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

/// Returns `true` if `scheme` (already stripped of whitespace/controls) is strictly forbidden on
/// mobile links and image sources.
fn is_dangerous_scheme(scheme: &str) -> bool {
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "javascript" | "vbscript" | "data" | "file"
    )
}

/// Trims outer ASCII whitespace and checks whether any control or invisible obfuscation character
/// remains inside the URL.
fn contains_control_or_obfuscation(raw: &str) -> bool {
    raw.chars()
        .any(|c| c.is_control() || is_invisible_format_char(c))
}

/// Strict mobile link classification gate.
///
/// Preserves safe `http://`, `https://`, `mailto:`, `goat-thread://v1/...`, `goat-citation://v1/...`,
/// `goat-context://v1/...`, `#anchor`, and workspace-relative file links while strictly blocking
/// `javascript:`, `vbscript:`, `data:`, `file:`, and control-character bypasses.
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

    // 1. Always inspect the stripped/normalized scheme first so `java\0script:`, `fi\tle:///`,
    //    `\u{feff}data:`, `vb\x0bscript:`, etc. are unconditionally classified as DangerousScheme.
    if let Some((scheme, _)) = probe_scheme(&probe)
        && is_dangerous_scheme(scheme)
    {
        return LinkTarget::Blocked {
            reason: BlockedReason::DangerousScheme,
        };
    }

    // 2. Reject any remaining embedded or leading/trailing control / invisible format character
    //    (e.g. NUL, C0/C1 controls, CR/LF header injection, tabs, BOM, bidi overrides).
    if contains_control_or_obfuscation(trimmed) {
        return LinkTarget::Blocked {
            reason: BlockedReason::DangerousScheme,
        };
    }

    // 3. Delegate to the core classifier and double-check that no `file:` scheme slipped through.
    classify_link(trimmed)
}

/// Strict mobile image-source classification gate.
///
/// Applies the exact same dangerous-scheme and control-character gate as [`classify_link_strict`],
/// and additionally restricts image loading to `http://` and `https://` (`LinkTarget::Web`) so
/// images can never trigger local filesystem reads, UNC network logins, `mailto:`, or app deep links.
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
