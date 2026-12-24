//! Selector safety: attribute, class, id and type selectors that could hide protected UI.

use super::*;

#[derive(Debug)]
pub(super) struct AttrSelector {
    pub(super) has_namespace: bool,
    pub(super) name: String,
    pub(super) operator: Option<String>,
    pub(super) value: Option<String>,
}

pub(super) fn parse_attribute_selectors(
    lower: &str,
) -> Result<Vec<AttrSelector>, CssSanitizerRejection> {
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

pub(super) fn parse_single_attr_selector(inner: &str) -> AttrSelector {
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

pub(super) fn has_namespace_pipe_outside_attr(lower: &str) -> bool {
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

pub(super) fn extract_class_and_id_tokens(lower: &str) -> Vec<String> {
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

pub(super) fn role_value_targets_protected_ui(op: Option<&str>, val: Option<&str>) -> bool {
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

pub(super) fn validate_selector_safety(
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

pub(super) fn is_safe_root_theme_property(prop: &str) -> bool {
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

/// The value without the !important at its end. Anywhere else, as in a string, the word is part of the value.
pub(super) fn strip_important(val: &str) -> &str {
    let trimmed = val.trim();
    let before = trimmed.len().checked_sub("important".len()).and_then(|at| {
        let (before, word) = trimmed.split_at_checked(at)?;
        let before = word.eq_ignore_ascii_case("important").then_some(before)?;
        before.trim_end().strip_suffix('!')
    });
    before.map_or(trimmed, str::trim_end)
}

/// Extracts element type selector names outside `[...]` attribute blocks, including inside `:is()`/`:where()`/`:not()`/`:has()`.
pub(super) fn extract_type_selectors(lower: &str) -> Vec<String> {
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

pub(super) fn has_universal_selector(lower: &str) -> bool {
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

pub(super) fn split_top_level(input: &str, sep: char) -> Vec<&str> {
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

pub(super) fn normalize_selector_key(sel: &str) -> String {
    sel.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}
