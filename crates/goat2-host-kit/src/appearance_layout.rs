//! Pure validation of `appearance.theme_set` layout slots ([AppearanceLayoutSlots]).
//!
//! The enums are closed by serde; this checks `toolbarVisibility`: only the accessories in
//! [HIDEABLE_TOOLBAR_ACCESSORIES] may be hidden, a protected control
//! ([PROTECTED_TOOLBAR_CONTROLS]: send, stop, approval, auth, settings, ...) set to false is
//! `PROTECTED_UI_HIDDEN`, and any other key is `CSS_PARSE_ERROR`. No CSS is involved: GOAT's own
//! stylesheet applies the slots, so the raw CSS rules (no `display`, `visibility`, `opacity`,
//! `z-index`, ...) stay as strict as before. `typography` takes allowlisted presets, local font family names of safe
//! characters only (never a URL or `@font-face`) and a finite font scale.

use goat2_contracts::{
    AppearanceLayoutSlots, AppearanceTypography, CssSanitizerErrorCode, CssSanitizerRejection,
    HIDEABLE_TOOLBAR_ACCESSORIES, MAX_FONT_FAMILY_CHARS, MAX_FONT_SCALE, MAX_SIDEBAR_ROW_SPACERS,
    MIN_FONT_SCALE, PROTECTED_TOOLBAR_CONTROLS, SidebarRowSlots, SidebarRowSlotsError,
};

/// Most `toolbarVisibility` entries (every known key once).
const MAX_VISIBILITY_KEYS: usize = 16;

use goat2_contracts::is_safe_font_family as valid_font_family;

fn check_typography(typography: &AppearanceTypography) -> Result<(), CssSanitizerRejection> {
    if let Some(scale) = typography.font_scale
        && !scale.get().is_finite()
    {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "typography.fontScale must be a finite number.",
            Some(format!("{MIN_FONT_SCALE}..={MAX_FONT_SCALE}")),
        ));
    }
    for (field, name) in [
        ("uiFontFamily", &typography.ui_font_family),
        ("monoFontFamily", &typography.mono_font_family),
    ] {
        if let Some(name) = name
            && !valid_font_family(name)
        {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Invalid local font family name.",
                Some(format!(
                    "typography.{field}: 1 to {MAX_FONT_FAMILY_CHARS} letters, digits, spaces, '-', '_' or '.'"
                )),
            ));
        }
    }
    Ok(())
}

fn check_row_slots(slots: &SidebarRowSlots) -> Result<(), CssSanitizerRejection> {
    let (code, why) = match slots.validate() {
        Ok(()) => return Ok(()),
        Err(SidebarRowSlotsError::TitleHidden) => (
            CssSanitizerErrorCode::ProtectedUiHidden,
            "title must stay visible".to_owned(),
        ),
        Err(SidebarRowSlotsError::SpacerHidden) => (
            CssSanitizerErrorCode::CssParseError,
            "hidden cannot name spacer".to_owned(),
        ),
        Err(SidebarRowSlotsError::TooManySpacers) => (
            CssSanitizerErrorCode::CssParseError,
            format!("at most {MAX_SIDEBAR_ROW_SPACERS} spacers"),
        ),
        Err(SidebarRowSlotsError::Repeated(kind)) => (
            CssSanitizerErrorCode::CssParseError,
            format!("{kind:?} appears more than once"),
        ),
        Err(SidebarRowSlotsError::RepeatedLine) => (
            CssSanitizerErrorCode::CssParseError,
            "keep names a line more than once".to_owned(),
        ),
    };
    Err(CssSanitizerRejection::new(
        code,
        "Invalid sidebarRowSlots.",
        Some(why),
    ))
}

/// Checks one layout. Ok means every slot can be applied as is (a font scale outside its range is clamped by the
/// caller, [crate::appearance_theme_set::plan_theme_set]).
pub fn validate_layout(layout: &AppearanceLayoutSlots) -> Result<(), CssSanitizerRejection> {
    if let Some(typography) = &layout.typography {
        check_typography(typography)?;
    }
    if let Some(slots) = &layout.sidebar_row_slots {
        check_row_slots(slots)?;
    }
    let Some(visibility) = &layout.toolbar_visibility else {
        return Ok(());
    };
    if visibility.len() > MAX_VISIBILITY_KEYS {
        return Err(CssSanitizerRejection::new(
            CssSanitizerErrorCode::CssParseError,
            "Too many toolbarVisibility entries.",
            Some(format!("at most {MAX_VISIBILITY_KEYS}")),
        ));
    }
    for (key, shown) in visibility {
        if PROTECTED_TOOLBAR_CONTROLS.contains(&key.as_str()) {
            if !shown {
                return Err(CssSanitizerRejection::new(
                    CssSanitizerErrorCode::ProtectedUiHidden,
                    "Layout cannot hide a protected control.",
                    Some(format!(
                        "toolbarVisibility.{key} must stay visible; hideable: {}",
                        HIDEABLE_TOOLBAR_ACCESSORIES.join(", ")
                    )),
                ));
            }
            continue;
        }
        if !HIDEABLE_TOOLBAR_ACCESSORIES.contains(&key.as_str()) {
            return Err(CssSanitizerRejection::new(
                CssSanitizerErrorCode::CssParseError,
                "Unknown toolbarVisibility accessory.",
                Some(format!(
                    "{}; hideable: {}",
                    truncate(key),
                    HIDEABLE_TOOLBAR_ACCESSORIES.join(", ")
                )),
            ));
        }
    }
    Ok(())
}

fn truncate(key: &str) -> String {
    key.chars().filter(|c| !c.is_control()).take(48).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn with_visibility(entries: &[(&str, bool)]) -> AppearanceLayoutSlots {
        AppearanceLayoutSlots {
            toolbar_visibility: Some(
                entries
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), *v))
                    .collect::<BTreeMap<_, _>>(),
            ),
            ..AppearanceLayoutSlots::default()
        }
    }

    #[test]
    fn empty_and_enum_only_layouts_pass() {
        assert!(validate_layout(&AppearanceLayoutSlots::default()).is_ok());
        let layout: AppearanceLayoutSlots = serde_json::from_value(serde_json::json!({
            "composerStyle": "minimal", "toolbarDensity": "comfortable", "cornerRadius": "sharp",
            "sidebarStyle": "compact", "chatWidth": "wide"
        }))
        .unwrap();
        assert!(validate_layout(&layout).is_ok());
    }

    #[test]
    fn hideable_accessories_may_be_hidden_or_shown() {
        assert!(
            validate_layout(&with_visibility(&[
                ("attach", false),
                ("voice", false),
                ("contextStrip", true)
            ]))
            .is_ok()
        );
    }

    #[test]
    fn protected_controls_can_never_be_hidden() {
        for key in PROTECTED_TOOLBAR_CONTROLS {
            let err = validate_layout(&with_visibility(&[(key, false)])).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::ProtectedUiHidden, "{key}");
            // Saying a protected control is shown is harmless.
            assert!(
                validate_layout(&with_visibility(&[(key, true)])).is_ok(),
                "{key}"
            );
        }
    }

    #[test]
    fn a_non_finite_font_scale_is_refused() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let layout = AppearanceLayoutSlots {
                typography: Some(goat2_contracts::AppearanceTypography {
                    font_scale: Some(goat2_contracts::FontScale(bad)),
                    ..Default::default()
                }),
                ..AppearanceLayoutSlots::default()
            };
            assert_eq!(
                validate_layout(&layout).unwrap_err().code,
                CssSanitizerErrorCode::CssParseError
            );
        }
    }

    fn with_family(ui: &str) -> AppearanceLayoutSlots {
        AppearanceLayoutSlots {
            typography: Some(goat2_contracts::AppearanceTypography {
                ui_font_family: Some(ui.to_owned()),
                mono_font_family: Some(ui.to_owned()),
                ..Default::default()
            }),
            ..AppearanceLayoutSlots::default()
        }
    }

    #[test]
    fn local_font_family_names_in_any_script_are_accepted() {
        for name in [
            "D2Coding",
            "Maple Mono",
            "Berkeley Mono",
            "Paperlogy",
            "나눔스퀘어",
            "Noto Sans CJK KR",
            "源ノ角ゴシック",
            "JetBrains Mono NL 2.304",
            "Iosevka_Term-Extended",
        ] {
            assert!(validate_layout(&with_family(name)).is_ok(), "{name}");
        }
    }

    #[test]
    fn local_font_family_names_that_could_escape_css_are_refused() {
        let long = "a".repeat(65);
        for name in [
            "",
            "   ",
            "Evil\"; } body { display: none",
            "Evil'",
            "x;y",
            "x{y",
            "x}y",
            "x\\61",
            "x\ny",
            "x/*y",
            "url(https://example.invalid/font.woff2)",
            "@import x",
            "x,y",
            "x<y",
            long.as_str(),
        ] {
            let err = validate_layout(&with_family(name)).unwrap_err();
            assert_eq!(err.code, CssSanitizerErrorCode::CssParseError, "{name:?}");
        }
    }

    #[test]
    fn row_slots_take_each_item_once_and_never_hide_the_title() {
        let check = |slots: serde_json::Value| {
            let layout: AppearanceLayoutSlots =
                serde_json::from_value(serde_json::json!({ "sidebarRowSlots": slots })).unwrap();
            validate_layout(&layout).map_err(|e| e.code)
        };
        let ok = serde_json::json!({
            "top": ["projectIcon", "projectName", "spacer", "time"],
            "middle": ["title:wrap"],
            "bottom": ["environment:wide", "spacer", "terminals", "subagents", "pullRequest", "issues", "agents"],
            "hidden": ["branch:wide"],
            "keep": ["middle", "bottom"]
        });
        assert_eq!(check(ok), Ok(()));
        assert_eq!(check(serde_json::json!({})), Ok(()));
        assert_eq!(check(serde_json::json!({"top": vec!["spacer"; 6]})), Ok(()));
        for title in ["title", "title:truncate", "title:wrap"] {
            assert_eq!(
                check(serde_json::json!({ "hidden": [title] })),
                Err(CssSanitizerErrorCode::ProtectedUiHidden)
            );
        }
        for bad in [
            serde_json::json!({"hidden": ["spacer"]}),
            serde_json::json!({"top": ["spacer", "spacer", "spacer", "spacer"], "bottom": ["spacer", "spacer", "spacer"]}),
            serde_json::json!({"top": ["time"], "hidden": ["time"]}),
            serde_json::json!({"top": ["branch"], "bottom": ["branch:compact"]}),
            serde_json::json!({"keep": ["middle", "middle"]}),
        ] {
            assert_eq!(
                check(bad.clone()),
                Err(CssSanitizerErrorCode::CssParseError),
                "{bad}"
            );
        }
    }

    #[test]
    fn unknown_accessories_are_refused_by_name() {
        let err = validate_layout(&with_visibility(&[("sidebar", false)])).unwrap_err();
        assert_eq!(err.code, CssSanitizerErrorCode::CssParseError);
        assert!(err.detail.unwrap().starts_with("sidebar;"));
        let many: Vec<(String, bool)> = (0..17).map(|i| (format!("k{i}"), true)).collect();
        let layout = AppearanceLayoutSlots {
            toolbar_visibility: Some(many.into_iter().collect()),
            ..AppearanceLayoutSlots::default()
        };
        assert_eq!(
            validate_layout(&layout).unwrap_err().code,
            CssSanitizerErrorCode::CssParseError
        );
    }
}
