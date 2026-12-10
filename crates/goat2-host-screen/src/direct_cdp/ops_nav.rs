//! Tab lifecycle and navigation ops (parity with tabManager.ts handleOpen / handleListTabs and
//! tabNavActions.ts): open, navigate, history, reload, status, list_tabs, select_tab, claim, keep.

use super::browser::Browser;
use super::outcome::{dispatched_ok, lost_channel, ok_value, refused};
use super::redact::{redact_observed_text, redact_url};
use super::tab::{Controller, OpError, TabEntry, TabHandle};
use serde_json::{Map, Value, json};
use std::sync::Arc;

const TITLE_FN: &str = "(function () { return String(document.title || ''); })";

/// What a navigation ended as.
enum Nav {
    Done,
    Blocked,
    Lost,
}

/// Starts a navigation and waits for it to settle (the load event, or a same-document commit).
async fn navigate_to(handle: &TabHandle, url: &str) -> Nav {
    let browser = &handle.browser;
    if browser.egress.allow_loopback {
        handle.with_tab(|t| t.context.grants.grant(url));
    }
    let Some(before) = handle.with_tab(|t| {
        t.load_fired = false;
        t.nav_phase = "loading";
        t.url.clone()
    }) else {
        return Nav::Lost;
    };
    let started = match handle.cdp("Page.navigate", json!({"url": url})).await {
        Ok(started) => started,
        Err(_) => return Nav::Lost,
    };
    if let Some(error) = started.get("errorText").and_then(Value::as_str) {
        handle.with_tab(|t| t.nav_phase = "failed");
        return if error.contains("ERR_BLOCKED_BY_CLIENT") {
            Nav::Blocked
        } else {
            Nav::Lost
        };
    }
    if started.get("loaderId").is_none() {
        // Same-document navigation: committed already.
        handle.with_tab(|t| {
            t.load_fired = true;
            t.nav_phase = "loaded";
        });
        return Nav::Done;
    }
    let _ = before;
    if handle.wait_loaded().await {
        Nav::Done
    } else {
        Nav::Lost
    }
}

async fn page_title(handle: &TabHandle) -> String {
    match handle.call_world(TITLE_FN, &[]).await {
        Ok(Value::String(title)) => title,
        _ => handle.with_tab(|t| t.title.clone()).unwrap_or_default(),
    }
}

/// Navigates a freshly opened tab and answers the open outcome.
pub(crate) async fn open_navigate(handle: &TabHandle, url: &str) -> Value {
    if !url.eq_ignore_ascii_case("about:blank") {
        match navigate_to(handle, url).await {
            Nav::Done => {}
            Nav::Blocked => return refused("params_not_allowed"),
            Nav::Lost => return lost_channel(),
        }
    }
    let title = page_title(handle).await;
    let Some((final_url, tab_ref)) = handle.with_tab(|t| {
        t.title = title.clone();
        t.nav_phase = "loaded";
        (t.url.clone(), t.tab_ref())
    }) else {
        return refused("disconnected");
    };
    json!({
        "kind": "ok",
        "tabRef": tab_ref,
        "value": {
            "url": redact_url(&final_url),
            "title": redact_observed_text(&title),
            "_verification": {"verdict": "confirmed", "evidence": ["observed:tab_opened"]},
        },
        "receipt": {"kind": "dispatched", "requestId": handle.request_id},
    })
}

/// navigate.
pub(crate) async fn navigate(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some(url) = request.get("url").and_then(Value::as_str) else {
        return refused("params_not_allowed");
    };
    if !super::egress::is_allowed_navigation_url(url, handle.browser.egress) {
        return refused("params_not_allowed");
    }
    if (handle.browser.policy)().refusal(url).is_some() {
        return refused("blocked_host");
    }
    match navigate_to(handle, url).await {
        Nav::Done => {
            let title = page_title(handle).await;
            handle.with_tab(|t| t.title = title);
            dispatched_ok(&handle.request_id, None)
        }
        Nav::Blocked => refused("params_not_allowed"),
        Nav::Lost => lost_channel(),
    }
}

async fn history_state(handle: &TabHandle) -> Option<(i64, Vec<i64>)> {
    let history = handle
        .cdp("Page.getNavigationHistory", json!({}))
        .await
        .ok()?;
    let index = history.get("currentIndex")?.as_i64()?;
    let ids = history
        .get("entries")?
        .as_array()?
        .iter()
        .filter_map(|e| e.get("id").and_then(Value::as_i64))
        .collect();
    Some((index, ids))
}

/// Waits until the URL or document changed from `before` and the main frame finished loading.
async fn wait_moved(handle: &TabHandle, before: &(String, Option<String>)) -> bool {
    loop {
        let Some((moved, loaded, changed)) = handle.with_tab(|t| {
            (
                t.url != before.0 || t.loader_id != before.1,
                t.load_fired,
                t.changed.clone(),
            )
        }) else {
            return false;
        };
        if moved && loaded {
            return true;
        }
        let notified = changed.notified();
        if tokio::time::timeout_at(handle.deadline, notified)
            .await
            .is_err()
        {
            return false;
        }
    }
}

/// history (back / forward).
pub(crate) async fn history(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let step = match request.get("direction").and_then(Value::as_str) {
        Some("back") => -1,
        Some("forward") => 1,
        _ => return refused("params_not_allowed"),
    };
    let Some((index, ids)) = history_state(handle).await else {
        return refused("unavailable");
    };
    let Some(&entry) = usize::try_from(index + step).ok().and_then(|i| ids.get(i)) else {
        return refused("no_history_entry");
    };
    let Some(before) = handle.with_tab(|t| (t.url.clone(), t.loader_id.clone())) else {
        return refused("tab_closed");
    };
    if handle
        .cdp("Page.navigateToHistoryEntry", json!({"entryId": entry}))
        .await
        .is_err()
    {
        return lost_channel();
    }
    if wait_moved(handle, &before).await {
        let title = page_title(handle).await;
        handle.with_tab(|t| t.title = title);
        dispatched_ok(&handle.request_id, None)
    } else {
        lost_channel()
    }
}

/// reload.
pub(crate) async fn reload(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let ignore_cache = match request.get("ignoreCache") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return refused("params_not_allowed"),
    };
    handle.with_tab(|t| {
        t.load_fired = false;
        t.nav_phase = "loading";
    });
    if handle
        .cdp("Page.reload", json!({"ignoreCache": ignore_cache}))
        .await
        .is_err()
    {
        return lost_channel();
    }
    if !handle.wait_loaded().await {
        return lost_channel();
    }
    let title = page_title(handle).await;
    handle.with_tab(|t| {
        t.title = title;
        // A reload always replaces the document (tabNavActions.ts forceCrossDoc).
        t.doc_generation += 1;
        t.world = None;
    });
    dispatched_ok(&handle.request_id, None)
}

fn summary_of(tab: &TabEntry, can_back: bool, can_forward: bool) -> Value {
    let mut summary = json!({
        "tabId": tab.tab_id,
        "url": redact_url(&tab.url),
        "title": redact_observed_text(&tab.title),
        "loading": tab.nav_phase == "loading",
        "canGoBack": can_back,
        "canGoForward": can_forward,
        "controller": if tab.controller == Controller::Human { "human" } else { "agent" },
        "navPhase": tab.nav_phase,
        "surfaceGeneration": tab.surface_generation,
        "kept": tab.kept.is_some(),
    });
    if let Some(Some(reason)) = &tab.kept {
        summary["keptReason"] = Value::String(reason.clone());
    }
    summary
}

/// The status summary of the handle's tab.
pub(crate) async fn summary(handle: &TabHandle) -> Result<Value, OpError> {
    let (index, ids) = history_state(handle).await.unwrap_or((0, Vec::new()));
    let len = i64::try_from(ids.len()).unwrap_or(0);
    handle
        .with_tab(|t| summary_of(t, index > 0, index + 1 < len))
        .ok_or(OpError::Closed)
}

/// status.
pub(crate) async fn status(handle: &TabHandle) -> Value {
    match summary(handle).await {
        Ok(value) => {
            handle.with_tab(|t| t.unknown_effect = false);
            ok_value(value, false)
        }
        Err(_) => refused("tab_closed"),
    }
}

fn owned_tabs(browser: &Browser, thread: &str) -> Vec<Value> {
    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let mut tabs: Vec<&TabEntry> = state
        .tabs
        .values()
        .filter(|t| t.thread_key == thread)
        .collect();
    tabs.sort_by(|a, b| a.tab_id.cmp(&b.tab_id));
    tabs.into_iter()
        .map(|t| summary_of(t, false, false))
        .collect()
}

/// list_tabs (history buttons are reported by status; list summaries carry false).
pub(crate) fn list_tabs(browser: &Arc<Browser>, thread: &str) -> Value {
    let value = json!({"tabs": owned_tabs(browser, thread)});
    if super::outcome::fits_value_budget(&value) {
        ok_value(value, false)
    } else {
        refused("unavailable")
    }
}

/// select_tab by id and/or URL (exact URL first, then a partial match).
pub(crate) fn select_tab(
    browser: &Arc<Browser>,
    thread: &str,
    request: &Map<String, Value>,
) -> Value {
    let want_id = match request.get("tabId") {
        None => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::String(_)) => None,
        Some(_) => return refused("params_not_allowed"),
    };
    let want_url = match request.get("url") {
        None => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::String(_)) => None,
        Some(_) => return refused("params_not_allowed"),
    };
    if want_id.is_none() && want_url.is_none() {
        return refused("params_not_allowed");
    }
    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let owned: Vec<&TabEntry> = state
        .tabs
        .values()
        .filter(|t| t.thread_key == thread)
        .collect();
    let matches_url = |t: &TabEntry, exact: bool| {
        want_url.as_ref().is_none_or(|u| {
            if exact {
                &t.url == u
            } else {
                t.url.contains(u.as_str())
            }
        })
    };
    let chosen = if let Some(id) = &want_id {
        owned
            .iter()
            .find(|t| &t.tab_id == id && matches_url(t, false))
            .copied()
    } else {
        owned
            .iter()
            .find(|t| matches_url(t, true))
            .or_else(|| owned.iter().find(|t| matches_url(t, false)))
            .copied()
    };
    let Some(tab) = chosen else {
        return refused("tab_closed");
    };
    json!({
        "kind": "ok",
        "tabRef": tab.tab_ref(),
        "value": {"owner": thread, "url": redact_url(&tab.url), "title": redact_observed_text(&tab.title)},
    })
}

/// claim.
pub(crate) fn claim(handle: &TabHandle) -> Value {
    handle.with_tab(|t| {
        if t.controller == Controller::Human {
            t.controller = Controller::Agent;
            t.needs_fresh_observe = true;
            t.surface_generation += 1;
        }
    });
    dispatched_ok(
        &handle.request_id,
        Some(json!({"claimed": true, "controller": "agent"})),
    )
}

/// keep.
pub(crate) fn keep(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let reason = match request.get("reason") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return refused("params_not_allowed"),
    };
    handle.with_tab(|t| t.kept = Some(reason.clone()));
    let mut value = json!({"kept": true});
    if let Some(reason) = reason {
        value["reason"] = Value::String(reason);
    }
    dispatched_ok(&handle.request_id, Some(value))
}
