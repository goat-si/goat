//! Browser-hosted web app shims contain web pages, not desktop app surfaces: Safari and Orion
//! "Add to Dock" apps run in their own `*.WebApp.*` process, and Chromium-family installed web
//! apps (`<browser bundle>.app.<id>`) host their windows in a shim process too, so the browser
//! surface guard, which keys on the browser's own bundle, would never see them.
use crate::cua::screen_error::{ScreenRunError, fail};

use unicode_general_category::{GeneralCategory, get_general_category};

const SHIM_PREFIXES: &[&str] = &[
    "com.apple.safari.webapp",
    "com.apple.safaritechnologypreview.webapp",
    "com.kagi.kagimacos.webapp",
    "com.google.chrome.app.",
    "com.google.chrome.canary.app.",
    "com.brave.browser.app.",
    "com.microsoft.edgemac.app.",
    "org.chromium.chromium.app.",
];

/// Whether `bundle` is a browser-hosted web app shim. Unicode control and format characters are
/// dropped first, so a hidden mark cannot split the prefix.
pub fn is_shim(bundle: &str) -> bool {
    let id: String = bundle
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    get_general_category(*c),
                    GeneralCategory::Control | GeneralCategory::Format
                )
        })
        .collect::<String>()
        .to_ascii_lowercase();
    let parts: Vec<&str> = id.split('.').collect();
    let webapp_segment = parts
        .iter()
        .enumerate()
        .any(|(index, part)| *part == "webapp" && index + 1 < parts.len());
    SHIM_PREFIXES.iter().any(|prefix| id.starts_with(prefix)) || webapp_segment
}

pub fn refusal(bundle: Option<&str>) -> Option<ScreenRunError> {
    if !is_shim(bundle?) {
        return None;
    }
    const MSG: &str = "Web app windows are not supported on the desktop app surface.";
    let mut error = fail(
        "unsupported",
        "Open the site with screen.openTab({ url }) or ask the person.",
    );
    error.detail = Some("webapp_shim_unsupported".into());
    error.public_message = Some(MSG);
    Some(error)
}
