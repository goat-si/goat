//! What the browser itself says about a page of an attached Chrome: content policy, CORS and mixed content.
//!
//! A page cannot notice `Log.enable`, unlike the console (ops_logs_console.rs), so the extension turns it on whenever it takes a
//! tab. It tells three kinds of messages in its own words, with nothing of the page in them, and only from the time it has
//! the tab (apps/chrome-extension/src/browserMessages.ts).

use super::super::tab::TabEntry;
use super::RequestOwner;
use serde_json::Value;

/// Keeps one message of an attached tab. One of another site's frame comes without its text and is only counted.
pub(crate) fn record(tab: &mut TabEntry, params: &Value) {
    let entry = &params["entry"];
    let (Some(at), Some(_)) = (entry["timestamp"].as_f64(), tab.external_tab_id) else {
        return;
    };
    let Some(text) = entry["text"].as_str() else {
        tab.logs.dropped += 1;
        return;
    };
    let kind = match entry["level"].as_str() {
        Some("error") => "console.error",
        Some("warning") => "console.warn",
        Some("verbose") => "console.debug",
        _ => "console.info",
    };
    let (owner, logged) = (RequestOwner::default(), Some((at, None)));
    tab.logs.push(owner, kind, text.to_owned(), None, logged);
}
