//! Contrast checks between the colors a stylesheet or theme sets.

use super::*;

pub(super) fn resolve_color_with_vars(
    raw: &str,
    custom_props: &BTreeMap<String, String>,
) -> Option<Rgba> {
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

pub(super) fn validate_rule_contrast(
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

pub(super) fn check_custom_prop_pairs<S: AsRef<str>>(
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

pub(super) fn validate_accumulated_contrast(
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

pub(super) fn extract_color_from_shorthand(raw: &str) -> Option<Rgba> {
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

pub(super) fn check_pair_contrast(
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
