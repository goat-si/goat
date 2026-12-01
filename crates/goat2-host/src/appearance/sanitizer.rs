//! Strict CSS and theme color sanitizer enforcing all 7 canonical rejection codes:
//! - `AGENT_THEME_DISABLED`
//! - `CSS_TOO_LARGE`
//! - `CSS_PARSE_ERROR`
//! - `DISALLOWED_RESOURCE_URL`
//! - `DISALLOWED_SELECTOR`
//! - `PROTECTED_UI_HIDDEN`
//! - `NEEDS_CONTRAST_LOW`

use std::collections::BTreeMap;

use goat2_contracts::{
    AppearanceThemeColors, CssSanitizerErrorCode, CssSanitizerRejection, THEME_CSS_MAX_BYTES,
};

const MIN_TEXT_CONTRAST: f64 = 4.5;
const MIN_ACCENT_CONTRAST: f64 = 3.0;
const MIN_PROTECTED_OPACITY: f64 = 0.1;

/// Enforces the host-level `enableAgentThemeWrites` policy toggle.
pub fn ensure_agent_theme_writes_enabled(enabled: bool) -> Result<(), CssSanitizerRejection> {
    if enabled {
        Ok(())
    } else {
        Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::AgentThemeDisabled,
            "Agent theme writes are disabled on this host.",
            Some(
                "Enable \"Agent theme changes\" in Settings > Appearance to allow agent theme updates."
                    .to_owned(),
            ),
        ))
    }
}

/// Validates a machine accent color string (`#rgb`, `#rrggbb`, `rgb(...)`, `hsl(...)`, `oklch(...)`).
pub fn validate_machine_color(raw: &str) -> Result<String, CssSanitizerRejection> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid machine accent color.",
            Some("Provide a valid CSS color up to 64 characters.".to_owned()),
        ));
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
        || trimmed.contains([';', '{', '}', '\\', '"', '\'', '<', '>'])
    {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Machine accent color contains disallowed characters.",
            None,
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("url(") || lower.contains("expression(") {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedResourceUrl,
            "Machine accent color must not reference external resources.",
            None,
        ));
    }
    let parsed = parse_css_color(trimmed).ok_or_else(|| {
        CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Unsupported machine accent color format.",
            Some("Use #rgb, #rrggbb, rgb(...), hsl(...), or oklch(...).".to_owned()),
        )
    })?;
    if parsed.a <= 0.0 {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Machine accent color cannot be fully transparent.",
            None,
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates a map of semantic theme color roles for syntax safety and WCAG contrast ratios.
pub fn validate_theme_colors(colors: &AppearanceThemeColors) -> Result<(), CssSanitizerRejection> {
    let mut parsed: BTreeMap<&str, Rgba> = BTreeMap::new();
    for (role, value) in colors {
        if role.trim().is_empty()
            || !role
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Invalid theme color role name.",
                Some(role.clone()),
            ));
        }
        let trimmed = value.trim();
        let lower = decode_css_escapes(trimmed).to_ascii_lowercase();
        if lower.contains("url(") || lower.contains("expression(") || lower.contains("image-set(") {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::DisallowedResourceUrl,
                "Theme color values must not reference URLs or expressions.",
                Some(role.clone()),
            ));
        }
        if trimmed.contains([';', '{', '}', '<', '>']) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Theme color value contains invalid syntax.",
                Some(role.clone()),
            ));
        }
        let rgba = parse_css_color(trimmed).ok_or_else(|| {
            CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Unparseable theme color value.",
                Some(format!("{role}: {trimmed}")),
            )
        })?;
        parsed.insert(role.as_str(), rgba);
    }

    const TEXT_PAIRS: &[(&str, &str)] = &[
        ("canvas", "text"),
        ("surface", "text"),
        ("messageSurface", "messageForeground"),
        ("sidebar", "sidebarForeground"),
        ("codeBackground", "codeForeground"),
    ];
    for &(bg_key, fg_key) in TEXT_PAIRS {
        if let (Some(&bg), Some(&fg)) = (parsed.get(bg_key), parsed.get(fg_key)) {
            check_pair_contrast(bg_key, bg, fg_key, fg, MIN_TEXT_CONTRAST)?;
        }
    }
    if let (Some(&bg), Some(&fg)) = (parsed.get("accent"), parsed.get("accentForeground")) {
        check_pair_contrast("accent", bg, "accentForeground", fg, MIN_ACCENT_CONTRAST)?;
    }

    Ok(())
}

/// Validates and sanitizes custom CSS for an environment theme.
/// Returns the comment-stripped sanitized CSS on success or a structured [CssSanitizerRejection].
pub fn sanitize_css(input: &str) -> Result<String, CssSanitizerRejection> {
    if input.len() > THEME_CSS_MAX_BYTES {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssTooLarge,
            "Theme CSS exceeds the maximum allowed size.",
            Some(format!(
                "{} bytes exceeds limit of {} bytes",
                input.len(),
                THEME_CSS_MAX_BYTES
            )),
        ));
    }
    if input.bytes().any(|b| b == 0) {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Theme CSS must not contain NUL bytes.",
            None,
        ));
    }

    // Reject HTML/tag breakouts anywhere in raw input.
    let raw_lower = input.to_ascii_lowercase();
    for forbidden in ["<style", "</style", "<script", "</script", "<!--", "-->"] {
        if raw_lower.contains(forbidden) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Theme CSS must not contain HTML or style tags.",
                Some(forbidden.to_owned()),
            ));
        }
    }

    // Strip comments and validate balanced quotes, comments, and brackets.
    let stripped = strip_comments_and_validate_lexical(input)?;
    let stripped_compact = strip_comments_compact(input)?;

    // Reject stray `<` HTML tags outside quoted strings.
    if has_unquoted_html_tag(&stripped) {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Theme CSS must not contain HTML tags.",
            None,
        ));
    }

    // Check legacy execution primitives and resource URLs on decoded CSS text.
    check_disallowed_primitives_and_urls(&stripped)?;
    check_disallowed_primitives_and_urls(&stripped_compact)?;

    // Parse and validate every rule and nested at-rule.
    parse_and_validate_stylesheet(&stripped, 0)?;

    Ok(stripped.trim().to_owned())
}

fn strip_comments_and_validate_lexical(input: &str) -> Result<String, CssSanitizerRejection> {
    strip_comments_impl(input, true)
}

fn strip_comments_compact(input: &str) -> Result<String, CssSanitizerRejection> {
    strip_comments_impl(input, false)
}

fn strip_comments_impl(
    input: &str,
    replace_with_space: bool,
) -> Result<String, CssSanitizerRejection> {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_quote: Option<u8> = None;
    let mut stack: Vec<u8> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                if i + 1 >= bytes.len() {
                    return Err(CssSanitizerRejection::new(
                        CssSanitizerErrorCode::CssParseError,
                        "Unterminated escape sequence in string literal.",
                        None,
                    ));
                }
                let ch = input[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
                let next_ch = input[i..].chars().next().unwrap();
                out.push(next_ch);
                i += next_ch.len_utf8();
                continue;
            }
            if b == b'\n' || b == b'\r' {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unclosed string literal before newline.",
                    None,
                ));
            }
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            if b == q {
                in_quote = None;
            }
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unclosed CSS comment.",
                    None,
                ));
            }
            if replace_with_space {
                out.push(' ');
            }
            continue;
        }

        if b == b'\\' {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            if i < bytes.len() {
                let next_ch = input[i..].chars().next().unwrap();
                out.push(next_ch);
                i += next_ch.len_utf8();
            }
            continue;
        }

        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }

        match b {
            b'{' | b'[' | b'(' => stack.push(b),
            b'}' if stack.pop() != Some(b'{') => {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unbalanced closing brace `}`.",
                    None,
                ));
            }
            b']' if stack.pop() != Some(b'[') => {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unbalanced closing bracket `]`.",
                    None,
                ));
            }
            b')' if stack.pop() != Some(b'(') => {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unbalanced closing parenthesis `)`.",
                    None,
                ));
            }
            _ => {}
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    if in_quote.is_some() {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Unclosed string literal.",
            None,
        ));
    }
    if !stack.is_empty() {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Unclosed block or delimiter in CSS.",
            None,
        ));
    }

    Ok(out)
}

fn has_unquoted_html_tag(css: &str) -> bool {
    let bytes = css.as_bytes();
    let mut i = 0;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'<'
            && i + 1 < bytes.len()
            && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'/' || bytes[i + 1] == b'!')
        {
            return true;
        }
        i += 1;
    }
    false
}

/// Decodes CSS `\hex` and `\char` escape sequences per CSS Syntax Level 3.
pub fn decode_css_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            i += 1;
            if chars[i].is_ascii_hexdigit() {
                let mut hex = String::new();
                while i < chars.len() && hex.len() < 6 && chars[i].is_ascii_hexdigit() {
                    hex.push(chars[i]);
                    i += 1;
                }
                // Consume one optional trailing whitespace after hex escape.
                if i < chars.len() {
                    if chars[i] == '\r' && i + 1 < chars.len() && chars[i + 1] == '\n' {
                        i += 2;
                    } else if matches!(chars[i], ' ' | '\t' | '\n' | '\r' | '\x0c') {
                        i += 1;
                    }
                }
                let code = u32::from_str_radix(&hex, 16).unwrap_or(0xFFFD);
                let decoded = if code == 0 || code > 0x10_FFFF {
                    '\u{FFFD}'
                } else {
                    char::from_u32(code).unwrap_or('\u{FFFD}')
                };
                out.push(decoded);
            } else {
                out.push(chars[i]);
                i += 1;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn check_disallowed_primitives_and_urls(css: &str) -> Result<(), CssSanitizerRejection> {
    let decoded = decode_css_escapes(css);
    let lower = decoded.to_ascii_lowercase();

    // Legacy CSS script/binding execution primitives.
    if contains_ident_followed_by(&lower, "expression", '(')
        || contains_ident_followed_by(&lower, "-moz-binding", ':')
        || contains_ident_followed_by(&lower, "behavior", ':')
    {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedResourceUrl,
            "Disallowed CSS execution or binding primitive.",
            None,
        ));
    }

    // Scan functional resource references: url(...), src(...), image-set(...).
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let is_ident_start = bytes[i].is_ascii_alphabetic() || bytes[i] == b'-' || bytes[i] == b'_';
        if is_ident_start {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
            {
                i += 1;
            }
            let ident = &lower[start..i];
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                let prev_ok = start == 0
                    || !(bytes[start - 1].is_ascii_alphanumeric()
                        || bytes[start - 1] == b'-'
                        || bytes[start - 1] == b'_');
                if prev_ok && matches!(ident, "url" | "src" | "image-set") {
                    let close = find_matching_paren(&decoded, j).ok_or_else(|| {
                        CssSanitizerRejection::new(
                            CssSanitizerErrorCode::CssParseError,
                            "Unclosed resource function.",
                            None,
                        )
                    })?;
                    let inner = &decoded[j + 1..close];
                    if ident == "image-set" {
                        validate_image_set_args(inner)?;
                    } else {
                        validate_resource_url(inner)?;
                    }
                    i = close + 1;
                    continue;
                }
            }
        } else {
            i += 1;
        }
    }

    Ok(())
}

fn contains_ident_followed_by(lower: &str, ident: &str, ch: char) -> bool {
    let bytes = lower.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(ident) {
        let pos = search_from + rel;
        let prev_ok = pos == 0
            || !(bytes[pos - 1].is_ascii_alphanumeric()
                || bytes[pos - 1] == b'-'
                || bytes[pos - 1] == b'_');
        let mut after = pos + ident.len();
        while after < bytes.len() && bytes[after].is_ascii_whitespace() {
            after += 1;
        }
        if prev_ok && after < bytes.len() && bytes[after] as char == ch {
            return true;
        }
        search_from = pos + ident.len();
    }
    false
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = open_idx;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
        } else if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn validate_image_set_args(inner: &str) -> Result<(), CssSanitizerRejection> {
    for part in split_top_level(inner, ',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Extract leading quoted string or url(...) token.
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("url(") {
            let offset = trimmed.len() - rest.len() - 1;
            let close = find_matching_paren(trimmed, offset).ok_or_else(|| {
                CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unclosed url() inside image-set().",
                    None,
                )
            })?;
            validate_resource_url(&trimmed[offset + 1..close])?;
        } else if trimmed.starts_with('"') || trimmed.starts_with('\'') {
            let q = trimmed.as_bytes()[0];
            let end = trimmed[1..]
                .find(q as char)
                .map(|idx| idx + 1)
                .ok_or_else(|| {
                    CssSanitizerRejection::new(
                        CssSanitizerErrorCode::CssParseError,
                        "Unclosed string inside image-set().",
                        None,
                    )
                })?;
            validate_resource_url(&trimmed[..=end])?;
        } else {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::DisallowedResourceUrl,
                "Disallowed image-set() source.",
                Some(trimmed.to_owned()),
            ));
        }
    }
    Ok(())
}

fn validate_resource_url(raw_arg: &str) -> Result<(), CssSanitizerRejection> {
    let trimmed = raw_arg.trim();
    let unquoted = if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    let decoded = decode_css_escapes(unquoted);
    let url = decoded.trim();
    let lower = url.to_ascii_lowercase();

    for forbidden in [
        "http:",
        "https:",
        "//",
        "data:",
        "javascript:",
        "vbscript:",
        "file:",
        "blob:",
        "ftp:",
        "about:",
    ] {
        if lower.starts_with(forbidden) || lower.contains(forbidden) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::DisallowedResourceUrl,
                "Only local /api/assets/ resource URLs are allowed in theme CSS.",
                Some(url.to_owned()),
            ));
        }
    }

    if !url.starts_with("/api/assets/") || url.len() <= "/api/assets/".len() {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedResourceUrl,
            "Only local /api/assets/ resource URLs are allowed in theme CSS.",
            Some(url.to_owned()),
        ));
    }

    let suffix = &url["/api/assets/".len()..];
    if suffix.contains("..")
        || suffix.contains('\\')
        || suffix.contains("//")
        || suffix.contains(':')
        || suffix.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || lower.contains("%2e%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedResourceUrl,
            "Disallowed path in local asset URL.",
            Some(url.to_owned()),
        ));
    }

    Ok(())
}

fn parse_and_validate_stylesheet(css: &str, depth: usize) -> Result<(), CssSanitizerRejection> {
    if depth > 4 {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "CSS nesting depth exceeds limit.",
            None,
        ));
    }

    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'@' {
            let start = i;
            let (prelude, terminator, next_idx) = scan_prelude(css, i)?;
            let at_header = prelude.trim();
            let decoded_header = decode_css_escapes(at_header);
            let at_name = decoded_header
                .strip_prefix('@')
                .unwrap_or("")
                .split(|c: char| c.is_ascii_whitespace() || c == '(')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let at_condition = decoded_header
                .strip_prefix('@')
                .unwrap_or("")
                .get(at_name.len()..)
                .unwrap_or("")
                .trim();

            if terminator != b'{' {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    format!("At-rule @{at_name} is not allowed in theme CSS."),
                    Some(css[start..next_idx.min(css.len())].trim().to_owned()),
                ));
            }
            let close_brace = find_matching_brace(css, next_idx - 1).ok_or_else(|| {
                CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unclosed at-rule block.",
                    None,
                )
            })?;
            let inner = &css[next_idx..close_brace];
            match at_name.as_str() {
                "media" => {
                    validate_media_query(at_condition)?;
                    parse_and_validate_stylesheet(inner, depth + 1)?;
                }
                "supports" => {
                    validate_supports_query(at_condition)?;
                    parse_and_validate_stylesheet(inner, depth + 1)?;
                }
                _ => {
                    return Err(CssSanitizerRejection::new(
                        CssSanitizerErrorCode::CssParseError,
                        format!("At-rule @{at_name} is not allowed in theme CSS."),
                        None,
                    ));
                }
            }
            i = close_brace + 1;
            continue;
        }

        // Qualified rule: <selectors> { <declarations> }
        let (prelude, terminator, next_idx) = scan_prelude(css, i)?;
        if terminator != b'{' {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Expected `{` after CSS selector.",
                Some(prelude.trim().to_owned()),
            ));
        }
        let close_brace = find_matching_brace(css, next_idx - 1).ok_or_else(|| {
            CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Unclosed rule block.",
                None,
            )
        })?;
        let selector_list = prelude.trim();
        if selector_list.is_empty() {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Empty CSS selector.",
                None,
            ));
        }
        let body = &css[next_idx..close_brace];
        let declarations = parse_declarations(body)?;
        validate_rule(selector_list, &declarations)?;
        i = close_brace + 1;
    }

    Ok(())
}

fn scan_prelude(css: &str, start: usize) -> Result<(&str, u8, usize), CssSanitizerRejection> {
    let bytes = css.as_bytes();
    let mut i = start;
    let mut in_quote: Option<u8> = None;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\\' {
            i += 2;
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'{' | b';' if paren_depth == 0 && bracket_depth == 0 => {
                return Ok((&css[start..i], b, i + 1));
            }
            _ => {}
        }
        i += 1;
    }
    Err(CssSanitizerRejection::new(
        CssSanitizerErrorCode::CssParseError,
        "Unexpected end of CSS statement.",
        None,
    ))
}

fn find_matching_brace(css: &str, open_idx: usize) -> Option<usize> {
    let bytes = css.as_bytes();
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = open_idx;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\\' {
            i += 2;
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn validate_media_query(query: &str) -> Result<(), CssSanitizerRejection> {
    if query.is_empty() {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Empty @media query.",
            None,
        ));
    }
    let lower = query.to_ascii_lowercase();
    // Allow standard responsive and user-preference media queries only.
    const ALLOWED_KEYWORDS: &[&str] = &[
        "screen",
        "all",
        "and",
        "not",
        "only",
        "or",
        "prefers-color-scheme",
        "prefers-reduced-motion",
        "prefers-contrast",
        "dark",
        "light",
        "reduce",
        "no-preference",
        "more",
        "less",
        "high",
        "custom",
        "forced-colors",
        "active",
        "none",
        "min-width",
        "max-width",
        "min-height",
        "max-height",
        "hover",
        "pointer",
        "fine",
        "coarse",
    ];
    for token in lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if token.is_empty() {
            continue;
        }
        if token.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        if !ALLOWED_KEYWORDS.contains(&token) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Unsupported @media query feature.",
                Some(token.to_owned()),
            ));
        }
    }
    Ok(())
}

fn validate_supports_query(query: &str) -> Result<(), CssSanitizerRejection> {
    if query.is_empty() || !query.contains('(') || !query.contains(':') {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Invalid @supports condition.",
            None,
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct Declaration {
    property: String,
    value: String,
}

fn parse_declarations(body: &str) -> Result<Vec<Declaration>, CssSanitizerRejection> {
    if body.contains('{') || body.contains('}') {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Nested blocks inside CSS declaration lists are not supported.",
            None,
        ));
    }
    let mut decls = Vec::new();
    for raw in split_top_level(body, ';') {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('@') {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "At-rules are not allowed inside declaration blocks.",
                Some(trimmed.to_owned()),
            ));
        }
        let Some((prop_raw, val_raw)) = trimmed.split_once(':') else {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Malformed CSS declaration without `:`.",
                Some(trimmed.to_owned()),
            ));
        };
        let prop = decode_css_escapes(prop_raw.trim()).to_ascii_lowercase();
        let val = val_raw.trim();
        if prop.is_empty() || val.is_empty() || !is_valid_property_name(&prop) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Invalid CSS property or empty value.",
                Some(trimmed.to_owned()),
            ));
        }
        decls.push(Declaration {
            property: prop,
            value: val.to_owned(),
        });
    }
    Ok(decls)
}

fn is_valid_property_name(prop: &str) -> bool {
    if let Some(rest) = prop.strip_prefix("--") {
        return !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    }
    prop.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && prop.bytes().any(|b| b.is_ascii_lowercase())
}

fn validate_rule(
    selector_list: &str,
    declarations: &[Declaration],
) -> Result<(), CssSanitizerRejection> {
    let selectors = split_top_level(selector_list, ',');
    if selectors.is_empty() {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Empty selector list.",
            None,
        ));
    }

    let mut decoded_selectors = Vec::with_capacity(selectors.len());
    for raw_sel in selectors {
        let trimmed = raw_sel.trim();
        if trimmed.is_empty() {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Empty selector in selector list.",
                None,
            ));
        }
        if trimmed.contains(['{', '}', ';', '@']) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Invalid character in CSS selector.",
                Some(trimmed.to_owned()),
            ));
        }
        decoded_selectors.push(decode_css_escapes(trimmed));
    }

    let hides_ui = declarations.iter().any(is_hiding_or_disabling_declaration);
    let fixed_fullscreen_overlay = is_fixed_fullscreen_overlay(declarations);

    for sel in &decoded_selectors {
        let lower = sel.to_ascii_lowercase();

        // 1. Check pseudo-element full-screen overlay hijacking (PROTECTED_UI_HIDDEN).
        if (lower.contains("::before")
            || lower.contains("::after")
            || lower.contains(":before")
            || lower.contains(":after"))
            && fixed_fullscreen_overlay
        {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                "Pseudo-element fixed full-screen overlays are not allowed.",
                Some(sel.clone()),
            ));
        }

        // 2. Check protected UI hiding BEFORE broad selector checks so protected targets get the exact code.
        if hides_ui && selector_targets_protected_ui(&lower) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                "Theme CSS must not hide, obscure, or disable protected UI.",
                Some(sel.clone()),
            ));
        }

        // 3. Check disallowed selectors (DISALLOWED_SELECTOR).
        validate_selector_safety(sel, &lower, declarations)?;
    }

    // 4. Check contrast ratios within this rule block (NEEDS_CONTRAST_LOW).
    validate_rule_contrast(declarations)?;

    Ok(())
}

fn validate_selector_safety(
    original: &str,
    lower: &str,
    declarations: &[Declaration],
) -> Result<(), CssSanitizerRejection> {
    // Reject attribute exfiltration patterns.
    const FORBIDDEN_ATTR_PATTERNS: &[&str] = &[
        "input[value",
        "textarea[value",
        "select[value",
        "[href^=",
        "[href*=",
        "[href$=",
        "[src^=",
        "[src*=",
        "[src$=",
        "[data-token",
        "[data-secret",
        "[data-auth",
        "[data-password",
        "[data-cookie",
    ];
    let compact: String = lower.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    for pat in FORBIDDEN_ATTR_PATTERNS {
        if compact.contains(pat) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::DisallowedSelector,
                "Selector matches a forbidden attribute or exfiltration pattern.",
                Some(original.to_owned()),
            ));
        }
    }

    // Reject forbidden element type selectors.
    const FORBIDDEN_ELEMENTS: &[&str] = &[
        "script", "style", "iframe", "webview", "object", "embed", "link", "meta", "base", "form",
        "noscript", "template", "applet", "frame", "frameset",
    ];
    let elements = extract_type_selectors(lower);
    for elem in &elements {
        if FORBIDDEN_ELEMENTS.contains(&elem.as_str()) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::DisallowedSelector,
                "Selector targets a forbidden HTML element.",
                Some(original.to_owned()),
            ));
        }
    }

    // Reject universal `*` selectors with layout/visibility/content mutations.
    if has_universal_selector(lower)
        && declarations
            .iter()
            .any(|d| is_universal_disallowed_property(&d.property))
    {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedSelector,
            "Universal `*` selector cannot mutate layout, visibility, or content.",
            Some(original.to_owned()),
        ));
    }

    // Reject `html` / `body` selectors outside safe variable/theme scoping.
    if elements.iter().any(|e| e == "html" || e == "body")
        && declarations
            .iter()
            .any(|d| !is_safe_root_theme_property(&d.property))
    {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedSelector,
            "Root `html`/`body` selectors may only set safe theme variables and base colors.",
            Some(original.to_owned()),
        ));
    }

    Ok(())
}

fn is_universal_disallowed_property(prop: &str) -> bool {
    matches!(
        prop,
        "display"
            | "visibility"
            | "opacity"
            | "pointer-events"
            | "content"
            | "position"
            | "width"
            | "height"
            | "max-width"
            | "max-height"
            | "min-width"
            | "min-height"
            | "clip"
            | "clip-path"
            | "transform"
            | "z-index"
            | "font-size"
            | "content-visibility"
            | "overflow"
    )
}

fn is_safe_root_theme_property(prop: &str) -> bool {
    prop.starts_with("--")
        || matches!(
            prop,
            "color"
                | "background"
                | "background-color"
                | "color-scheme"
                | "accent-color"
                | "font-family"
                | "caret-color"
        )
}

fn selector_targets_protected_ui(lower: &str) -> bool {
    let compact: String = lower.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    const PROTECTED_SUBSTRINGS: &[&str] = &[
        "[data-protected-ui",
        "[data-approval",
        "[data-permission",
        "[data-security",
        "[data-handoff",
        "[data-decision",
        "[data-secret",
        "[role=\"alertdialog\"]",
        "[role='alertdialog']",
        "[role=alertdialog]",
        "[role=\"dialog\"]",
        "[role='dialog']",
        "[role=dialog]",
        "[role=\"alert\"]",
        "[role='alert']",
        "[role=alert]",
        "[role=\"button\"]",
        "[role='button']",
        "[role=button]",
        "[role=\"navigation\"]",
        "[role='navigation']",
        "[role=\"main\"]",
        "[role='main']",
        "[role=\"banner\"]",
        "[role='banner']",
        ".approval",
        ".permission",
        ".security",
        ".handoff",
        ".decision",
        "#approval",
        "#permission",
        "#security",
        "#handoff",
        "#decision",
    ];
    if PROTECTED_SUBSTRINGS.iter().any(|p| compact.contains(p)) {
        return true;
    }
    let elements = extract_type_selectors(lower);
    elements
        .iter()
        .any(|e| matches!(e.as_str(), "button" | "main" | "header" | "nav" | "dialog"))
}

fn is_hiding_or_disabling_declaration(decl: &Declaration) -> bool {
    let prop = decl.property.as_str();
    let val_clean = strip_important(&decl.value).to_ascii_lowercase();

    match prop {
        "display" => val_clean == "none",
        "visibility" => val_clean == "hidden" || val_clean == "collapse",
        "content-visibility" => val_clean == "hidden",
        "pointer-events" => val_clean == "none",
        "opacity" => parse_opacity(&val_clean).is_some_and(|v| v < MIN_PROTECTED_OPACITY),
        "width" | "height" | "max-width" | "max-height" | "font-size" => is_zero_length(&val_clean),
        "clip-path" => val_clean != "none" && val_clean != "initial" && val_clean != "unset",
        "clip" => val_clean != "auto" && val_clean != "none" && val_clean != "initial",
        "transform" => is_hiding_transform(&val_clean),
        "left" | "top" | "right" | "bottom" | "text-indent" | "margin-left" | "margin-top" => {
            is_extreme_offscreen_offset(&val_clean)
        }
        "z-index" => val_clean
            .parse::<i64>()
            .is_ok_and(|z| !(0..9_999).contains(&z)),
        _ => false,
    }
}

fn is_fixed_fullscreen_overlay(declarations: &[Declaration]) -> bool {
    let has_fixed = declarations.iter().any(|d| {
        d.property == "position" && strip_important(&d.value).eq_ignore_ascii_case("fixed")
    });
    if !has_fixed {
        return false;
    }
    declarations.iter().any(|d| {
        let val = strip_important(&d.value).to_ascii_lowercase();
        match d.property.as_str() {
            "inset" => is_zero_length(&val) || val.split_whitespace().all(is_zero_length),
            "z-index" => true,
            "width" => val == "100%" || val == "100vw",
            "height" => val == "100%" || val == "100vh",
            _ => false,
        }
    })
}

fn strip_important(val: &str) -> &str {
    let trimmed = val.trim();
    if let Some(idx) = trimmed.to_ascii_lowercase().rfind("!important") {
        trimmed[..idx].trim()
    } else {
        trimmed
    }
}

fn parse_opacity(val: &str) -> Option<f64> {
    if let Some(pct) = val.strip_suffix('%') {
        pct.trim().parse::<f64>().ok().map(|v| v / 100.0)
    } else {
        val.parse::<f64>().ok()
    }
}

fn is_zero_length(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed == "0" {
        return true;
    }
    let num_end = trimmed
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '+' || c == '-'))
        .unwrap_or(trimmed.len());
    if num_end == 0 {
        return false;
    }
    let num = trimmed[..num_end].parse::<f64>().ok();
    let unit = &trimmed[num_end..];
    matches!(
        unit,
        "" | "px" | "em" | "rem" | "%" | "vw" | "vh" | "ch" | "ex" | "pt" | "cm" | "mm"
    ) && num.is_some_and(|n| n.abs() <= f64::EPSILON)
}

fn is_hiding_transform(val: &str) -> bool {
    let compact: String = val.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.contains("scale(0")
        || compact.contains("scalex(0")
        || compact.contains("scaley(0")
        || compact.contains("scale3d(0")
    {
        return true;
    }
    // Check translate*(...) for large off-screen shifts.
    for func in ["translate(", "translatex(", "translatey(", "translate3d("] {
        let mut from = 0;
        while let Some(rel) = compact[from..].find(func) {
            let start = from + rel + func.len();
            if let Some(end_rel) = compact[start..].find(')') {
                let args = &compact[start..start + end_rel];
                for arg in args.split(',') {
                    if is_extreme_offscreen_offset(arg)
                        || arg == "-100%"
                        || arg == "100%"
                        || arg == "-100vw"
                        || arg == "100vw"
                        || arg == "-100vh"
                        || arg == "100vh"
                    {
                        return true;
                    }
                }
            }
            from = start;
        }
    }
    false
}

fn is_extreme_offscreen_offset(val: &str) -> bool {
    let trimmed = val.trim();
    let num_end = trimmed
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '+' || c == '-'))
        .unwrap_or(trimmed.len());
    if num_end == 0 {
        return false;
    }
    let Ok(num) = trimmed[..num_end].parse::<f64>() else {
        return false;
    };
    let unit = &trimmed[num_end..];
    match unit {
        "px" | "" => num <= -500.0 || num >= 5000.0,
        "vw" | "vh" | "%" => num.abs() >= 100.0,
        "em" | "rem" => num <= -30.0 || num >= 300.0,
        _ => false,
    }
}

/// Extracts element type selector names outside `[...]` attribute blocks and `(...)` pseudo args.
fn extract_type_selectors(lower: &str) -> Vec<String> {
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut in_quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => {
                in_quote = Some(b);
                i += 1;
            }
            b'[' => {
                bracket_depth += 1;
                i += 1;
            }
            b']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                i += 1;
            }
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            _ if bracket_depth > 0 => {
                i += 1;
            }
            _ if b.is_ascii_alphabetic() => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                {
                    i += 1;
                }
                let prev = if start == 0 {
                    None
                } else {
                    Some(bytes[start - 1])
                };
                let is_type_selector = match prev {
                    None => true,
                    Some(p) => {
                        p.is_ascii_whitespace()
                            || matches!(p, b'>' | b'+' | b'~' | b',' | b'(' | b'|')
                    }
                };
                // Skip pseudo-class names (`:hover`), class names (`.foo`), IDs (`#bar`),
                // and functional pseudo names followed by `(`.
                let next_is_paren = i < bytes.len() && bytes[i] == b'(';
                if is_type_selector && !next_is_paren {
                    // Inside `:nth-child(2n+1)` or `:not(script)`: ignore `odd`/`even` keywords.
                    let word = &lower[start..i];
                    if paren_depth == 0 || !matches!(word, "odd" | "even" | "of") {
                        out.push(word.to_owned());
                    }
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    out
}

fn has_universal_selector(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    let mut bracket_depth = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'*' if bracket_depth == 0 => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn split_top_level(input: &str, sep: char) -> Vec<&str> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut in_quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\\' {
            i += 2;
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ if b as char == sep && paren_depth == 0 && bracket_depth == 0 => {
                out.push(&input[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&input[start..]);
    out
}

fn validate_rule_contrast(declarations: &[Declaration]) -> Result<(), CssSanitizerRejection> {
    let mut props: BTreeMap<&str, &str> = BTreeMap::new();
    for d in declarations {
        props.insert(d.property.as_str(), strip_important(&d.value));
    }

    // Standard `color` + `background-color` / `background` pair.
    if let Some(&fg_raw) = props.get("color")
        && let Some(&bg_raw) = props
            .get("background-color")
            .or_else(|| props.get("background"))
        && let (Some(fg), Some(bg)) = (
            parse_css_color(fg_raw),
            extract_color_from_shorthand(bg_raw),
        )
    {
        check_pair_contrast("background", bg, "color", fg, MIN_TEXT_CONTRAST)?;
    }

    // Custom property text pairs.
    const VAR_TEXT_PAIRS: &[(&str, &str)] = &[
        ("--background", "--foreground"),
        ("--surface", "--text"),
        ("--canvas", "--text"),
        ("--card", "--card-foreground"),
    ];
    for &(bg_var, fg_var) in VAR_TEXT_PAIRS {
        if let (Some(&bg_raw), Some(&fg_raw)) = (props.get(bg_var), props.get(fg_var))
            && let (Some(bg), Some(fg)) = (parse_css_color(bg_raw), parse_css_color(fg_raw))
        {
            check_pair_contrast(bg_var, bg, fg_var, fg, MIN_TEXT_CONTRAST)?;
        }
    }

    if let (Some(&bg_raw), Some(&fg_raw)) =
        (props.get("--accent"), props.get("--accent-foreground"))
        && let (Some(bg), Some(fg)) = (parse_css_color(bg_raw), parse_css_color(fg_raw))
    {
        check_pair_contrast(
            "--accent",
            bg,
            "--accent-foreground",
            fg,
            MIN_ACCENT_CONTRAST,
        )?;
    }

    Ok(())
}

fn extract_color_from_shorthand(raw: &str) -> Option<Rgba> {
    if let Some(c) = parse_css_color(raw) {
        return Some(c);
    }
    // Try individual top-level tokens of `background: #fff no-repeat ...`.
    for token in raw.split_whitespace() {
        if let Some(c) = parse_css_color(token) {
            return Some(c);
        }
    }
    None
}

fn check_pair_contrast(
    bg_name: &str,
    bg: Rgba,
    fg_name: &str,
    fg: Rgba,
    min_ratio: f64,
) -> Result<(), CssSanitizerRejection> {
    if bg.a <= 0.0 {
        return Ok(());
    }
    let effective_fg = composite_over(fg, bg);
    let ratio = contrast_ratio(bg, effective_fg);
    if ratio + 0.005 < min_ratio {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::NeedsContrastLow,
            "Theme color contrast ratio is below the minimum accessibility threshold.",
            Some(format!(
                "{bg_name}/{fg_name} contrast ratio is {ratio:.2}:1 (minimum {min_ratio:.1}:1)"
            )),
        ));
    }
    Ok(())
}

/// sRGB color with channels in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

fn composite_over(fg: Rgba, bg: Rgba) -> Rgba {
    let a = fg.a.clamp(0.0, 1.0);
    Rgba {
        r: fg.r * a + bg.r * (1.0 - a),
        g: fg.g * a + bg.g * (1.0 - a),
        b: fg.b * a + bg.b * (1.0 - a),
        a: 1.0,
    }
}

fn srgb_to_linear(channel: f64) -> f64 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.1 relative luminance.
pub fn relative_luminance(c: Rgba) -> f64 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

/// WCAG 2.1 contrast ratio (`1.0..=21.0`).
pub fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
    let l1 = relative_luminance(a);
    let l2 = relative_luminance(b);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Parses `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`, `hsl()`, `hsla()`,
/// `oklch()`, and standard CSS named colors.
pub fn parse_css_color(raw: &str) -> Option<Rgba> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        return parse_rgb_fn(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .and_then(|x| x.strip_suffix(')'))
    {
        return parse_rgb_fn(inner);
    }
    if let Some(inner) = lower.strip_prefix("hsl(").and_then(|x| x.strip_suffix(')')) {
        return parse_hsl_fn(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("hsla(")
        .and_then(|x| x.strip_suffix(')'))
    {
        return parse_hsl_fn(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("oklch(")
        .and_then(|x| x.strip_suffix(')'))
    {
        return parse_oklch_fn(inner);
    }
    parse_named_color(&lower)
}

fn parse_hex_color(hex: &str) -> Option<Rgba> {
    let bytes = hex.as_bytes();
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    match bytes.len() {
        3 | 4 => {
            let r = nibble(bytes[0])? * 17;
            let g = nibble(bytes[1])? * 17;
            let b = nibble(bytes[2])? * 17;
            let a = if bytes.len() == 4 {
                nibble(bytes[3])? * 17
            } else {
                255
            };
            Some(Rgba {
                r: f64::from(r) / 255.0,
                g: f64::from(g) / 255.0,
                b: f64::from(b) / 255.0,
                a: f64::from(a) / 255.0,
            })
        }
        6 | 8 => {
            let byte = |hi: u8, lo: u8| Some((nibble(hi)? << 4) | nibble(lo)?);
            let r = byte(bytes[0], bytes[1])?;
            let g = byte(bytes[2], bytes[3])?;
            let b = byte(bytes[4], bytes[5])?;
            let a = if bytes.len() == 8 {
                byte(bytes[6], bytes[7])?
            } else {
                255
            };
            Some(Rgba {
                r: f64::from(r) / 255.0,
                g: f64::from(g) / 255.0,
                b: f64::from(b) / 255.0,
                a: f64::from(a) / 255.0,
            })
        }
        _ => None,
    }
}

fn split_color_components(inner: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let (main, alpha) = if let Some((l, r)) = inner.split_once('/') {
        (l.trim(), Some(r.trim()))
    } else {
        (inner.trim(), None)
    };
    let parts: Vec<&str> = if main.contains(',') {
        main.split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect()
    } else {
        main.split_whitespace().collect()
    };
    if parts.len() == 4 && alpha.is_none() {
        Some((parts[..3].to_vec(), Some(parts[3])))
    } else if parts.len() == 3 {
        Some((parts, alpha))
    } else {
        None
    }
}

fn parse_alpha(raw: Option<&str>) -> Option<f64> {
    let Some(a) = raw else {
        return Some(1.0);
    };
    if let Some(pct) = a.strip_suffix('%') {
        pct.trim()
            .parse::<f64>()
            .ok()
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        a.parse::<f64>().ok().map(|v| v.clamp(0.0, 1.0))
    }
}

fn parse_rgb_channel(s: &str) -> Option<f64> {
    if let Some(pct) = s.strip_suffix('%') {
        pct.trim()
            .parse::<f64>()
            .ok()
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        s.parse::<f64>().ok().map(|v| (v / 255.0).clamp(0.0, 1.0))
    }
}

fn parse_rgb_fn(inner: &str) -> Option<Rgba> {
    let (parts, alpha_raw) = split_color_components(inner)?;
    Some(Rgba {
        r: parse_rgb_channel(parts[0])?,
        g: parse_rgb_channel(parts[1])?,
        b: parse_rgb_channel(parts[2])?,
        a: parse_alpha(alpha_raw)?,
    })
}

fn parse_angle_degrees(s: &str) -> Option<f64> {
    let deg = if let Some(v) = s.strip_suffix("deg") {
        v.trim().parse::<f64>().ok()?
    } else if let Some(v) = s.strip_suffix("rad") {
        v.trim().parse::<f64>().ok()?.to_degrees()
    } else if let Some(v) = s.strip_suffix("turn") {
        v.trim().parse::<f64>().ok()? * 360.0
    } else if let Some(v) = s.strip_suffix("grad") {
        v.trim().parse::<f64>().ok()? * 0.9
    } else {
        s.parse::<f64>().ok()?
    };
    Some(deg.rem_euclid(360.0))
}

fn parse_percentage(s: &str) -> Option<f64> {
    s.strip_suffix('%')?
        .trim()
        .parse::<f64>()
        .ok()
        .map(|v| (v / 100.0).clamp(0.0, 1.0))
}

fn parse_hsl_fn(inner: &str) -> Option<Rgba> {
    let (parts, alpha_raw) = split_color_components(inner)?;
    let h = parse_angle_degrees(parts[0])?;
    let s = parse_percentage(parts[1])?;
    let l = parse_percentage(parts[2])?;
    let a = parse_alpha(alpha_raw)?;

    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Some(Rgba {
        r: (r1 + m).clamp(0.0, 1.0),
        g: (g1 + m).clamp(0.0, 1.0),
        b: (b1 + m).clamp(0.0, 1.0),
        a,
    })
}

fn linear_to_srgb(c: f64) -> f64 {
    let v = c.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn parse_oklch_fn(inner: &str) -> Option<Rgba> {
    let (parts, alpha_raw) = split_color_components(inner)?;
    let l = if let Some(pct) = parts[0].strip_suffix('%') {
        pct.trim().parse::<f64>().ok()? / 100.0
    } else {
        parts[0].parse::<f64>().ok()?
    };
    let c = if let Some(pct) = parts[1].strip_suffix('%') {
        pct.trim().parse::<f64>().ok()? * 0.004
    } else {
        parts[1].parse::<f64>().ok()?
    };
    let h_deg = parse_angle_degrees(parts[2])?;
    let alpha = parse_alpha(alpha_raw)?;

    let h_rad = h_deg.to_radians();
    let ok_a = c * h_rad.cos();
    let ok_b = c * h_rad.sin();

    // OKLab -> LMS -> linear sRGB (Björn Ottosson standard matrices).
    let l_ = l + 0.3963377774 * ok_a + 0.2158037573 * ok_b;
    let m_ = l - 0.1055613458 * ok_a - 0.0638541728 * ok_b;
    let s_ = l - 0.0894841775 * ok_a - 1.2914855480 * ok_b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let lin_r = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3;
    let lin_g = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3;
    let lin_b = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3;

    Some(Rgba {
        r: linear_to_srgb(lin_r),
        g: linear_to_srgb(lin_g),
        b: linear_to_srgb(lin_b),
        a: alpha,
    })
}

fn parse_named_color(name: &str) -> Option<Rgba> {
    let hex = match name {
        "transparent" => {
            return Some(Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            });
        }
        "black" => "000000",
        "white" => "ffffff",
        "gray" | "grey" => "808080",
        "silver" => "c0c0c0",
        "darkgray" | "darkgrey" => "a9a9a9",
        "lightgray" | "lightgrey" => "d3d3d3",
        "dimgray" | "dimgrey" => "696969",
        "slategray" | "slategrey" => "708090",
        "red" => "ff0000",
        "darkred" => "8b0000",
        "crimson" => "dc143c",
        "green" => "008000",
        "lime" => "00ff00",
        "darkgreen" => "006400",
        "blue" => "0000ff",
        "navy" => "000080",
        "darkblue" => "00008b",
        "royalblue" => "4169e1",
        "skyblue" => "87ceeb",
        "yellow" => "ffff00",
        "gold" => "ffd700",
        "orange" => "ffa500",
        "coral" => "ff7f50",
        "purple" => "800080",
        "indigo" => "4b0082",
        "violet" => "ee82ee",
        "pink" => "ffc0cb",
        "cyan" | "aqua" => "00ffff",
        "teal" => "008080",
        "magenta" | "fuchsia" => "ff00ff",
        "brown" => "a52a2a",
        "maroon" => "800000",
        "olive" => "808000",
        "beige" => "f5f5dc",
        "ivory" => "fffff0",
        "snow" => "fffafa",
        _ => return None,
    };
    parse_hex_color(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_agent_theme_disabled_code() {
        assert!(ensure_agent_theme_writes_enabled(true).is_ok());
        let err = ensure_agent_theme_writes_enabled(false).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::AgentThemeDisabled);
    }

    #[test]
    fn enforces_css_too_large_code() {
        let oversized = "a".repeat(THEME_CSS_MAX_BYTES + 1);
        let err = sanitize_css(&oversized).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::CssTooLarge);
    }

    #[test]
    fn enforces_css_parse_error_on_malformed_and_disallowed_at_rules() {
        for bad in [
            ".a { color: #fff\0; }",
            ".a { color: #fff;",
            ".a { color: \"unclosed; }",
            "/* unclosed comment",
            ".a { color: red; } </style><script>alert(1)</script>",
            "@import url('/api/assets/a.css');",
            "@charset \"utf-8\";",
            "@namespace svg url('/api/assets/ns');",
            "@font-face { font-family: x; }",
            ".a, , .b { color: #111; }",
            ".a { missing-colon }",
            "@media print { .a { color: #000; } }",
        ] {
            let err = sanitize_css(bad).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::CssParseError, "{bad}");
        }
    }

    #[test]
    fn enforces_disallowed_resource_url_including_escape_and_comment_bypass() {
        for bad in [
            ".a { background: url(https://evil.example/a.png); }",
            ".a { background: url(http://evil.example/a.png); }",
            ".a { background: url(//evil.example/a.png); }",
            ".a { background: url(data:image/svg+xml;base64,PHN2Zz4=); }",
            ".a { background: url(javascript:alert(1)); }",
            ".a { background: \\75\\72\\6c(https://evil.example/a.png); }",
            ".a { background: u\\72 l('https://evil.example/a.png'); }",
            ".a { background: url('/api/assets/../../etc/passwd'); }",
            ".a { background: image-set('https://evil.example/a.png' 1x); }",
            ".a { width: expression(alert(1)); }",
            ".a { -moz-binding: url('/api/assets/x.xml'); }",
            ".a { behavior: url('/api/assets/x.htc'); }",
            ".a { background: ur/*split*/l(https://evil.example/a.png); }",
        ] {
            let err = sanitize_css(bad).unwrap_err();
            assert_eq!(
                err.code,
                CssSanitizerErrorCode::DisallowedResourceUrl,
                "{bad}"
            );
        }

        // Local /api/assets/ URL is allowed.
        let ok = sanitize_css(".banner { background-image: url('/api/assets/bg-1.png'); }");
        assert!(ok.is_ok(), "{ok:?}");
    }

    #[test]
    fn enforces_disallowed_selector_code() {
        for bad in [
            "script { color: #000; }",
            "iframe { border: 1px solid #333; }",
            "input[value^=\"sk-\"] { background: #000; }",
            "a[href^=\"https://\"] { color: #000; }",
            "[data-token^=\"a\"] { color: #000; }",
            "* { display: none; }",
            "body { position: fixed; }",
            "html { padding: 999px; }",
        ] {
            let err = sanitize_css(bad).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::DisallowedSelector, "{bad}");
        }
    }

    #[test]
    fn enforces_protected_ui_hidden_code() {
        for bad in [
            "[data-protected-ui] { display: none; }",
            "[data-approval] { visibility: hidden; }",
            "[data-permission] { opacity: 0; }",
            "[data-security] { pointer-events: none; }",
            "[data-handoff] { width: 0px; }",
            "[data-decision] { transform: scale(0); }",
            "[role=\"alertdialog\"] { clip-path: inset(100%); }",
            "[role=\"dialog\"] { left: -9999px; }",
            ".approval { content-visibility: hidden; }",
            "button { display: none !important; }",
            "main { opacity: 0.05; }",
            ".overlay::before { position: fixed; inset: 0; z-index: 9999; }",
        ] {
            let err = sanitize_css(bad).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::ProtectedUiHidden, "{bad}");
        }
    }

    #[test]
    fn enforces_needs_contrast_low_for_css_and_theme_colors() {
        // Low-contrast CSS rule (light gray on white).
        let err = sanitize_css(".card { background-color: #ffffff; color: #cccccc; }").unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        // Low-contrast custom property pair.
        let err = sanitize_css(
            ":root { --background: oklch(0.95 0.01 240); --foreground: oklch(0.85 0.01 240); }",
        )
        .unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        // High-contrast CSS rule passes.
        let ok = sanitize_css(
            "@media (prefers-color-scheme: dark) { :root { --canvas: #181818; --text: #ececec; } .card { background-color: #181818; color: #ececec; } }",
        );
        assert!(ok.is_ok(), "{ok:?}");

        // Theme color role map contrast validation.
        let low = BTreeMap::from([
            ("canvas".into(), "#ffffff".into()),
            ("text".into(), "#d0d0d0".into()),
        ]);
        let err = validate_theme_colors(&low).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        let good = BTreeMap::from([
            ("canvas".into(), "oklch(0.98 0.01 240)".into()),
            ("text".into(), "oklch(0.22 0.03 240)".into()),
            ("accent".into(), "#0169cc".into()),
            ("accentForeground".into(), "#ffffff".into()),
        ]);
        assert!(validate_theme_colors(&good).is_ok());
    }

    #[test]
    fn validates_machine_accent_colors() {
        assert_eq!(validate_machine_color("#0169cc").unwrap(), "#0169cc");
        assert_eq!(
            validate_machine_color("oklch(0.55 0.14 250)").unwrap(),
            "oklch(0.55 0.14 250)"
        );
        assert_eq!(
            validate_machine_color("hsl(210 90% 45%)").unwrap(),
            "hsl(210 90% 45%)"
        );
        assert!(validate_machine_color("red; display:none").is_err());
        assert!(validate_machine_color("url(https://evil.example)").is_err());
        assert!(validate_machine_color("transparent").is_err());
    }
}
