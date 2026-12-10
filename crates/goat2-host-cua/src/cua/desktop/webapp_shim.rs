//! Safari and Orion web-app windows contain web pages, not desktop app surfaces.
use crate::cua::screen_error::{ScreenRunError, fail};

pub fn refusal(bundle: Option<&str>) -> Option<ScreenRunError> {
    let id = bundle?.trim().to_ascii_lowercase();
    if !["com.apple.safari.webapp", "com.kagi.kagimacos.webapp"]
        .iter()
        .any(|prefix| id.starts_with(prefix))
    {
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
