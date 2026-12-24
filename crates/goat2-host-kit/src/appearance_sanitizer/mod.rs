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

mod color;
mod contrast;
mod lexical;
mod properties;
mod selectors;
mod stylesheet;
#[cfg(test)]
mod tests;
mod visible;

use color::*;
pub use color::{Rgba, contrast_ratio, parse_css_color, relative_luminance};
use contrast::*;
pub use lexical::decode_css_escapes;
use lexical::*;
use properties::*;
use selectors::*;
use stylesheet::*;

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
