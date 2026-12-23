//! Lexical pass: comment stripping, CSS escapes, disallowed primitives and resource URLs, value functions.

use super::*;

pub(super) fn strip_vendor_prefix(name: &str) -> &str {
    for prefix in ["-webkit-", "-moz-", "-ms-", "-o-"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return rest;
        }
    }
    name
}

pub(super) fn is_resource_or_exec_function(lower_name: &str) -> bool {
    matches!(
        strip_vendor_prefix(lower_name),
        "url" | "src" | "expression" | "image-set" | "cross-fade"
    )
}

fn next_char_or_reject(input: &str, index: usize) -> Result<char, CssSanitizerRejection> {
    input[index..].chars().next().ok_or_else(|| {
        CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Unexpected end of CSS input.",
            None,
        )
    })
}

pub(super) fn strip_comments_and_validate_lexical(
    input: &str,
) -> Result<String, CssSanitizerRejection> {
    strip_comments_impl(input, true)
}

pub(super) fn strip_comments_compact(input: &str) -> Result<String, CssSanitizerRejection> {
    strip_comments_impl(input, false)
}

pub(super) fn strip_comments_impl(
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
                let ch = next_char_or_reject(input, i)?;
                out.push(ch);
                i += ch.len_utf8();
                let next_ch = next_char_or_reject(input, i)?;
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
            let ch = next_char_or_reject(input, i)?;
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
            let ch = next_char_or_reject(input, i)?;
            out.push(ch);
            i += ch.len_utf8();
            if i < bytes.len() {
                let next_ch = next_char_or_reject(input, i)?;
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

        let ch = next_char_or_reject(input, i)?;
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

pub(super) fn has_unquoted_html_tag(css: &str) -> bool {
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

pub(super) fn consume_css_ident_raw(s: &str, start: usize) -> usize {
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
                let Some(ch) = s[i..].chars().next() else {
                    break;
                };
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

pub(super) fn check_disallowed_primitives_and_urls(css: &str) -> Result<(), CssSanitizerRejection> {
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
            let ch = next_char_or_reject(css, i)?;
            i += ch.len_utf8();
        }
    }

    Ok(())
}

pub(super) fn contains_ident_followed_by(lower: &str, ident: &str, ch: char) -> bool {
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

pub(super) fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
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

pub(super) fn find_closing_quote(s: &str, open_idx: usize) -> Option<usize> {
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

pub(super) fn contains_string_token(s: &str) -> bool {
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

pub(super) fn contains_non_finite_numeric_token(s: &str) -> bool {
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
pub(super) fn scan_value_functions(
    raw_val: &str,
    resource_only: bool,
) -> Result<(), CssSanitizerRejection> {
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
                let ch = next_char_or_reject(raw_val, i)?;
                i += ch.len_utf8();
            }
        }
    }

    Ok(())
}

pub(super) fn validate_resource_url(raw_arg: &str) -> Result<(), CssSanitizerRejection> {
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
