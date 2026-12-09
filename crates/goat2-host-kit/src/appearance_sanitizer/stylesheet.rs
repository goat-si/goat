//! Stylesheet walk: at-rule preludes, media and supports queries, rule blocks and declarations.

use super::*;

#[derive(Default, Clone)]
pub(super) struct StylesheetContrastState {
    pub(super) custom_props: BTreeMap<String, String>,
    pub(super) selector_colors: BTreeMap<String, (Option<Rgba>, Option<Rgba>)>,
}

pub(super) fn parse_and_validate_stylesheet(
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

pub(super) fn scan_prelude(
    css: &str,
    start: usize,
) -> Result<(&str, u8, usize), CssSanitizerRejection> {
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

pub(super) fn find_matching_brace(css: &str, open_idx: usize) -> Option<usize> {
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

pub(super) fn validate_media_query(query: &str) -> Result<(), CssSanitizerRejection> {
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

pub(super) fn validate_supports_query(query: &str) -> Result<(), CssSanitizerRejection> {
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
pub(super) struct Declaration {
    pub(super) property: String,
    pub(super) raw_value: String,
    pub(super) decoded_value: String,
}

pub(super) fn parse_declarations(body: &str) -> Result<Vec<Declaration>, CssSanitizerRejection> {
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
