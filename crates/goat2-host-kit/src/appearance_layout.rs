//! Pure validation of `appearance.theme_set` layout slots ([AppearanceLayoutSlots]).
//!
//! The enums are closed by serde; this checks `toolbarVisibility`: only the accessories in
//! [HIDEABLE_TOOLBAR_ACCESSORIES] may be hidden, a protected control
//! ([PROTECTED_TOOLBAR_CONTROLS]: send, stop, approval, auth, settings, ...) set to false is
//! `PROTECTED_UI_HIDDEN`, and any other key is `CSS_PARSE_ERROR`. No CSS is involved: GOAT's own
//! stylesheet applies the slots, so the raw CSS rules (no `display`, `visibility`, `opacity`,
//! `z-index`, ...) stay as strict as before.

use goat2_contracts::{
    AppearanceLayoutSlots, CssSanitizerErrorCode, CssSanitizerRejection,
    HIDEABLE_TOOLBAR_ACCESSORIES, PROTECTED_TOOLBAR_CONTROLS,
};

/// Most `toolbarVisibility` entries (every known key once).
const MAX_VISIBILITY_KEYS: usize = 16;

/// Checks one layout. Ok means every slot can be applied as is.
pub fn validate_layout(layout: &AppearanceLayoutSlots) -> Result<(), CssSanitizerRejection> {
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
