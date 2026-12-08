//! Strict allowlist CSS and theme color sanitizer enforcing all 7 canonical rejection codes:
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

/// Default light and dark backdrop canvases used to evaluate semi-transparent backgrounds.
const DEFAULT_LIGHT_CANVAS: Rgba = Rgba {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};
const DEFAULT_DARK_CANVAS: Rgba = Rgba {
    r: 24.0 / 255.0,
    g: 24.0 / 255.0,
    b: 24.0 / 255.0,
    a: 1.0,
};

/// Strict allowlist of safe CSS functions permitted in declaration values.
const ALLOWED_FUNCTIONS: &[&str] = &[
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "hwb",
    "lab",
    "lch",
    "oklab",
    "oklch",
    "color",
    "color-mix",
    "var",
    "linear-gradient",
    "radial-gradient",
    "conic-gradient",
    "repeating-linear-gradient",
    "repeating-radial-gradient",
    "url",
];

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
    scan_value_functions(trimmed, true)?;
    let parsed = parse_css_color(trimmed).ok_or_else(|| {
        CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Unsupported machine accent color format.",
            Some("Use #rgb, #rrggbb, rgb(...), hsl(...), or oklch(...).".to_owned()),
        )
    })?;
    if !parsed.is_finite() || parsed.a <= 0.0 {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Machine accent color cannot be fully transparent or non-finite.",
            None,
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates a map of semantic theme color roles for syntax safety and WCAG contrast ratios.
pub fn validate_theme_colors(colors: &AppearanceThemeColors) -> Result<(), CssSanitizerRejection> {
    let parsed = parse_theme_colors(colors)?;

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

/// Validates a map of semantic theme color roles for syntax safety only: role names, allowed
/// functions and parseable colors, with no contrast policy. For themes a person imported themselves
/// (Settings > Appearance), which the client already checked for readability when importing.
pub fn validate_theme_color_syntax(
    colors: &AppearanceThemeColors,
) -> Result<(), CssSanitizerRejection> {
    parse_theme_colors(colors).map(|_| ())
}

fn parse_theme_colors(
    colors: &AppearanceThemeColors,
) -> Result<BTreeMap<&str, Rgba>, CssSanitizerRejection> {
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
        scan_value_functions(trimmed, true)?;
        if trimmed.contains([';', '{', '}', '<', '>']) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Theme color value contains invalid syntax.",
                Some(role.clone()),
            ));
        }
        let decoded = decode_css_escapes(trimmed);
        let rgba = parse_css_color(&decoded).ok_or_else(|| {
            CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Unparseable theme color value.",
                Some(format!("{role}: {trimmed}")),
            )
        })?;
        parsed.insert(role.as_str(), rgba);
    }
    Ok(parsed)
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

    // Check legacy execution primitives and resource URLs on both spaced and comment-compacted CSS.
    check_disallowed_primitives_and_urls(&stripped)?;
    check_disallowed_primitives_and_urls(&stripped_compact)?;

    // Parse and validate every rule, nested at-rule, and cross-rule contrast invariant.
    let mut contrast_state = StylesheetContrastState::default();
    parse_and_validate_stylesheet(&stripped, 0, &mut contrast_state)?;
    validate_accumulated_contrast(&contrast_state)?;

    Ok(stripped.trim().to_owned())
}

fn strip_vendor_prefix(name: &str) -> &str {
    for prefix in ["-webkit-", "-moz-", "-ms-", "-o-"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return rest;
        }
    }
    name
}

fn is_resource_or_exec_function(lower_name: &str) -> bool {
    matches!(
        strip_vendor_prefix(lower_name),
        "url" | "src" | "expression" | "image-set" | "cross-fade"
    )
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

fn consume_css_ident_raw(s: &str, start: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            if bytes[i].is_ascii_hexdigit() {
                let mut hex_count = 0;
                while i < bytes.len() && hex_count < 6 && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                    hex_count += 1;
                }
                if i < bytes.len() {
                    if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                        i += 2;
                    } else if matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0c) {
                        i += 1;
                    }
                }
            } else {
                let ch = s[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        } else if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            i += 1;
        } else {
            break;
        }
    }
    i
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

    // Scan all resource/execution functions across the full stylesheet, including vendor prefixes.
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
        let is_ident_start = b.is_ascii_alphabetic() || b == b'-' || b == b'_' || b == b'\\';
        if is_ident_start {
            let start = i;
            let end = consume_css_ident_raw(css, start);
            let ident = decode_css_escapes(&css[start..end]).to_ascii_lowercase();
            let mut j = end;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                let prev_ok = start == 0
                    || !(bytes[start - 1].is_ascii_alphanumeric()
                        || bytes[start - 1] == b'-'
                        || bytes[start - 1] == b'_');
                if prev_ok && is_resource_or_exec_function(&ident) {
                    let close = find_matching_paren(css, j).ok_or_else(|| {
                        CssSanitizerRejection::new(
                            CssSanitizerErrorCode::CssParseError,
                            "Unclosed resource function.",
                            None,
                        )
                    })?;
                    if ident == "url" {
                        let inner = &css[j + 1..close];
                        validate_resource_url(inner)?;
                        i = close + 1;
                        continue;
                    }
                    return Err(CssSanitizerRejection::new(
                        CssSanitizerErrorCode::DisallowedResourceUrl,
                        format!("Function {ident}() is not allowed in theme CSS."),
                        None,
                    ));
                }
            }
            i = end.max(start + 1);
        } else {
            let ch = css[i..].chars().next().unwrap();
            i += ch.len_utf8();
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
        if b == b'\\' {
            i += 2;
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

fn find_closing_quote(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let q = *bytes.get(open_idx)?;
    let mut i = open_idx + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == q {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn contains_string_token(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            return true;
        }
        i += 1;
    }
    false
}

fn contains_non_finite_numeric_token(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .any(|tok| {
            matches!(
                tok,
                "nan" | "-nan" | "inf" | "-inf" | "infinity" | "-infinity"
            )
        })
}

/// Validates function calls and string tokens inside a CSS declaration value.
///
/// When `resource_only` is `true`, only resource/execution functions (`url`, `src`,
/// `expression`, `*image-set`, `*cross-fade`) and string tokens inside non-`url()` functions
/// are rejected (returning `DISALLOWED_RESOURCE_URL`).
/// When `resource_only` is `false`, enforces the full strict `ALLOWED_FUNCTIONS` allowlist
/// and validates finite numeric syntax inside color functions.
fn scan_value_functions(raw_val: &str, resource_only: bool) -> Result<(), CssSanitizerRejection> {
    let bytes = raw_val.as_bytes();
    let mut fn_stack: Vec<String> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let close = find_closing_quote(raw_val, i).ok_or_else(|| {
                CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unclosed string literal in CSS value.",
                    None,
                )
            })?;
            // Reject ANY string token inside ANY CSS function other than validated `url(...)`.
            if !fn_stack.is_empty() {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::DisallowedResourceUrl,
                    "String arguments inside CSS functions are only allowed in local url('/api/assets/...') calls.",
                    None,
                ));
            }
            i = close + 1;
            continue;
        }

        let is_ident_start = b.is_ascii_alphabetic() || b == b'-' || b == b'_' || b == b'\\';
        if is_ident_start {
            let start = i;
            let end = consume_css_ident_raw(raw_val, start);
            let ident = decode_css_escapes(&raw_val[start..end]).to_ascii_lowercase();
            let mut j = end;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                let prev_ok = start == 0
                    || !(bytes[start - 1].is_ascii_alphanumeric()
                        || bytes[start - 1] == b'-'
                        || bytes[start - 1] == b'_');
                if prev_ok {
                    let close = find_matching_paren(raw_val, j).ok_or_else(|| {
                        CssSanitizerRejection::new(
                            CssSanitizerErrorCode::CssParseError,
                            "Unclosed CSS function.",
                            None,
                        )
                    })?;
                    let inner = &raw_val[j + 1..close];

                    // Strict `url(...)` handling.
                    if ident == "url" {
                        if inner.contains('(') || inner.contains(')') {
                            return Err(CssSanitizerRejection::new(
                                CssSanitizerErrorCode::DisallowedResourceUrl,
                                "Nested parentheses are not allowed inside url().",
                                None,
                            ));
                        }
                        validate_resource_url(inner)?;
                        i = close + 1;
                        continue;
                    }

                    // Always reject resource/execution functions (including vendor-prefixed `*image-set` / `cross-fade`).
                    if is_resource_or_exec_function(&ident) {
                        return Err(CssSanitizerRejection::new(
                            CssSanitizerErrorCode::DisallowedResourceUrl,
                            format!("Function {ident}() is not allowed in theme CSS."),
                            None,
                        ));
                    }

                    // Reject any non-allowlisted function.
                    if !ALLOWED_FUNCTIONS.contains(&ident.as_str()) {
                        if contains_string_token(inner) {
                            return Err(CssSanitizerRejection::new(
                                CssSanitizerErrorCode::DisallowedResourceUrl,
                                format!("Function {ident}() with string argument is not allowed."),
                                None,
                            ));
                        }
                        if !resource_only {
                            return Err(CssSanitizerRejection::new(
                                CssSanitizerErrorCode::CssParseError,
                                format!("CSS function {ident}() is not allowed in theme CSS."),
                                Some(ident),
                            ));
                        }
                    } else if !resource_only
                        && matches!(ident.as_str(), "rgb" | "rgba" | "hsl" | "hsla" | "oklch")
                    {
                        let decoded_inner = decode_css_escapes(inner);
                        if contains_non_finite_numeric_token(&decoded_inner) {
                            return Err(CssSanitizerRejection::new(
                                CssSanitizerErrorCode::CssParseError,
                                "Non-finite numeric value inside CSS color function.",
                                Some(format!("{ident}({decoded_inner})")),
                            ));
                        }
                        if !decoded_inner.to_ascii_lowercase().contains("var(")
                            && parse_css_color(&format!("{ident}({decoded_inner})")).is_none()
                        {
                            return Err(CssSanitizerRejection::new(
                                CssSanitizerErrorCode::CssParseError,
                                "Invalid CSS color function arguments.",
                                Some(format!("{ident}({decoded_inner})")),
                            ));
                        }
                    }

                    fn_stack.push(ident);
                    i = j + 1;
                    continue;
                }
            }
            i = end.max(start + 1);
            continue;
        }

        match b {
            b'(' => {
                fn_stack.push(String::new());
                i += 1;
            }
            b')' => {
                fn_stack.pop();
                i += 1;
            }
            _ => {
                let ch = raw_val[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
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
    if unquoted.contains('"') || unquoted.contains('\'') {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedResourceUrl,
            "Invalid quoted resource URL.",
            None,
        ));
    }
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

#[derive(Default, Clone)]
struct StylesheetContrastState {
    custom_props: BTreeMap<String, String>,
    selector_colors: BTreeMap<String, (Option<Rgba>, Option<Rgba>)>,
}

fn parse_and_validate_stylesheet(
    css: &str,
    depth: usize,
    contrast_state: &mut StylesheetContrastState,
) -> Result<(), CssSanitizerRejection> {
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
                    let mut nested_state = contrast_state.clone();
                    parse_and_validate_stylesheet(inner, depth + 1, &mut nested_state)?;
                    validate_accumulated_contrast(&nested_state)?;
                }
                "supports" => {
                    validate_supports_query(at_condition)?;
                    let mut nested_state = contrast_state.clone();
                    parse_and_validate_stylesheet(inner, depth + 1, &mut nested_state)?;
                    validate_accumulated_contrast(&nested_state)?;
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
        validate_rule(selector_list, &declarations, contrast_state)?;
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
    scan_value_functions(query, true)?;
    Ok(())
}

#[derive(Debug, Clone)]
struct Declaration {
    property: String,
    raw_value: String,
    decoded_value: String,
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
        let raw_value = val_raw.trim();
        let decoded_value = decode_css_escapes(raw_value);
        if prop.is_empty()
            || raw_value.is_empty()
            || decoded_value.trim().is_empty()
            || !is_valid_property_name(&prop)
        {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Invalid CSS property or empty value.",
                Some(trimmed.to_owned()),
            ));
        }
        decls.push(Declaration {
            property: prop,
            raw_value: raw_value.to_owned(),
            decoded_value,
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
    contrast_state: &mut StylesheetContrastState,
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

    // 1. Validate selectors first (namespace selectors, exfiltration, forbidden elements, protected UI, universal/root rules).
    for sel in &decoded_selectors {
        let lower = sel.to_ascii_lowercase();
        validate_selector_safety(sel, &lower, declarations)?;
    }

    // 2. Validate every declaration strictly: resource URLs -> property allowlist -> function allowlist.
    for decl in declarations {
        validate_declaration_strict(decl)?;
    }

    // 3. Validate contrast within this rule block AND accumulate for cross-rule checks.
    validate_rule_contrast(declarations, &decoded_selectors, contrast_state)?;

    Ok(())
}

fn validate_declaration_strict(decl: &Declaration) -> Result<(), CssSanitizerRejection> {
    let prop = decl.property.as_str();

    // Pass 1: Reject resource URLs, legacy execution primitives, vendor-prefixed image-set/cross-fade,
    // and any string inside a non-url() function BEFORE checking property allowlists.
    scan_value_functions(&decl.raw_value, true)?;

    // Pass 2: Strict property allowlist.
    // Explicitly reject UI-hiding, layout-collapsing, overlay-hijacking, and relabeling properties
    // anywhere on any selector with `PROTECTED_UI_HIDDEN`.
    if is_hiding_or_layout_property(prop) {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::ProtectedUiHidden,
            format!("CSS property `{prop}` is not allowed in theme CSS."),
            Some(prop.to_owned()),
        ));
    }

    if !is_allowed_property(prop) {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            format!("CSS property `{prop}` is not in the allowed theme property list."),
            Some(prop.to_owned()),
        ));
    }

    // Pass 3: Enforce strict function allowlist and finite color arguments on allowed properties
    // (including custom properties `--*`).
    scan_value_functions(&decl.raw_value, false)?;

    // Pass 4: Cap visual extents, reject transparent foregrounds, and restrict custom properties
    // to safe color tokens so allowed properties cannot cover or collapse UI.
    validate_allowed_property_value(prop, &decl.decoded_value)?;

    Ok(())
}

fn validate_allowed_property_value(prop: &str, value: &str) -> Result<(), CssSanitizerRejection> {
    let clean = strip_important(value).trim();
    if clean.is_empty() {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            format!("Empty CSS value for property `{prop}`."),
            Some(prop.to_owned()),
        ));
    }
    let lower = clean.to_ascii_lowercase();

    if let Some(var_name) = prop.strip_prefix("--") {
        // Reject structural / Tailwind layout / typography / z-index / shadow custom properties.
        const FORBIDDEN_CUSTOM_PREFIXES: &[&str] = &[
            "tw-",
            "spacing",
            "text-",
            "font-size",
            "container",
            "breakpoint",
            "radius",
            "leading",
            "tracking",
            "shadow",
            "inset",
            "z-",
            "width",
            "height",
            "padding",
            "margin",
            "opacity",
            "scale",
            "translate",
            "rotate",
            "blur",
            "display",
            "visibility",
            "pointer",
        ];
        if FORBIDDEN_CUSTOM_PREFIXES
            .iter()
            .any(|prefix| var_name == *prefix || var_name.starts_with(prefix))
        {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                format!("Custom property `{prop}` cannot override layout or typography tokens."),
                Some(prop.to_owned()),
            ));
        }
        // Custom properties in theme CSS must hold a valid color, var(...), color-mix(...), or safe gradient.
        let is_safe_color_expr = parse_css_color(clean).is_some()
            || lower.starts_with("var(--")
            || lower.starts_with("color-mix(")
            || lower.starts_with("linear-gradient(")
            || lower.starts_with("radial-gradient(")
            || lower.starts_with("conic-gradient(");
        if !is_safe_color_expr {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                format!("Custom property `{prop}` must resolve to a valid color value."),
                Some(prop.to_owned()),
            ));
        }
        return Ok(());
    }

    match prop {
        "color" | "fill" | "stroke" => {
            if let Some(rgba) = parse_css_color(clean)
                && rgba.a < 0.2
            {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::ProtectedUiHidden,
                    format!("Property `{prop}` cannot make text or icons transparent."),
                    Some(clean.to_owned()),
                ));
            }
        }
        "outline" | "outline-width" | "border" | "border-width" => {
            validate_bounded_lengths(prop, &lower, 0.0, 16.0, false)?;
        }
        "box-shadow" | "text-shadow" => {
            validate_bounded_lengths(prop, &lower, -32.0, 32.0, false)?;
        }
        "letter-spacing" if lower != "normal" => {
            validate_letter_spacing(&lower)?;
        }
        "line-height" if lower != "normal" => {
            validate_line_height(&lower)?;
        }
        _ => {}
    }

    Ok(())
}

fn validate_bounded_lengths(
    prop: &str,
    lower: &str,
    min_px: f64,
    max_px: f64,
    allow_percent: bool,
) -> Result<(), CssSanitizerRejection> {
    // Strip function calls like rgb(...) / oklch(...) so color numbers aren't mistaken for lengths.
    let outside_fns = strip_function_args(lower);
    for token in outside_fns.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '/') {
        let tok = token.trim();
        if tok.is_empty() {
            continue;
        }
        let Some((num, unit)) = split_number_and_unit(tok) else {
            continue;
        };
        let px_equiv = match unit {
            "" if num == 0.0 => 0.0,
            "" => {
                // Non-zero unitless numbers are invalid for border/outline/shadow lengths.
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::ProtectedUiHidden,
                    format!("Disallowed numeric length `{tok}` in `{prop}`."),
                    Some(prop.to_owned()),
                ));
            }
            "px" => num,
            "rem" | "em" => num * 16.0,
            "pt" => num * (4.0 / 3.0),
            "%" if allow_percent => num,
            _ => {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::ProtectedUiHidden,
                    format!("Disallowed length unit `{unit}` in `{prop}`."),
                    Some(tok.to_owned()),
                ));
            }
        };
        if !px_equiv.is_finite() || px_equiv < min_px || px_equiv > max_px {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                format!("Length `{tok}` in `{prop}` exceeds safe visual bounds."),
                Some(tok.to_owned()),
            ));
        }
    }
    Ok(())
}

fn validate_letter_spacing(lower: &str) -> Result<(), CssSanitizerRejection> {
    let Some((num, unit)) = split_number_and_unit(lower) else {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::ProtectedUiHidden,
            "Unsupported letter-spacing value.",
            Some(lower.to_owned()),
        ));
    };
    let px = match unit {
        "" if num == 0.0 => 0.0,
        "px" => num,
        "em" | "rem" => num * 16.0,
        _ => {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                "Disallowed unit in letter-spacing.",
                Some(lower.to_owned()),
            ));
        }
    };
    if !px.is_finite() || !(-1.0..=8.0).contains(&px) {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::ProtectedUiHidden,
            "letter-spacing is outside safe readability bounds.",
            Some(lower.to_owned()),
        ));
    }
    Ok(())
}

fn validate_line_height(lower: &str) -> Result<(), CssSanitizerRejection> {
    let Some((num, unit)) = split_number_and_unit(lower) else {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::ProtectedUiHidden,
            "Unsupported line-height value.",
            Some(lower.to_owned()),
        ));
    };
    let ok = match unit {
        "" => (1.0..=3.0).contains(&num),
        "px" => (12.0..=64.0).contains(&num),
        "em" | "rem" => (0.8..=4.0).contains(&num),
        "%" => (100.0..=300.0).contains(&num),
        _ => false,
    };
    if !num.is_finite() || !ok {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::ProtectedUiHidden,
            "line-height is outside safe readability bounds.",
            Some(lower.to_owned()),
        ));
    }
    Ok(())
}

fn strip_function_args(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                out.push(' ');
            }
            ')' => {
                depth = depth.saturating_sub(1);
                out.push(' ');
            }
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn split_number_and_unit(tok: &str) -> Option<(f64, &str)> {
    let bytes = tok.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let mut saw_digit = false;
    let mut saw_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            saw_digit = true;
            i += 1;
        } else if b == b'.' && !saw_dot {
            saw_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if !saw_digit {
        return None;
    }
    // Scientific notation (e.g. `1e5px`).
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let exp_start = i;
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let mut exp_digits = false;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            exp_digits = true;
            i += 1;
        }
        if !exp_digits {
            i = exp_start;
        }
    }
    let num = parse_finite_f64(&tok[..i])?;
    let unit = &tok[i..];
    Some((num, unit))
}

fn is_hiding_or_layout_property(prop: &str) -> bool {
    matches!(
        strip_vendor_prefix(prop),
        "display"
            | "visibility"
            | "content-visibility"
            | "opacity"
            | "pointer-events"
            | "content"
            | "position"
            | "inset"
            | "inset-block"
            | "inset-block-start"
            | "inset-block-end"
            | "inset-inline"
            | "inset-inline-start"
            | "inset-inline-end"
            | "top"
            | "right"
            | "bottom"
            | "left"
            | "z-index"
            | "transform"
            | "transform-origin"
            | "scale"
            | "translate"
            | "rotate"
            | "zoom"
            | "filter"
            | "backdrop-filter"
            | "clip"
            | "clip-path"
            | "mask"
            | "mask-image"
            | "width"
            | "height"
            | "min-width"
            | "min-height"
            | "max-width"
            | "max-height"
            | "inline-size"
            | "block-size"
            | "min-inline-size"
            | "min-block-size"
            | "max-inline-size"
            | "max-block-size"
            | "margin"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "margin-inline"
            | "margin-inline-start"
            | "margin-inline-end"
            | "margin-block"
            | "margin-block-start"
            | "margin-block-end"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "padding-inline"
            | "padding-inline-start"
            | "padding-inline-end"
            | "padding-block"
            | "padding-block-start"
            | "padding-block-end"
            | "font-size"
            | "text-indent"
            | "overflow"
            | "overflow-x"
            | "overflow-y"
            | "overflow-inline"
            | "overflow-block"
            | "isolation"
            | "mix-blend-mode"
            | "user-select"
            | "cursor"
            | "appearance"
            | "all"
            | "inert"
            | "contain"
    )
}

fn is_allowed_property(prop: &str) -> bool {
    prop.starts_with("--")
        || matches!(
            prop,
            // Color / surface properties
            "color"
                | "background"
                | "background-color"
                | "background-image"
                | "accent-color"
                | "caret-color"
                | "fill"
                | "stroke"
                | "color-scheme"
                // Border / outline / shadow properties
                | "border"
                | "border-color"
                | "border-top-color"
                | "border-right-color"
                | "border-bottom-color"
                | "border-left-color"
                | "border-width"
                | "border-style"
                | "border-radius"
                | "outline"
                | "outline-color"
                | "outline-style"
                | "outline-width"
                | "box-shadow"
                | "text-shadow"
                // Safe typography properties
                | "font-family"
                | "font-weight"
                | "font-style"
                | "letter-spacing"
                | "line-height"
                | "text-decoration-color"
        )
}

#[derive(Debug)]
struct AttrSelector {
    has_namespace: bool,
    name: String,
    operator: Option<String>,
    value: Option<String>,
}

fn parse_attribute_selectors(lower: &str) -> Result<Vec<AttrSelector>, CssSanitizerRejection> {
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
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
        if b == b'[' {
            let open = i;
            i += 1;
            let mut inner_quote: Option<u8> = None;
            let mut close = None;
            while i < bytes.len() {
                let c = bytes[i];
                if let Some(q) = inner_quote {
                    if c == b'\\' {
                        i += 2;
                        continue;
                    }
                    if c == q {
                        inner_quote = None;
                    }
                    i += 1;
                    continue;
                }
                if c == b'"' || c == b'\'' {
                    inner_quote = Some(c);
                    i += 1;
                    continue;
                }
                if c == b']' {
                    close = Some(i);
                    break;
                }
                i += 1;
            }
            let Some(close_idx) = close else {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::CssParseError,
                    "Unclosed attribute selector.",
                    None,
                ));
            };
            let inner = lower[open + 1..close_idx].trim();
            out.push(parse_single_attr_selector(inner));
            i = close_idx + 1;
            continue;
        }
        i += 1;
    }

    Ok(out)
}

fn parse_single_attr_selector(inner: &str) -> AttrSelector {
    let bytes = inner.as_bytes();
    let mut i = 0;
    let mut has_namespace = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            break;
        }
        if b == b'|' {
            if i > 0 && i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                // Dash-match operator `|=`.
                break;
            }
            has_namespace = true;
            i += 1;
            continue;
        }
        if matches!(b, b'=' | b'~' | b'^' | b'$' | b'*') {
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'|' {
                has_namespace = true;
                i += 2;
                continue;
            }
            break;
        }
        i += 1;
    }

    let name = inner[..i].trim().to_owned();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    let operator = if i + 1 < bytes.len()
        && matches!(bytes[i], b'~' | b'|' | b'^' | b'$' | b'*')
        && bytes[i + 1] == b'='
    {
        let op = inner[i..i + 2].to_owned();
        i += 2;
        Some(op)
    } else if i < bytes.len() && bytes[i] == b'=' {
        i += 1;
        Some("=".to_owned())
    } else {
        None
    };

    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    let value = if operator.is_some() && i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            if let Some(end) = find_closing_quote(inner, i) {
                Some(decode_css_escapes(&inner[i + 1..end]).to_ascii_lowercase())
            } else {
                Some(decode_css_escapes(&inner[i + 1..]).to_ascii_lowercase())
            }
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            Some(decode_css_escapes(&inner[start..i]).to_ascii_lowercase())
        }
    } else {
        None
    };

    AttrSelector {
        has_namespace,
        name,
        operator,
        value,
    }
}

fn has_namespace_pipe_outside_attr(lower: &str) -> bool {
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
            b'|' if bracket_depth == 0 => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn extract_class_and_id_tokens(lower: &str) -> Vec<String> {
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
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
            b'.' | b'#' if bracket_depth == 0 => {
                i += 1;
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                {
                    i += 1;
                }
                if i > start {
                    out.push(lower[start..i].to_owned());
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    out
}

fn role_value_targets_protected_ui(op: Option<&str>, val: Option<&str>) -> bool {
    const PROTECTED_ROLES: &[&str] = &[
        "dialog",
        "alertdialog",
        "alert",
        "navigation",
        "group",
        "button",
        "main",
        "banner",
    ];
    let Some(v) = val else {
        return false;
    };
    let trimmed = v.trim();
    if trimmed.is_empty() {
        return false;
    }
    if PROTECTED_ROLES
        .iter()
        .any(|role| trimmed == *role || trimmed.split_whitespace().any(|w| w == *role))
    {
        return true;
    }
    match op {
        Some("^=") => PROTECTED_ROLES.iter().any(|role| role.starts_with(trimmed)),
        Some("$=") => PROTECTED_ROLES.iter().any(|role| role.ends_with(trimmed)),
        Some("*=") => PROTECTED_ROLES.iter().any(|role| role.contains(trimmed)),
        _ => false,
    }
}

fn validate_selector_safety(
    original: &str,
    lower: &str,
    declarations: &[Declaration],
) -> Result<(), CssSanitizerRejection> {
    // 1. Reject ANY namespace selector containing `|` (e.g. `[*|data-approval]`, `*|div`).
    if has_namespace_pipe_outside_attr(lower) {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedSelector,
            "Namespace selectors are not allowed in theme CSS.",
            Some(original.to_owned()),
        ));
    }

    let attrs = parse_attribute_selectors(lower)?;
    for attr in &attrs {
        if attr.has_namespace || attr.name.contains('|') {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::DisallowedSelector,
                "Attribute namespace selectors are not allowed in theme CSS.",
                Some(original.to_owned()),
            ));
        }

        // 2. Reject attribute exfiltration selectors anywhere (including inside :is()/:where()/:not()/:has()).
        let is_exfil_attr = attr.name == "value"
            || attr.name.starts_with("data-token")
            || attr.name.starts_with("data-auth")
            || attr.name.starts_with("data-password")
            || attr.name.starts_with("data-cookie")
            || (attr.name.starts_with("data-secret") && attr.operator.is_some())
            || (matches!(attr.name.as_str(), "href" | "src") && attr.operator.is_some());
        if is_exfil_attr {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::DisallowedSelector,
                "Selector matches a forbidden attribute or exfiltration pattern.",
                Some(original.to_owned()),
            ));
        }

        // 3. Reject ANY selector targeting protected UI attributes/roles/classes.
        let is_protected_attr = attr.name.starts_with("data-protected-ui")
            || attr.name.starts_with("data-approval")
            || attr.name.starts_with("data-permission")
            || attr.name.starts_with("data-security")
            || attr.name.starts_with("data-handoff")
            || attr.name.starts_with("data-decision")
            || attr.name.starts_with("data-secret")
            || (attr.name == "role"
                && role_value_targets_protected_ui(
                    attr.operator.as_deref(),
                    attr.value.as_deref(),
                ))
            || (matches!(attr.name.as_str(), "class" | "id")
                && attr.value.as_deref().is_some_and(|v| {
                    [
                        "approv",
                        "permis",
                        "secur",
                        "handoff",
                        "decis",
                        "protected-ui",
                    ]
                    .iter()
                    .any(|needle| v.contains(needle))
                }));
        if is_protected_attr {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                "Theme CSS must not target protected UI controls or dialogs.",
                Some(original.to_owned()),
            ));
        }
    }

    // 4. Reject protected class / ID selectors anywhere (including inside :is()/:where()/:not()/:has()).
    for token in extract_class_and_id_tokens(lower) {
        if [
            "approval",
            "permission",
            "security",
            "handoff",
            "decision",
            "protected-ui",
        ]
        .iter()
        .any(|needle| token.contains(needle))
        {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                "Theme CSS must not target protected UI classes or identifiers.",
                Some(original.to_owned()),
            ));
        }
    }

    // 5. Reject forbidden element type selectors anywhere (including inside :is()/:where()/:not()/:has()).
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

    // 6. Reject universal `*` selectors with layout/visibility/content mutations.
    if has_universal_selector(lower)
        && declarations
            .iter()
            .any(|d| is_hiding_or_layout_property(&d.property))
    {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::DisallowedSelector,
            "Universal `*` selector cannot mutate layout, visibility, or content.",
            Some(original.to_owned()),
        ));
    }

    // 7. Reject `html` / `body` selectors outside safe variable/theme scoping.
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

fn strip_important(val: &str) -> &str {
    let trimmed = val.trim();
    if let Some(idx) = trimmed.to_ascii_lowercase().rfind("!important") {
        trimmed[..idx].trim()
    } else {
        trimmed
    }
}

/// Extracts element type selector names outside `[...]` attribute blocks, including inside `:is()`/`:where()`/`:not()`/`:has()`.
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
                    // Inside `:nth-child(2n+1)` or `:not(script)`: ignore `odd`/`even`/`of` keywords.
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

fn normalize_selector_key(sel: &str) -> String {
    sel.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn resolve_color_with_vars(raw: &str, custom_props: &BTreeMap<String, String>) -> Option<Rgba> {
    let cleaned = strip_important(raw);
    if let Some(c) = extract_color_from_shorthand(cleaned) {
        return Some(c);
    }
    let lower = cleaned.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("var(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let mut parts = inner.splitn(2, ',');
        let var_name = parts.next()?.trim();
        if let Some(target_val) = custom_props.get(var_name)
            && let Some(c) = extract_color_from_shorthand(strip_important(target_val))
        {
            return Some(c);
        }
        if let Some(fallback) = parts.next() {
            return extract_color_from_shorthand(fallback.trim());
        }
    }
    None
}

fn validate_rule_contrast(
    declarations: &[Declaration],
    decoded_selectors: &[String],
    contrast_state: &mut StylesheetContrastState,
) -> Result<(), CssSanitizerRejection> {
    let mut props: BTreeMap<&str, &str> = BTreeMap::new();
    for d in declarations {
        let cleaned = strip_important(&d.decoded_value);
        props.insert(d.property.as_str(), cleaned);
        if d.property.starts_with("--") {
            contrast_state
                .custom_props
                .insert(d.property.clone(), cleaned.to_owned());
        }
    }

    let rule_fg = props
        .get("color")
        .and_then(|v| resolve_color_with_vars(v, &contrast_state.custom_props));
    let rule_bg = props
        .get("background-color")
        .or_else(|| props.get("background"))
        .and_then(|v| resolve_color_with_vars(v, &contrast_state.custom_props));

    // Standard `color` + `background-color` / `background` pair within this rule.
    if let (Some(fg), Some(bg)) = (rule_fg, rule_bg) {
        check_pair_contrast("background", bg, "color", fg, MIN_TEXT_CONTRAST)?;
    }

    // Track per-selector `color` and `background` across multiple rules targeting the same selector.
    if rule_fg.is_some() || rule_bg.is_some() {
        for sel in decoded_selectors {
            let key = normalize_selector_key(sel);
            let entry = contrast_state
                .selector_colors
                .entry(key)
                .or_insert((None, None));
            if let Some(bg) = rule_bg {
                entry.0 = Some(bg);
            }
            if let Some(fg) = rule_fg {
                entry.1 = Some(fg);
            }
        }
    }

    // Custom property text pairs within this rule.
    check_custom_prop_pairs(&props)?;

    Ok(())
}

fn check_custom_prop_pairs<S: AsRef<str>>(
    props: &BTreeMap<S, S>,
) -> Result<(), CssSanitizerRejection> {
    let get_prop = |name: &str| -> Option<&str> {
        props
            .iter()
            .find(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v.as_ref())
    };

    const VAR_TEXT_PAIRS: &[(&str, &str)] = &[
        ("--background", "--foreground"),
        ("--surface", "--text"),
        ("--canvas", "--text"),
        ("--card", "--card-foreground"),
    ];
    for &(bg_var, fg_var) in VAR_TEXT_PAIRS {
        if let (Some(bg_raw), Some(fg_raw)) = (get_prop(bg_var), get_prop(fg_var))
            && let (Some(bg), Some(fg)) = (parse_css_color(bg_raw), parse_css_color(fg_raw))
        {
            check_pair_contrast(bg_var, bg, fg_var, fg, MIN_TEXT_CONTRAST)?;
        }
    }

    if let (Some(bg_raw), Some(fg_raw)) = (get_prop("--accent"), get_prop("--accent-foreground"))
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

fn validate_accumulated_contrast(
    state: &StylesheetContrastState,
) -> Result<(), CssSanitizerRejection> {
    check_custom_prop_pairs(&state.custom_props)?;

    for (selector, &(bg_opt, fg_opt)) in &state.selector_colors {
        if let (Some(bg), Some(fg)) = (bg_opt, fg_opt) {
            check_pair_contrast(
                &format!("{selector} background"),
                bg,
                &format!("{selector} color"),
                fg,
                MIN_TEXT_CONTRAST,
            )?;
        }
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
    if !bg.is_finite() || !fg.is_finite() {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::NeedsContrastLow,
            "Theme color contrast could not be verified for non-finite color values.",
            Some(format!("{bg_name}/{fg_name}")),
        ));
    }

    // Do NOT skip transparent backgrounds: contrast cannot be guaranteed when background alpha is 0.
    if bg.a <= 0.0 {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::NeedsContrastLow,
            "Theme color contrast ratio cannot be guaranteed over a fully transparent background.",
            Some(format!("{bg_name}/{fg_name} has alpha 0")),
        ));
    }

    // For semi-transparent backgrounds (alpha < 1.0), composite over both default light and dark
    // canvases and enforce the worst-case contrast ratio.
    let ratio = if bg.a < 1.0 {
        let bg_light = composite_over(bg, DEFAULT_LIGHT_CANVAS);
        let fg_light = composite_over(fg, bg_light);
        let r_light = contrast_ratio(bg_light, fg_light);

        let bg_dark = composite_over(bg, DEFAULT_DARK_CANVAS);
        let fg_dark = composite_over(fg, bg_dark);
        let r_dark = contrast_ratio(bg_dark, fg_dark);

        r_light.min(r_dark)
    } else {
        let effective_fg = composite_over(fg, bg);
        contrast_ratio(bg, effective_fg)
    };

    if !ratio.is_finite() || ratio + 0.005 < min_ratio {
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

impl Rgba {
    fn is_finite(self) -> bool {
        self.r.is_finite() && self.g.is_finite() && self.b.is_finite() && self.a.is_finite()
    }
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

fn parse_finite_f64(s: &str) -> Option<f64> {
    let v = s.trim().parse::<f64>().ok()?;
    v.is_finite().then_some(v)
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
        parse_finite_f64(pct).map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        parse_finite_f64(a).map(|v| v.clamp(0.0, 1.0))
    }
}

fn parse_rgb_channel(s: &str) -> Option<f64> {
    if let Some(pct) = s.strip_suffix('%') {
        parse_finite_f64(pct).map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        parse_finite_f64(s).map(|v| (v / 255.0).clamp(0.0, 1.0))
    }
}

fn parse_rgb_fn(inner: &str) -> Option<Rgba> {
    let (parts, alpha_raw) = split_color_components(inner)?;
    let rgba = Rgba {
        r: parse_rgb_channel(parts[0])?,
        g: parse_rgb_channel(parts[1])?,
        b: parse_rgb_channel(parts[2])?,
        a: parse_alpha(alpha_raw)?,
    };
    rgba.is_finite().then_some(rgba)
}

fn parse_angle_degrees(s: &str) -> Option<f64> {
    let deg = if let Some(v) = s.strip_suffix("deg") {
        parse_finite_f64(v)?
    } else if let Some(v) = s.strip_suffix("rad") {
        parse_finite_f64(v)?.to_degrees()
    } else if let Some(v) = s.strip_suffix("turn") {
        parse_finite_f64(v)? * 360.0
    } else if let Some(v) = s.strip_suffix("grad") {
        parse_finite_f64(v)? * 0.9
    } else {
        parse_finite_f64(s)?
    };
    let normalized = deg.rem_euclid(360.0);
    normalized.is_finite().then_some(normalized)
}

fn parse_percentage(s: &str) -> Option<f64> {
    parse_finite_f64(s.strip_suffix('%')?).map(|v| (v / 100.0).clamp(0.0, 1.0))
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
    let rgba = Rgba {
        r: (r1 + m).clamp(0.0, 1.0),
        g: (g1 + m).clamp(0.0, 1.0),
        b: (b1 + m).clamp(0.0, 1.0),
        a,
    };
    rgba.is_finite().then_some(rgba)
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
        parse_finite_f64(pct)? / 100.0
    } else {
        parse_finite_f64(parts[0])?
    };
    let c = if let Some(pct) = parts[1].strip_suffix('%') {
        parse_finite_f64(pct)? * 0.004
    } else {
        parse_finite_f64(parts[1])?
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

    let rgba = Rgba {
        r: linear_to_srgb(lin_r),
        g: linear_to_srgb(lin_g),
        b: linear_to_srgb(lin_b),
        a: alpha,
    };
    rgba.is_finite().then_some(rgba)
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
            ".a { border-radius: calc(4px + 2px); }",
            ".a { color: attr(data-color); }",
            ".a { animation: spin 1s linear infinite; }",
        ] {
            let err = sanitize_css(bad).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::CssParseError, "{bad}");
        }
    }

    #[test]
    fn enforces_disallowed_resource_url_including_escape_vendor_and_comment_bypass() {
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
            ".a { background-image: -webkit-image-set(\"https://evil.example/a.png\" 1x); }",
            ".a { background-image: -moz-image-set('https://evil.example/a.png' 1x); }",
            ".a { background-image: -\\77 ebkit-image-set(\"https://evil.example/a.png\" 1x); }",
            ".a { background-image: cross-fade(url('/api/assets/a.png'), url('/api/assets/b.png')); }",
            ".a { background-image: -webkit-cross-fade(url('/api/assets/a.png'), url('/api/assets/b.png')); }",
            ".a { background-image: src(\"https://evil.example/a.png\"); }",
            ".a { color: var(--x, \"https://evil.example/a.png\"); }",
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
            ":is(script) { color: #000; }",
            ":where(iframe) { color: #000; }",
            ":has(form) { color: #000; }",
            "input[value^=\"sk-\"] { background: #000; }",
            ":is(input)[value^=a] { color: red; }",
            ":where([value^=\"tok\"]) { color: red; }",
            "a[href^=\"https://\"] { color: #000; }",
            "[src$=\".png\"] { color: #000; }",
            "[data-token^=\"a\"] { color: #000; }",
            "[*|data-approval] { display: none; }",
            "* { display: none; }",
            "body { position: fixed; }",
            "html { padding: 999px; }",
        ] {
            let err = sanitize_css(bad).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::DisallowedSelector, "{bad}");
        }
    }

    #[test]
    fn enforces_protected_ui_hidden_code_including_all_round1_bypass_payloads() {
        for bad in [
            "[data-protected-ui] { display: none; }",
            "[data-approval] { visibility: hidden; }",
            "[data-approval] { display: n\\6f ne; }",
            ":root { --h: none; } [data-approval] { display: var(--h); }",
            "[data-permission] { opacity: 0; }",
            "[data-security] { pointer-events: none; }",
            "[data-handoff] { width: 0px; }",
            "[data-decision] { transform: scale(0); }",
            "[role=\"alertdialog\"] { clip-path: inset(100%); }",
            "[role=\"dialog\"] { left: -9999px; }",
            "[role~=dialog] { color: #111; }",
            "[role=\"dialog\" i] { color: #111; }",
            "[role=navigation] { color: #111; }",
            "[role=group] { color: #111; }",
            "[class*=approv] { color: #111; }",
            ".approval { content-visibility: hidden; }",
            "button { display: none !important; }",
            "main { opacity: 0.05; }",
            ".overlay::before { position: fixed; inset: 0; z-index: 9999; }",
            ":root { display: none; }",
            "div { display: none; }",
            ".x { position: fixed; inset: 0; z-index: 2147483647; }",
            "[data-approval-detail] button::after { content: \"Approve\"; }",
            ".a::after { content: \"Approve\"; }",
            ".a { opacity: calc(0); }",
            ".a { filter: opacity(0); }",
            ".a { scale: 0; }",
            ".a { zoom: 0.01; }",
            ".a { transform: matrix(0,0,0,0,0,0); }",
            ".a { margin: -99999px; }",
            ".a { height: calc(0px); }",
            ".a { d\\69 splay: none; }",
        ] {
            let err = sanitize_css(bad).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::ProtectedUiHidden, "{bad}");
        }
    }

    #[test]
    fn enforces_needs_contrast_low_and_finite_numeric_hardening() {
        // Low-contrast CSS rule (light gray on white).
        let err = sanitize_css(".card { background-color: #ffffff; color: #cccccc; }").unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        // Low-contrast custom property pair within one rule.
        let err = sanitize_css(
            ":root { --background: oklch(0.95 0.01 240); --foreground: oklch(0.85 0.01 240); }",
        )
        .unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        // Split custom property pair across two rules cannot bypass contrast check.
        let err = sanitize_css(":root { --background: #ffffff; } :root { --foreground: #dddddd; }")
            .unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        // Split `background-color` and `color` across two rules on the same selector.
        let err = sanitize_css(".card { background-color: #ffffff; } .card { color: #dddddd; }")
            .unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        // Transparent or near-transparent background does not skip contrast check.
        let err =
            sanitize_css(".card { background-color: transparent; color: #dddddd; }").unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        let err = sanitize_css(".card { background-color: rgba(0, 0, 0, 0.05); color: #ffffff; }")
            .unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::NeedsContrastLow);

        // Non-finite numeric values (NaN / inf) are rejected in CSS color functions and contrast.
        let err = sanitize_css(".card { background-color: #ffffff; color: rgba(1,2,3,NaN); }")
            .unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::CssParseError);
        assert!(parse_css_color("rgba(1,2,3,NaN)").is_none());
        assert!(parse_css_color("rgb(inf, 0, 0)").is_none());
        assert!(parse_css_color("hsl(NaN, 50%, 50%)").is_none());
        assert!(parse_css_color("oklch(NaN 0.1 200)").is_none());
        let nan_pair = check_pair_contrast(
            "bg",
            Rgba {
                r: f64::NAN,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            "fg",
            Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            MIN_TEXT_CONTRAST,
        )
        .unwrap_err();
        assert_eq!(nan_pair.code, CssSanitizerErrorCode::NeedsContrastLow);

        // High-contrast CSS rules and legitimate safe theme CSS pass.
        let ok = sanitize_css(
            ":root { --accent: #0169cc; } .card { background-color: #ffffff; color: #0d0d0d; border-radius: 8px; }",
        );
        assert!(ok.is_ok(), "{ok:?}");

        let ok_media = sanitize_css(
            "@media (prefers-color-scheme: dark) { :root { --canvas: #181818; --text: #ececec; } .card { background-color: #181818; color: #ececec; } }",
        );
        assert!(ok_media.is_ok(), "{ok_media:?}");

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
        assert!(validate_machine_color("rgba(1,2,3,NaN)").is_err());
        assert!(validate_machine_color("rgb(inf, 0, 0)").is_err());
    }

    #[test]
    fn rejects_round2_visual_overlay_transparent_and_tailwind_token_bypasses() {
        for payload in [
            "span { outline: 99999px solid #fff; }",
            "div { box-shadow: 0 0 0 99999px #000; }",
            "button { border-width: 99999px; }",
            "button { color: transparent; }",
            "svg { fill: transparent; stroke: transparent; }",
            "div { --spacing: -999px; }",
            "div { --text-sm: 0px; --text-base: 0px; }",
            "p, span { letter-spacing: -999px; line-height: 0; }",
            "div { --custom-token: 0px; }",
        ] {
            let Err(err) = sanitize_css(payload) else {
                panic!("expected rejection for: {payload}");
            };
            assert_eq!(
                err.code,
                CssSanitizerErrorCode::ProtectedUiHidden,
                "payload={payload}, err={err:?}"
            );
        }

        // Legitimate bounded borders, shadows, typography, and color custom properties still pass.
        let ok = sanitize_css(
            ":root { --accent: #0169cc; --surface-tint: color-mix(in oklch, #0169cc 10%, transparent); } \
             .card { border: 1px solid #2f2f2f; outline: 2px solid #0169cc; box-shadow: 0 2px 8px rgba(0,0,0,0.2); \
                     letter-spacing: 0.02em; line-height: 1.5; color: #0d0d0d; background-color: #ffffff; }",
        );
        assert!(ok.is_ok(), "{ok:?}");
    }
}
