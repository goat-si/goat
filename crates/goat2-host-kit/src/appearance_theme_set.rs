//! Pure planning of an agent's `appearance.theme_set`: what it changes (environment theme, layout, both, or a
//! clear) after every check the host runs before asking for approval. The host adds the policy gate, the run fence
//! and the write. Moved out of goat2-host-core with the layout slots (devlog 2026-12-11 prompt themes).

use goat2_contracts::{
    AppearanceLayoutSlots, AppearanceThemeSetInput, CssSanitizerErrorCode, CssSanitizerRejection,
    EnvironmentThemeRecord,
};

use crate::appearance_review::AgentAppearanceWrite;
use crate::appearance_sanitizer::{sanitize_css, validate_theme_colors};

/// A checked `appearance.theme_set`: the change and the theme's sanitized CSS (also returned to the agent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeSetPlan {
    pub write: AgentAppearanceWrite,
    pub sanitized_css: Option<String>,
}

fn parse_error(message: &str, detail: &str) -> CssSanitizerRejection {
    CssSanitizerRejection::new(
        CssSanitizerErrorCode::CssParseError,
        message,
        Some(detail.to_owned()),
    )
}

/// Checks the call and says what it changes. `updated_at` stamps a published theme.
pub fn plan_theme_set(
    args: &AppearanceThemeSetInput,
    updated_at: &str,
) -> Result<ThemeSetPlan, CssSanitizerRejection> {
    if args.clear == Some(true) {
        // Clear is the default look: no environment theme and no layout.
        return Ok(ThemeSetPlan {
            write: AgentAppearanceWrite {
                theme: Some(None),
                layout: Some(AppearanceLayoutSlots::default()),
            },
            sanitized_css: None,
        });
    }
    let layout = args.layout.clone().map(checked_layout).transpose()?;
    let touches_theme = args.theme_id.is_some()
        || args.label.is_some()
        || args.appearance.is_some()
        || args.colors.is_some()
        || args.variants.is_some()
        || args.css.is_some()
        || args.marks.is_some();
    if !touches_theme && args.layout.is_some() {
        // Layout only: the colors on screen (whatever palette is active) stay as they are.
        return Ok(ThemeSetPlan {
            write: AgentAppearanceWrite {
                theme: None,
                layout: layout.clone(),
            },
            sanitized_css: None,
        });
    }
    let (theme, sanitized_css) = checked_theme(args, updated_at)?;
    Ok(ThemeSetPlan {
        write: AgentAppearanceWrite {
            theme: Some(Some(theme)),
            layout: layout.clone(),
        },
        sanitized_css,
    })
}

/// Checks a layout and returns its stored form: the font scale clamped into its range, font family names trimmed.
pub fn checked_layout(
    mut layout: AppearanceLayoutSlots,
) -> Result<AppearanceLayoutSlots, CssSanitizerRejection> {
    crate::appearance_layout::validate_layout(&layout)?;
    if let Some(typography) = &mut layout.typography {
        if let Some(scale) = &mut typography.font_scale {
            *scale = goat2_contracts::FontScale(scale.get().clamp(
                goat2_contracts::MIN_FONT_SCALE,
                goat2_contracts::MAX_FONT_SCALE,
            ));
        }
        for value in [
            &mut typography.ui_font_family,
            &mut typography.mono_font_family,
        ]
        .into_iter()
        .flatten()
        {
            *value = value.trim().to_owned();
        }
    }
    Ok(layout)
}

fn checked_theme(
    args: &AppearanceThemeSetInput,
    updated_at: &str,
) -> Result<(EnvironmentThemeRecord, Option<String>), CssSanitizerRejection> {
    let id = args.theme_id.as_deref().unwrap_or("environment").trim();
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(parse_error(
            "Invalid themeId.",
            "Use 1..=128 ASCII letters, digits, hyphens, or underscores.",
        ));
    }
    let label = args.label.as_deref().unwrap_or(id).trim();
    if label.is_empty() || label.chars().count() > 128 || label.chars().any(char::is_control) {
        return Err(parse_error(
            "Invalid theme label.",
            "Provide a non-empty label up to 128 characters.",
        ));
    }
    let appearance = args.appearance.as_deref().unwrap_or("dark").trim();
    if appearance != "light" && appearance != "dark" {
        return Err(parse_error(
            "Invalid theme appearance.",
            "appearance must be \"light\" or \"dark\".",
        ));
    }
    let colors = args.colors.clone().unwrap_or_default();
    if !colors.is_empty() {
        validate_theme_colors(&colors)?;
    }
    if let Some(variants) = &args.variants {
        for map in [&variants.light, &variants.dark].into_iter().flatten() {
            validate_theme_colors(map)?;
        }
    }
    let sanitized_css = match args.css.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(sanitize_css(raw)?),
        _ => None,
    };
    let theme = EnvironmentThemeRecord {
        id: id.to_owned(),
        label: label.to_owned(),
        appearance: appearance.to_owned(),
        colors,
        variants: args.variants.clone(),
        css: sanitized_css.clone(),
        // The host keeps the picture of the same theme id (appearance_review::apply_agent_write).
        background_image: None,
        marks: args.marks.clone(),
        updated_at: updated_at.to_owned(),
    };
    Ok((theme, sanitized_css))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_only(scale: f64) -> AppearanceThemeSetInput {
        serde_json::from_value(serde_json::json!({
            "clientRequestId": "k",
            "layout": {"typography": {"uiFont": "inter", "fontScale": scale}}
        }))
        .unwrap()
    }

    fn planned_scale(scale: f64) -> f64 {
        let plan = plan_theme_set(&layout_only(scale), "2026-12-11T00:00:00.000Z").unwrap();
        plan.write
            .layout
            .unwrap()
            .typography
            .unwrap()
            .font_scale
            .unwrap()
            .get()
    }

    #[test]
    fn font_scale_is_clamped_into_its_range() {
        assert_eq!(planned_scale(2.0), goat2_contracts::MAX_FONT_SCALE);
        assert_eq!(planned_scale(0.5), goat2_contracts::MIN_FONT_SCALE);
        assert_eq!(planned_scale(1.05), 1.05);
    }

    #[test]
    fn typography_alone_is_a_layout_only_write() {
        let plan = plan_theme_set(&layout_only(1.0), "2026-12-11T00:00:00.000Z").unwrap();
        assert_eq!(plan.write.theme, None);
    }
}
