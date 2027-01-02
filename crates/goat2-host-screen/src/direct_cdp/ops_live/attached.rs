//! The live view's picture of a tab in the person's own Chrome or Aside. GOAT browser shows its owner the plain page. Here
//! the page is one the person is signed in to: remote viewers always get masked frames, while authenticated local-owner
//! self-views skip the redundant redaction double-pass while still enforcing payment/OAuth/internal/DevTools fences.

use crate::direct_cdp::outcome::refused;
use crate::direct_cdp::tab::{TabHandle, TabLifecycleState};
use serde_json::Value;

/// By the address, as the extension judges it before it lets a live frame out (classifySensitivePageUrl in
/// apps/chrome-extension/src/sensitiveSurface.ts).
pub(crate) fn is_payment_or_consent(raw: &str) -> bool {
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

/// Payment, OAuth consent, or browser-internal URLs that must immediately trigger a `Private` wipe.
pub(crate) fn is_internal_or_private_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("chrome://")
        || lower.starts_with("chrome-extension://")
        || lower.starts_with("chrome-untrusted://")
        || lower.starts_with("edge://")
        || lower.starts_with("brave://")
        || lower.starts_with("devtools://")
        || lower.starts_with("view-source:")
        || lower.starts_with("about:settings")
    {
        return true;
    }
    is_payment_or_consent(trimmed)
}

/// The thread that holds the tab, or why the tab may not be shown now.
pub(super) fn holder(handle: &TabHandle, local_owner: bool) -> Result<String, Value> {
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
        TabLifecycleState::UserInControl { ref reason }
            if !local_owner || reason == "canceled_by_user" =>
        {
            return Err(refused("user_in_control"));
        }
        TabLifecycleState::DevtoolsOpen => return Err(refused("devtools_open")),
        _ => {}
    }
    if (handle.browser.policy)().refusal(&url).is_some() {
        return Err(refused("blocked_host"));
    }
    if is_internal_or_private_url(&url) {
        return Err(refused("redaction_refused"));
    }
    Ok(thread)
}

pub(super) async fn picture(handle: &TabHandle) -> Result<image::DynamicImage, Value> {
    let thread = holder(handle, false)?;
    let picture = crate::direct_cdp::ops::masked_running_viewport(handle).await?;
    // The person, another thread or another page may have come while it was taken.
    if holder(handle, false)? != thread {
        return Err(refused("not_owner"));
    }
    Ok(picture)
}
