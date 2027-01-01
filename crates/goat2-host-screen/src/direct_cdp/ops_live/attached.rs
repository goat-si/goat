//! The live view's picture of a tab in the person's own Chrome or Aside. GOAT browser shows its owner the plain page. Here
//! the page is one the person is signed in to, so what an agent's screenshot hides stays hidden, and a payment or
//! consent page is not shown at all.

use crate::direct_cdp::outcome::refused;
use crate::direct_cdp::tab::{TabHandle, TabLifecycleState};
use serde_json::Value;

/// By the address, as the extension judges it before it lets a live frame out (classifySensitivePageUrl in
/// apps/chrome-extension/src/sensitiveSurface.ts).
pub(super) fn is_payment_or_consent(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let path = url.path().to_ascii_lowercase();
    let pays = path
        .split('/')
        .any(|part| matches!(part, "checkout" | "payment" | "payments" | "pay"));
    let asks = |name: &str| url.query_pairs().any(|(key, _)| key == name);
    pays || path.contains("authorize")
        || path.contains("consent")
        || (asks("client_id") && asks("response_type"))
}

/// The thread that holds the tab, or why the tab may not be shown now.
fn holder(handle: &TabHandle) -> Result<String, Value> {
    let Some((state, url, thread)) = handle.with_tab(|t| {
        (
            t.lifecycle_state.clone(),
            t.url.clone(),
            t.thread_key.clone(),
        )
    }) else {
        return Err(refused("tab_closed"));
    };
    match state {
        TabLifecycleState::UserInControl { .. } => return Err(refused("user_in_control")),
        TabLifecycleState::DevtoolsOpen => return Err(refused("devtools_open")),
        _ => {}
    }
    if (handle.browser.policy)().refusal(&url).is_some() {
        return Err(refused("blocked_host"));
    }
    if is_payment_or_consent(&url) {
        return Err(refused("redaction_refused"));
    }
    Ok(thread)
}

pub(super) async fn picture(handle: &TabHandle) -> Result<image::DynamicImage, Value> {
    let thread = holder(handle)?;
    let picture = crate::direct_cdp::ops::masked_running_viewport(handle).await?;
    // The person, another thread or another page may have come while it was taken.
    if holder(handle)? != thread {
        return Err(refused("not_owner"));
    }
    Ok(picture)
}
