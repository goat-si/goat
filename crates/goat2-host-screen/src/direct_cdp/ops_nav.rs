//! Tab lifecycle and navigation ops (parity with tabManager.ts handleOpen / handleListTabs and
//! tabNavActions.ts): open, navigate, history, reload, status, list_tabs, select_tab, claim, keep.

use super::browser::Browser;
use super::ops::race_with_dialog;
use super::outcome::{dispatched_ok, lost_channel, navigation_failed, ok_value, refused};
use super::redact::{redact_observed_with, redact_url_with};
use super::tab::{Controller, LoadWait, OpError, TabEntry, TabHandle};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub(crate) const TITLE_FN: &str = "(function () { return String(document.title || ''); })";
/// Time kept back before the op deadline so a navigation's answer (and a stop) still fits in it.
const NAV_REPLY_RESERVE: std::time::Duration = std::time::Duration::from_millis(250);

/// What a navigation ended as.
enum Nav {
    Done,
    /// A dialog that waits for an answer holds the page. landed: the new document is there already.
    Dialog {
        landed: bool,
    },
    Blocked,
    /// The browser named the error that kept the page from loading.
    Failed,
    Lost,
}

/// Starts a navigation and waits for it to settle (the load event, or a same-document commit).
///
/// The wait never outlives the op deadline: Page.navigate itself answers only once the document's response
/// arrives, and a slow single-page app with a pending request may not fire load for minutes. Shortly before the
/// deadline a navigation whose document committed counts as landed (it keeps loading its subresources); one that
/// never committed is stopped and is lost. A navigation left pending would hold every later page-script call on the
/// tab (observe, read, status) until its own deadline, so the tab could never be observed back to usable.
///
/// A loopback origin is granted to the tab's context for the navigation itself and stays granted only when the
/// navigation landed: a failed, blocked, expired or cancelled one leaves nothing a later page could use.
async fn navigate_to(handle: &TabHandle, url: &str) -> Nav {
    let grant = if handle.browser.egress.allow_loopback {
        handle.with_tab(|t| t.context.grants.begin(url)).flatten()
    } else {
        None
    };
    let nav = drive_navigation(handle, url).await;
    if matches!(nav, Nav::Done | Nav::Dialog { landed: true })
        && let Some(grant) = grant
    {
        grant.commit();
    }
    nav
}

async fn drive_navigation(handle: &TabHandle, url: &str) -> Nav {
    let Some(before) = handle.with_tab(|t| {
        t.load_fired = false;
        t.nav_phase = "loading";
        t.loader_id.clone()
    }) else {
        return Nav::Lost;
    };
    let settle_by = handle
        .deadline
        .checked_sub(NAV_REPLY_RESERVE)
        .unwrap_or(handle.deadline);
    let sent = handle.cdp_until("Page.navigate", json!({"url": url}), settle_by);
    let started = match race_with_dialog(handle, sent).await {
        Ok(Some(started)) => started,
        Ok(None) => return held_by_dialog(handle, &before),
        Err(OpError::Expired) => {
            stop_pending(handle).await;
            return Nav::Lost;
        }
        Err(_) => return Nav::Lost,
    };
    if let Some(error) = started.get("errorText").and_then(Value::as_str) {
        handle.with_tab(|t| t.nav_phase = "failed");
        return if error.contains("ERR_BLOCKED_BY_CLIENT") {
            Nav::Blocked
        } else if error.contains("ERR_ABORTED") || started["isDownload"] == json!(true) {
            // The server answered without a page to show, for example with a download that may be running.
            Nav::Lost
        } else {
            Nav::Failed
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
    let loader = started
        .get("loaderId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    match handle.wait_loaded_until(settle_by).await {
        LoadWait::Loaded => return Nav::Done,
        LoadWait::Dialog => return held_by_dialog(handle, &before),
        LoadWait::Over => {}
    }
    match handle.with_tab(|t| t.loader_id.is_some() && t.loader_id == loader) {
        Some(true) => Nav::Done,
        Some(false) => {
            stop_pending(handle).await;
            Nav::Lost
        }
        None => Nav::Lost,
    }
}

/// A dialog opened while the page `before` was being left.
fn held_by_dialog(handle: &TabHandle, before: &Option<String>) -> Nav {
    let landed = handle.with_tab(|t| {
        let landed = t.loader_id != *before;
        // Until "leave this page?" is answered nothing loads; the browser says so again once it does.
        if !landed && t.dialog.as_ref().is_some_and(|d| d.kind == "beforeunload") {
            t.nav_phase = "loaded";
            t.load_fired = true;
        }
        landed
    });
    landed.map_or(Nav::Lost, |landed| Nav::Dialog { landed })
}

/// The number of the tab's last dialog, for an op that may open one. Err: one waits already, which holds the page
/// and every navigation of it, so nothing is sent.
fn before_leaving(handle: &TabHandle) -> Result<u64, Value> {
    match handle.with_tab(|t| (t.dialog.is_some(), t.dialog_seq)) {
        Some((false, seq)) => Ok(seq),
        Some((true, _)) => Err(refused("dialog_open")),
        None => Err(refused("tab_closed")),
    }
}

/// The dialogs of a navigation: the one that waits for an answer, and those accepted since the dialog `seq`.
async fn dialogs_since(handle: &TabHandle, seq: u64) -> Map<String, Value> {
    let mut value = Map::new();
    if let Some(open) = handle.with_tab(|t| t.dialog.clone()).flatten() {
        value.insert(
            "pendingDialog".into(),
            json!({"seq": open.seq, "type": open.kind, "message": open.message}),
        );
    }
    let accepted = {
        let state = handle.browser.state.lock();
        let state = state.unwrap_or_else(|e| e.into_inner());
        state.frames.page.accepted_since(&handle.tab_id, seq)
    };
    let mut told = Vec::new();
    for dialog in accepted {
        let mut entry = json!({"seq": dialog.seq, "type": dialog.kind, "at": dialog.at});
        if let Some(origin) = &dialog.origin {
            entry["origin"] = json!(safe_page_text(handle, origin, "").await.0);
        }
        told.push(entry);
    }
    if !told.is_empty() {
        value.insert("acceptedDialogs".into(), Value::Array(told));
    }
    value
}

/// The ok answer of a navigation that landed or that a dialog holds.
async fn navigated(handle: &TabHandle, seq: u64) -> Value {
    if let Some(title) = page_title(handle).await {
        handle.with_tab(|t| t.title = title);
    }
    let dialogs = dialogs_since(handle, seq).await;
    dispatched_ok(
        &handle.request_id,
        (!dialogs.is_empty()).then_some(Value::Object(dialogs)),
    )
}

/// Stops a navigation that did not commit by its deadline, within the op's reply reserve, so a later op finds the
/// tab on its previous document instead of behind a pending navigation.
async fn stop_pending(handle: &TabHandle) {
    if handle.cdp("Page.stopLoading", json!({})).await.is_ok() {
        handle.with_tab(|t| {
            if t.nav_phase == "loading" {
                t.nav_phase = "loaded";
                t.load_fired = true;
            }
        });
    }
}

/// The page's title; None while a dialog holds its scripts.
async fn page_title(handle: &TabHandle) -> Option<String> {
    match race_with_dialog(handle, handle.call_world(TITLE_FN, &[])).await {
        Ok(None) => None,
        Ok(Some(Value::String(title))) => Some(title),
        _ => Some(handle.with_tab(|t| t.title.clone()).unwrap_or_default()),
    }
}

/// A page's URL and title as they may leave the host: the static rules plus every cookie and
/// sensitive field value the page holds (a page can put any of them in its title, a query
/// parameter or the fragment). Without a complete read of those values, as while a dialog holds the page's
/// scripts, both are withheld.
pub(crate) async fn safe_page_text(
    handle: &TabHandle,
    raw_url: &str,
    raw_title: &str,
) -> (String, String) {
    let known = race_with_dialog(handle, async {
        Ok(super::ops::known_secrets(handle).await)
    });
    let Ok(Some(Some(secrets))) = known.await else {
        let withheld = crate::secrets::redact::replacement().to_owned();
        return (withheld.clone(), withheld);
    };
    let redactor = super::dynamic_secrets::DynamicSecretRedactor::new(&secrets);
    (
        redact_url_with(raw_url, redactor.as_ref()),
        redact_observed_with(raw_title, redactor.as_ref()),
    )
}

/// A handle on another tab for a read (summaries); None when it closed.
fn read_handle(
    browser: &Arc<Browser>,
    tab_id: &str,
    deadline: tokio::time::Instant,
) -> Option<TabHandle> {
    let (session_id, external_tab_id) =
        browser.with_tab(tab_id, |t| (t.session_id.clone(), t.external_tab_id))?;
    Some(TabHandle {
        browser: browser.clone(),
        tab_id: tab_id.to_owned(),
        session_id,
        external_tab_id,
        request_id: String::new(),
        deadline,
        frame: None,
    })
}

/// Navigates a freshly opened tab and answers the open outcome.
pub(crate) async fn open_navigate(handle: &TabHandle, url: &str) -> Value {
    if let Some(thread) = handle.with_tab(|t| t.thread_key.clone()) {
        let session = handle.browser.grant_session_for(&thread);
        if let Err(err) = handle.browser.origin_grants.check_origin(session, url) {
            return refused(err.wire_code());
        }
    }
    let seq = handle.with_tab(|t| t.dialog_seq).unwrap_or_default();
    if !url.eq_ignore_ascii_case("about:blank") {
        match navigate_to(handle, url).await {
            Nav::Done | Nav::Dialog { landed: true } => {}
            Nav::Blocked => return refused("params_not_allowed"),
            Nav::Failed => return navigation_failed(),
            Nav::Dialog { landed: false } => return lost_channel(),
            Nav::Lost => return lost_channel(),
        }
    }
    let title = page_title(handle).await.unwrap_or_default();
    let Some((final_url, tab_ref)) = handle.with_tab(|t| {
        t.title = title.clone();
        if t.dialog.is_none() {
            t.nav_phase = "loaded";
        }
        (t.url.clone(), t.tab_ref())
    }) else {
        return refused("disconnected");
    };
    let (safe_url, safe_title) = safe_page_text(handle, &final_url, &title).await;
    let mut value = dialogs_since(handle, seq).await;
    value.insert("url".into(), json!(safe_url));
    value.insert("title".into(), json!(safe_title));
    value.insert(
        "_verification".into(),
        json!({"verdict": "confirmed", "evidence": ["observed:tab_opened"]}),
    );
    json!({
        "kind": "ok",
        "tabRef": tab_ref,
        "value": value,
        "receipt": {"kind": "dispatched", "requestId": handle.request_id},
    })
}

/// Whether the person's settings and grants let the agent send this tab to the URL.
fn destination_allowed(handle: &TabHandle, url: &str) -> Result<(), Value> {
    if (handle.browser.policy)().refusal(url).is_some() {
        return Err(refused("blocked_host"));
    }
    let Some(thread) = handle.with_tab(|t| t.thread_key.clone()) else {
        return Ok(());
    };
    let session = handle.browser.grant_session_for(&thread);
    let granted = handle.browser.origin_grants.check_origin(session, url);
    granted.map_err(|err| refused(err.wire_code()))
}

/// navigate.
pub(crate) async fn navigate(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some(url) = request.get("url").and_then(Value::as_str) else {
        return refused("params_not_allowed");
    };
    if !super::egress::is_allowed_navigation_url(url, handle.browser.egress) {
        return refused("params_not_allowed");
    }
    if let Err(refusal) = destination_allowed(handle, url) {
        return refusal;
    }
    let seq = match before_leaving(handle) {
        Ok(seq) => seq,
        Err(refusal) => return refusal,
    };
    match navigate_to(handle, url).await {
        Nav::Done | Nav::Dialog { .. } => navigated(handle, seq).await,
        Nav::Blocked => refused("params_not_allowed"),
        Nav::Failed | Nav::Lost => lost_channel(),
    }
}

async fn history_state(handle: &TabHandle) -> Option<(i64, Vec<(i64, String)>)> {
    // Status refreshes the page before a dialog answer. History can be queued behind the paused script.
    let history = race_with_dialog(handle, handle.cdp("Page.getNavigationHistory", json!({})))
        .await
        .ok()??;
    let index = history.get("currentIndex")?.as_i64()?;
    let ids = history
        .get("entries")?
        .as_array()?
        .iter()
        .filter_map(|e| Some((e["id"].as_i64()?, e["url"].as_str()?.to_owned())))
        .collect();
    Some((index, ids))
}

/// Waits until the URL or document changed from `before` and the main frame finished loading, or a dialog holds it.
async fn wait_moved(handle: &TabHandle, before: &(String, Option<String>)) -> LoadWait {
    loop {
        let Some(changed) = handle.with_tab(|t| t.changed.clone()) else {
            return LoadWait::Over;
        };
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let now = handle.with_tab(|t| {
            let moved = t.url != before.0 || t.loader_id != before.1;
            (moved && t.load_fired, t.dialog.is_some())
        });
        match now {
            Some((true, _)) => return LoadWait::Loaded,
            Some((false, true)) => return LoadWait::Dialog,
            Some((false, false)) => {}
            None => return LoadWait::Over,
        }
        if tokio::time::timeout_at(handle.deadline, notified)
            .await
            .is_err()
        {
            return LoadWait::Over;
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
    let seq = match before_leaving(handle) {
        Ok(seq) => seq,
        Err(refusal) => return refusal,
    };
    let Some((index, ids)) = history_state(handle).await else {
        return refused("unavailable");
    };
    let Some((entry, url)) = usize::try_from(index + step).ok().and_then(|i| ids.get(i)) else {
        return refused("no_history_entry");
    };
    // A person's tab may hold pages navigate would refuse. The extension checks the address itself.
    if handle.external_tab_id.is_some()
        && let Err(refusal) = destination_allowed(handle, url)
    {
        return refusal;
    }
    let Some(before) = handle.with_tab(|t| (t.url.clone(), t.loader_id.clone())) else {
        return refused("tab_closed");
    };
    let sent = handle.cdp("Page.navigateToHistoryEntry", json!({"entryId": entry}));
    let moved = match race_with_dialog(handle, sent).await {
        Ok(Some(_)) => wait_moved(handle, &before).await,
        Ok(None) => LoadWait::Dialog,
        Err(_) => LoadWait::Over,
    };
    match moved {
        LoadWait::Loaded | LoadWait::Dialog => navigated(handle, seq).await,
        LoadWait::Over => lost_channel(),
    }
}

/// reload.
pub(crate) async fn reload(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let ignore_cache = match request.get("ignoreCache") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return refused("params_not_allowed"),
    };
    let seq = match before_leaving(handle) {
        Ok(seq) => seq,
        Err(refusal) => return refusal,
    };
    let Some(before) = handle.with_tab(|t| {
        t.load_fired = false;
        t.nav_phase = "loading";
        t.loader_id.clone()
    }) else {
        return refused("tab_closed");
    };
    // Bounded like navigate_to: a reload whose new document committed landed even when a slow page never fires
    // load; one that never committed is stopped so the tab is not left behind a pending navigation.
    let settle_by = handle
        .deadline
        .checked_sub(NAV_REPLY_RESERVE)
        .unwrap_or(handle.deadline);
    let sent = handle.cdp_until(
        "Page.reload",
        json!({"ignoreCache": ignore_cache}),
        settle_by,
    );
    let ended = match race_with_dialog(handle, sent).await {
        Ok(Some(_)) => handle.wait_loaded_until(settle_by).await,
        Ok(None) => LoadWait::Dialog,
        Err(OpError::Expired) => {
            stop_pending(handle).await;
            return lost_channel();
        }
        Err(_) => return lost_channel(),
    };
    match ended {
        LoadWait::Loaded => {}
        LoadWait::Dialog => match held_by_dialog(handle, &before) {
            Nav::Dialog { landed: true } => {}
            Nav::Dialog { landed: false } => return navigated(handle, seq).await,
            _ => return lost_channel(),
        },
        LoadWait::Over => match handle.with_tab(|t| t.loader_id.is_some() && t.loader_id != before)
        {
            Some(true) => {}
            Some(false) => {
                stop_pending(handle).await;
                return lost_channel();
            }
            None => return lost_channel(),
        },
    }
    handle.with_tab(|t| {
        // A reload always replaces the document (tabNavActions.ts forceCrossDoc).
        t.doc_generation += 1;
        t.world = None;
    });
    navigated(handle, seq).await
}

fn summary_of(
    tab: &TabEntry,
    (url, title): (&str, &str),
    can_back: bool,
    can_forward: bool,
) -> Value {
    let mut summary = json!({
        "tabId": tab.tab_id,
        "url": url,
        "title": title,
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
    if let Some(popup) = &tab.popup {
        // Popup URLs lose query and fragment (tabHandle.ts scrubPopupUrl for popups).
        summary["url"] = Value::String(super::popup::scrub_popup_url(url));
        summary["isPopup"] = Value::Bool(true);
        summary["adopted"] = Value::Bool(popup.adopted);
        if let Some(opener) = &popup.opener {
            summary["openerTabId"] = Value::String(opener.clone());
        }
    }
    summary
}

/// The status summary of the handle's tab.
pub(crate) async fn summary(handle: &TabHandle) -> Result<Value, OpError> {
    let (index, ids) = history_state(handle).await.unwrap_or((0, Vec::new()));
    let len = i64::try_from(ids.len()).unwrap_or(0);
    let (raw_url, raw_title) = handle
        .with_tab(|t| (t.url.clone(), t.title.clone()))
        .ok_or(OpError::Closed)?;
    let (url, title) = safe_page_text(handle, &raw_url, &raw_title).await;
    handle
        .with_tab(|t| summary_of(t, (&url, &title), index > 0, index + 1 < len))
        .ok_or(OpError::Closed)
}

/// status.
pub(crate) async fn status(handle: &TabHandle) -> Value {
    match summary(handle).await {
        Ok(value) => {
            handle.with_tab(|t| t.unknown_effect = false);
            ok_value(value, false)
        }
        Err(_) => match handle
            .browser
            .probe_tab_liveness(&handle.tab_id, handle.deadline)
            .await
        {
            super::stability::TabLiveness::Gone => refused("tab_closed"),
            super::stability::TabLiveness::Alive | super::stability::TabLiveness::Unknown => {
                refused("unavailable")
            }
        },
    }
}

/// list_tabs (history buttons are reported by status; list summaries carry false).
pub(crate) async fn list_tabs(
    browser: &Arc<Browser>,
    thread: &str,
    deadline: tokio::time::Instant,
) -> Value {
    let mut ids: Vec<String> = {
        let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tabs
            .values()
            .filter(|t| t.thread_key == thread)
            .map(|t| t.tab_id.clone())
            .collect()
    };
    ids.sort();
    let mut tabs = Vec::new();
    for id in ids {
        let Some(handle) = read_handle(browser, &id, deadline) else {
            continue;
        };
        let Some((raw_url, raw_title)) =
            browser.with_tab(&id, |t| (t.url.clone(), t.title.clone()))
        else {
            continue;
        };
        let (url, title) = safe_page_text(&handle, &raw_url, &raw_title).await;
        if let Some(summary) =
            browser.with_tab(&id, |t| summary_of(t, (&url, &title), false, false))
        {
            tabs.push(summary);
        }
    }
    let value = json!({"tabs": tabs});
    if super::outcome::fits_value_budget(&value) {
        ok_value(value, false)
    } else {
        refused("unavailable")
    }
}

/// select_tab by id and/or URL (exact URL first, then a partial match).
pub(crate) async fn select_tab(
    browser: &Arc<Browser>,
    thread: &str,
    request: &Map<String, Value>,
    deadline: tokio::time::Instant,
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
    let owned: Vec<_> = {
        let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        let wanted = |t: &&TabEntry| {
            t.thread_key == thread && want_id.as_ref().is_none_or(|id| *id == t.tab_id)
        };
        let owned = state.tabs.values().filter(wanted);
        owned
            .map(|t| {
                let popup = t.popup.is_some();
                (
                    t.tab_id.clone(),
                    t.tab_ref(),
                    t.url.clone(),
                    t.title.clone(),
                    popup,
                )
            })
            .collect()
    };
    // Matched as the agent is shown them, so a url can never test for a secret the reply would hide.
    let mut shown = Vec::new();
    for (tab_id, tab_ref, raw_url, raw_title, is_popup) in owned {
        let Some(handle) = read_handle(browser, &tab_id, deadline) else {
            continue;
        };
        let (url, title) = safe_page_text(&handle, &raw_url, &raw_title).await;
        let url = if is_popup {
            super::popup::scrub_popup_url(&url)
        } else {
            url
        };
        shown.push((tab_id, tab_ref, url, title));
    }
    let exact = |url: &str| want_url.as_ref().is_none_or(|u| url == u);
    let partial = |url: &str| want_url.as_ref().is_none_or(|u| url.contains(u.as_str()));
    let picked = shown
        .iter()
        .position(|(_, _, url, _)| exact(url))
        .or_else(|| shown.iter().position(|(_, _, url, _)| partial(url)));
    let Some((tab_id, tab_ref, url, title)) = picked.map(|at| shown.swap_remove(at)) else {
        return refused("tab_closed");
    };
    // Selecting a popup adopts it (the agent now drives it).
    browser.with_tab(&tab_id, |t| {
        if let Some(popup) = &mut t.popup {
            popup.adopted = true;
        }
    });
    json!({
        "kind": "ok",
        "tabRef": tab_ref,
        "value": {"owner": thread, "url": url, "title": title},
    })
}

/// A named claim must match the same page after masking its address. The per-tab operation lock
/// excludes live-view input, but navigation events can still arrive while the browser answers.
pub(crate) async fn claim(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let binding = if request.contains_key("tabId") {
        let Some((page, raw_url, raw_title, popup)) =
            handle.with_tab(|t| (t.page(), t.url.clone(), t.title.clone(), t.popup.is_some()))
        else {
            return refused("tab_closed");
        };
        let (mut url, title) = safe_page_text(handle, &raw_url, &raw_title).await;
        if popup {
            url = super::popup::scrub_popup_url(&url);
        }
        let origin = |raw: &str| url::Url::parse(raw).ok().map(|u| u.origin());
        if request
            .get("expectedUrl")
            .and_then(Value::as_str)
            .is_some_and(|u| u != url)
            || request
                .get("expectedOrigin")
                .and_then(Value::as_str)
                .is_some_and(|u| origin(u).is_none_or(|expected| Some(expected) != origin(&url)))
        {
            return refused("stale_tab_mention");
        }
        if tokio::time::Instant::now() >= handle.deadline {
            return refused("expired");
        }
        Some((page, raw_url, url, title))
    } else {
        None
    };
    let (reply, reclaimed_from_human) = handle
        .with_tab(|t| {
            if t.live.active
                || matches!(
                    t.lifecycle_state,
                    super::tab::TabLifecycleState::UserInControl { .. }
                )
            {
                return (refused("user_in_control"), false);
            }
            let reply = if let Some((page, raw_url, url, title)) = binding {
                if t.page() != page
                    || t.url != raw_url
                    || request.get("tabRef") != Some(&t.tab_ref())
                {
                    return (refused("stale_tab_mention"), false);
                }
                if let Some(popup) = &mut t.popup {
                    popup.adopted = true;
                }
                json!({"kind": "ok", "tabRef": t.tab_ref(), "value": {"owner": t.thread_key, "url": url, "title": title}})
            } else {
                dispatched_ok(
                    &handle.request_id,
                    Some(json!({"claimed": true, "controller": "agent"})),
                )
            };
            let was_human = t.controller == Controller::Human;
            if was_human {
                t.controller = Controller::Agent;
                t.needs_fresh_observe = true;
                t.surface_generation += 1;
            }
            (reply, was_human)
        })
        .unwrap_or_else(|| (refused("tab_closed"), false));
    if reclaimed_from_human {
        super::webauthn::clear_ceremony(handle).await;
    }
    reply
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

#[cfg(test)]
#[path = "ops_nav_tests.rs"]
mod tests;
