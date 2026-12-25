//! Rules and declarations: the property allowlist and bounded value checks.

use super::*;

pub(super) fn is_valid_property_name(prop: &str) -> bool {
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

pub(super) fn validate_rule(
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

pub(super) fn validate_declaration_strict(decl: &Declaration) -> Result<(), CssSanitizerRejection> {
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

    // The checks below read the value as text, where an escaped quote or bracket would hide the rest of it.
    if decl.raw_value.contains('\\') {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "A value in theme CSS cannot contain a backslash.",
            Some(prop.to_owned()),
        ));
    }

    // Pass 4: Cap visual extents, reject transparent foregrounds, and restrict custom properties
    // to safe color tokens so allowed properties cannot cover or collapse UI.
    validate_allowed_property_value(prop, &decl.decoded_value)?;

    Ok(())
}

pub(super) fn validate_allowed_property_value(
    prop: &str,
    value: &str,
) -> Result<(), CssSanitizerRejection> {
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
        // A length beside the color would reach whatever property uses the variable.
        let holds_length = strip_function_args(&lower)
            .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '/')
            .any(|token| split_number_and_unit(token).is_some());
        if holds_length {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::ProtectedUiHidden,
                format!("Custom property `{prop}` must hold a color and no length."),
                Some(prop.to_owned()),
            ));
        }
        if visible::is_ink_variable(prop) {
            visible::check_ink(prop, &lower)?;
        }
        return Ok(());
    }

    match prop {
        "color" | "fill" | "stroke" => visible::check_ink(prop, &lower)?,
        // Borders of nested elements add up, and wide ones push Send and Stop out of the window.
        "border" | "border-width" => {
            visible::check_no_hidden_length(prop, &lower)?;
            validate_bounded_lengths(prop, &lower, 0.0, 4.0, false)?;
        }
        "outline" | "outline-width" => {
            visible::check_no_hidden_length(prop, &lower)?;
            validate_bounded_lengths(prop, &lower, 0.0, 16.0, false)?;
        }
        "box-shadow" | "text-shadow" => {
            visible::check_no_hidden_length(prop, &lower)?;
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

pub(super) fn validate_bounded_lengths(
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

pub(super) fn validate_letter_spacing(lower: &str) -> Result<(), CssSanitizerRejection> {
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

pub(super) fn validate_line_height(lower: &str) -> Result<(), CssSanitizerRejection> {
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

/// The value without what is inside its functions, except the fallback of var(): that is a value of its own.
pub(super) fn strip_function_args(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    // Whether each open bracket is a var() whose text still counts.
    let mut open: Vec<bool> = Vec::new();
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        match ch {
            // A bracket inside a string opens and closes nothing.
            '"' | '\'' => {
                while let Some(inner) = chars.next() {
                    if inner == '\\' {
                        chars.next();
                    } else if inner == ch {
                        break;
                    }
                }
            }
            '(' => {
                let counts = open.last().copied().unwrap_or(true);
                let is_var = out.strip_suffix("var").is_some_and(|before| {
                    !before.ends_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_')
                });
                open.push(counts && is_var);
                out.push(' ');
            }
            ')' => {
                open.pop();
                out.push(' ');
            }
            _ if open.last().copied().unwrap_or(true) => out.push(ch),
            _ => {}
        }
    }
    out
}

pub(super) fn split_number_and_unit(tok: &str) -> Option<(f64, &str)> {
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

pub(super) fn is_hiding_or_layout_property(prop: &str) -> bool {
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

pub(super) fn is_allowed_property(prop: &str) -> bool {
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
