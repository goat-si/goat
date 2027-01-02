//! The browser's event loop: the Fetch egress guard, auto-attached targets, frame tracking, tab
//! lifecycle and dialogs. Events are handled in order; anything that needs a CDP round trip runs
//! in its own task so a slow call never holds up the next paused request.

#[path = "events_screencast.rs"]
mod screencast;
#[path = "events_transport.rs"]
mod transport;

#[cfg(test)]
pub(crate) use transport::handle_transport_event;
pub(crate) use transport::run_transport_events;

use super::browser::{Browser, SessionRole, State};
use super::guard::{self, PausedRequest};
use super::oopif::LogSource;
use super::tab::{AcceptedDialog, Controller, PendingDialog, call_while, sanitize_dialog_location};
use super::transport::{CdpError, CdpEvent, CdpEvents, CdpTarget};
use serde_json::{Value, json};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::time::Instant;

/// Bounded COOP/process-swap reattach window for external tabs (PRD Part 6 §4.1).
#[allow(dead_code)] // reason: wired by ChromeExtensionEngine in PR E4
pub(crate) const COOP_REATTACH_WINDOW: Duration = Duration::from_millis(2_000);

/// How long a setup or verdict call on a paused target may take.
const CALL_BUDGET: Duration = Duration::from_secs(10);

pub(crate) async fn run(browser: Weak<Browser>, mut events: CdpEvents) {
    while let Some(event) = events.recv().await {
        let Some(browser) = browser.upgrade() else {
            return;
        };
        handle(&browser, event);
    }
    // The connection closed: every tab is gone with the browser.
    if let Some(browser) = browser.upgrade() {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = state.tabs.keys().cloned().collect();
        for id in ids {
            state.drop_tab(&id);
        }
        drop(state);
        browser.attached.notify_waiters();
    }
}

fn str_at<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

/// The tab whose main session sent this event, if any.
fn tab_of_session(browser: &Browser, session: Option<&str>) -> Option<String> {
    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    match state.sessions.get(session?) {
        Some(SessionRole::Tab(tab)) => Some(tab.clone()),
        _ => None,
    }
}

/// The tab owning this main or child OOPIF session, if any.
fn tab_of_session_or_child(browser: &Browser, session: Option<&str>) -> Option<String> {
    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    match state.sessions.get(session?) {
        Some(SessionRole::Tab(tab)) => Some(tab.clone()),
        Some(SessionRole::Child { tab: Some(t), .. }) => Some(t.clone()),
        _ => None,
    }
}

fn handle(browser: &Arc<Browser>, event: CdpEvent) {
    handle_with_target(browser, event, None);
}

pub(super) fn handle_with_target(
    browser: &Arc<Browser>,
    event: CdpEvent,
    raw_target: Option<&CdpTarget>,
) {
    let session = event.session_id.as_deref();
    let params = &event.params;
    match event.method.as_str() {
        super::transport::EVENTS_MARK => {
            if let Some(id) = params.get("id").and_then(Value::as_u64) {
                browser.transport.events_marked(id);
            }
        }
        "Fetch.requestPaused" => on_request_paused(browser, session, raw_target, params),
        "Target.attachedToTarget" => on_attached(browser, session, raw_target, params),
        "Target.detachedFromTarget" => {
            if let Some(detached) = str_at(params, "/sessionId") {
                let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                match state.sessions.get(detached).cloned() {
                    Some(SessionRole::Tab(tab)) => {
                        state.drop_tab(&tab);
                    }
                    Some(SessionRole::Child { .. }) => {
                        super::stability::cleanup_detached_oopif(
                            &mut state,
                            Some(detached),
                            None,
                            None,
                        );
                    }
                    None => {}
                }
            }
        }
        "Target.targetDestroyed" => {
            if let Some(target) = str_at(params, "/targetId") {
                let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                state.new_pages.forget(target);
                let tab = state
                    .tabs
                    .values()
                    .find(|t| t.target_id == target)
                    .map(|t| t.tab_id.clone());
                if let Some(tab) = tab {
                    state.drop_tab(&tab);
                } else {
                    super::stability::cleanup_detached_oopif(&mut state, None, None, Some(target));
                }
            }
        }
        "Target.targetCrashed" | "Target.crashed" => {
            if let Some(target) = str_at(params, "/targetId") {
                let tab_info = {
                    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.new_pages.forget(target);
                    let found = state
                        .tabs
                        .values()
                        .find(|t| t.target_id == target)
                        .map(|t| (t.tab_id.clone(), t.external_tab_id.is_none()));
                    if found.is_none() {
                        super::stability::cleanup_detached_oopif(
                            &mut state,
                            None,
                            None,
                            Some(target),
                        );
                    }
                    found
                };
                if let Some((tab_id, headless)) = tab_info {
                    super::stability::spawn_crashed_tab_recovery(
                        browser,
                        tab_id,
                        headless,
                        CALL_BUDGET,
                    );
                }
            }
        }
        "Inspector.targetCrashed" => {
            if let Some(tab_id) = tab_of_session(browser, session) {
                let headless = browser
                    .with_tab(&tab_id, |t| t.external_tab_id.is_none())
                    .unwrap_or(false);
                super::stability::spawn_crashed_tab_recovery(
                    browser,
                    tab_id,
                    headless,
                    CALL_BUDGET,
                );
            }
        }
        "Target.targetInfoChanged" => {
            if let (Some(target), Some(title)) = (
                str_at(params, "/targetInfo/targetId"),
                str_at(params, "/targetInfo/title"),
            ) {
                let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(tab) = state.tabs.values_mut().find(|t| t.target_id == target) {
                    tab.title = title.to_owned();
                }
            }
        }
        "Page.frameAttached" => {
            if let (Some(frame), Some(parent)) =
                (str_at(params, "/frameId"), str_at(params, "/parentFrameId"))
            {
                browser
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .frames
                    .attached(frame, parent);
            }
        }
        "Page.frameDetached" => {
            // A "swap" is the frame moving to a process of its own: its child session has just
            // attached and takes over, so nothing about the frame is gone.
            if let Some(frame) = str_at(params, "/frameId")
                && str_at(params, "/reason") != Some("swap")
            {
                let tab = tab_of_session_or_child(browser, session);
                let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                super::stability::cleanup_detached_oopif(&mut state, None, Some(frame), None);
                if let Some(entry) = tab.and_then(|t| state.tabs.get_mut(&t)) {
                    entry.network.frame_left(frame);
                    entry.network.frame_gone(frame);
                }
            }
        }
        "Page.frameStartedNavigating" => {
            let kind = str_at(params, "/navigationType").unwrap_or_default();
            if let (Some(frame), Some(loader)) =
                (str_at(params, "/frameId"), str_at(params, "/loaderId"))
                && !matches!(kind, "sameDocument" | "historySameDocument")
            {
                let history = kind == "historyDifferentDocument";
                on_frame_leaves(browser, session, frame, loader, history);
            }
        }
        "Page.frameNavigated" => on_frame_navigated(browser, session, params),
        "Page.navigatedWithinDocument" => {
            let (Some(frame), Some(url)) = (str_at(params, "/frameId"), str_at(params, "/url"))
            else {
                return;
            };
            let tab = tab_of_session(browser, session);
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            state.frames.moved_within(frame, url);
            if let Some(entry) = tab.and_then(|t| state.tabs.get_mut(&t))
                && entry.main_frame_id == frame
            {
                entry.url = url.to_owned();
                entry.changed.notify_waiters();
            }
        }
        "Page.frameStartedLoading"
        | "Page.frameStoppedLoading"
        | "Page.lifecycleEvent"
        | "Page.loadEventFired" => {
            screencast::on_lifecycle(browser, session, &event.method, params);
        }
        "Page.screencastFrame" | "Page.screencastVisibilityChanged" => {
            screencast::on_screencast(browser, session, &event.method, params);
        }
        "Page.javascriptDialogOpening" => {
            if let Some(tab) = tab_of_session_or_child(browser, session) {
                let kind = str_at(params, "/type").unwrap_or("alert").to_owned();
                let message = crate::secrets::redact::replacement().to_owned();
                let (origin, url) = sanitize_dialog_location(str_at(params, "/url"));
                dialog_ended(browser, &tab, false);
                let accept = browser.with_tab(&tab, |t| {
                    t.dialog_seq = t.dialog_seq.saturating_add(1);
                    let dialog = PendingDialog {
                        seq: t.dialog_seq,
                        kind,
                        // The dialog blocks the page's scripts, so the field values it might quote cannot
                        // be read to redact them: the message is withheld (its kind still shows).
                        message,
                        origin,
                        url,
                    };
                    // A headless tab the agent drives never waits on "leave this page?". A person's tab asks the
                    // person. An attached Chrome tab shows the question too: it is the person's own browser, and the
                    // agent answers it with the dialog op, which does not wait behind the navigation.
                    if dialog.kind == "beforeunload"
                        && t.controller == Controller::Agent
                        && t.external_tab_id.is_none()
                    {
                        return Some(dialog);
                    }
                    t.dialog = Some(dialog);
                    t.changed.notify_waiters();
                    None
                });
                if let Some(dialog) = accept.flatten() {
                    accept_beforeunload(browser, tab, reply_target(session, raw_target), dialog);
                }
            }
        }
        "Input.dragIntercepted" => {
            if let (Some(tab), Some(data)) = (
                tab_of_session_or_child(browser, session),
                params.get("data"),
            ) {
                let target = reply_target(session, raw_target);
                let watched = {
                    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                    let watched = state.frames.page.is_watching_drag(&tab, &target);
                    state.frames.page.drag_reported(&tab, data);
                    watched
                };
                browser.with_tab(&tab, |t| t.changed.notify_waiters());
                if browser.virtual_screen_headed && !watched {
                    let browser = browser.clone();
                    tokio::spawn(async move {
                        let cancel = json!({
                            "type": "dragCancel",
                            "x": 0,
                            "y": 0,
                            "data": {"items": [], "dragOperationsMask": 1},
                        });
                        let _ = browser
                            .call_target(
                                &target,
                                "Input.dispatchDragEvent",
                                cancel,
                                Instant::now() + CALL_BUDGET,
                            )
                            .await;
                    });
                }
            }
        }
        "Page.javascriptDialogClosed" => {
            if let Some(tab) = tab_of_session_or_child(browser, session) {
                let accepted = params.get("result").and_then(Value::as_bool) == Some(true);
                dialog_ended(browser, &tab, accepted);
                browser.with_tab(&tab, |t| {
                    t.dialog = None;
                    t.changed.notify_waiters();
                });
            }
        }
        "Page.fileChooserOpened" => {
            if let Some(tab) = tab_of_session_or_child(browser, session) {
                browser.with_tab(&tab, |t| {
                    let Some(pending) = &mut t.pending_file_chooser else {
                        return;
                    };
                    if !pending.accepting
                        || pending.selection.is_some()
                        || Some(pending.session_id.as_str()) != session
                        || Some(pending.frame_id.as_str()) != str_at(params, "/frameId")
                    {
                        return;
                    }
                    let node = params["backendNodeId"].as_u64().unwrap_or(0);
                    let mode = str_at(params, "/mode").unwrap_or("selectSingle");
                    pending.selection = Some((node, mode.to_owned()));
                    t.changed.notify_waiters();
                });
            }
        }
        "Browser.downloadWillBegin" if session.is_none() => {
            super::ops_download::on_begin(browser, params);
        }
        "Browser.downloadProgress" if session.is_none() => {
            super::ops_download::on_progress(browser, params);
        }
        // Headless tabs announce downloads on the browser session too; only attached Chrome tabs need
        // this one, for the URL their extension's report leaves out.
        "Page.downloadWillBegin" => {
            if let Some(tab) = tab_of_session(browser, session) {
                browser.with_tab(&tab, |t| {
                    if t.external_tab_id.is_some() {
                        super::ops_download::on_external_begin(t, params);
                    }
                });
            }
        }
        "Log.entryAdded" => {
            if let Some(tab) = tab_of_session(browser, session) {
                browser.with_tab(&tab, |t| super::ops_logs::record_browser_message(t, params));
            }
        }
        // The tab's console, exceptions and requests (ops_logs.rs, network_record.rs).
        method if method.starts_with("Runtime.") || method.starts_with("Network.") => {
            if method == "Network.webSocketCreated" {
                on_socket_created(browser, session, params);
            }
            if let (Some(session), Some(tab)) = (session, tab_of_session_or_child(browser, session))
            {
                let (source, unjudged, document) = {
                    let blocked_hosts = (browser.policy)().blocked_hosts;
                    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                    if method.starts_with("Runtime.")
                        && super::ops_logs::is_off(&state, &tab, session)
                    {
                        return;
                    }
                    if super::ops_logs::withhold_orphan(&mut state, &tab, session, method, params) {
                        return;
                    }
                    let source = super::oopif::log_source(
                        &mut state,
                        &tab,
                        session,
                        method,
                        params,
                        &blocked_hosts,
                    );
                    let unjudged = super::ops_logs::unjudged(&state, &tab, session, method, params);
                    let frame = match &source {
                        Some(LogSource::Frame(frame)) => Some(frame.as_str()),
                        _ => state.tabs.get(&tab).map(|t| t.main_frame_id.as_str()),
                    };
                    let document = frame.and_then(|frame| state.frames.loader.get(frame));
                    let document = document.map(|(_, loader)| loader.clone());
                    (source, unjudged, document)
                };
                let frame = match &source {
                    Some(LogSource::Frame(frame)) => Some(frame.as_str()),
                    _ => None,
                };
                browser.with_tab(&tab, |t| {
                    if method == "Network.loadingFailed"
                        && let Some(id) = str_at(params, "/requestId")
                    {
                        t.network.navigation_failed(id);
                    }
                    let child = Some(session).filter(|s| *s != t.session_id);
                    if source.is_some() {
                        let from = super::ops_logs::LogOrigin {
                            session,
                            of_child_session: child.is_some(),
                            child: frame,
                            unjudged,
                            document,
                        };
                        t.logs.record_from(&from, method, params);
                    }
                    // The network record holds the tab's own session only (network_record.rs).
                    if child.is_none() && method.starts_with("Network.") {
                        let page = super::network_record::PageFacts {
                            main_frame_id: &t.main_frame_id,
                            url: &t.url,
                            frame_sessions: &t.frame_sessions,
                            external: t.external_tab_id.is_some(),
                        };
                        let at = chrono::Utc::now().timestamp_millis();
                        t.network.record(method, params, &page, at, Instant::now());
                    }
                });
                // What the page logs or sends may be a field value it clears next.
                if source.is_some()
                    && matches!(
                        method,
                        "Runtime.consoleAPICalled"
                            | "Runtime.exceptionThrown"
                            | "Network.webSocketFrameSent"
                    )
                {
                    if let Some(frame) = frame {
                        super::oopif::sweep_after_child_log(browser, &tab, session, frame);
                    } else {
                        super::ops_logs::sweep_after_log(browser, &tab);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Lets the proxy pass a WebSocket a loopback page of a tab opens to another port of this computer.
/// Only the tab's own session counts: a frame of another process is never taken for the page. A data:
/// frame shares the page's process and Chromium leaves the URL of its scripts out, so a socket no named
/// script opened stays refused, and so does one opened while the tab leaves its page: the next page may have.
fn on_socket_created(browser: &Browser, session: Option<&str>, params: &Value) {
    let Some(url) = str_at(params, "/url") else {
        return;
    };
    let named_script = params
        .pointer("/initiator/stack/callFrames")
        .and_then(Value::as_array)
        .is_some_and(|frames| {
            frames
                .iter()
                .filter_map(|f| str_at(f, "/url"))
                .any(|source| !source.is_empty() && !source.starts_with("data:"))
        });
    if !named_script {
        return;
    }
    let policy = (browser.policy)();
    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(SessionRole::Tab(tab)) = session.and_then(|s| state.sessions.get(s))
        && let Some(entry) = state.tabs.get(tab)
        && !entry.network.is_leaving(&entry.main_frame_id, None)
    {
        let grants = &entry.context.grants;
        guard::note_socket(&entry.url, url, &policy, browser.egress, grants);
    }
}

/// The target that answers an event: the one it came from.
fn reply_target(session: Option<&str>, raw_target: Option<&CdpTarget>) -> CdpTarget {
    match (raw_target, session) {
        (Some(target), _) => target.clone(),
        (None, Some(session)) => CdpTarget::session(session.to_owned()),
        (None, None) => CdpTarget::browser(),
    }
}

fn dialog_ended(browser: &Browser, tab: &str, accepted: bool) {
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    state.frames.page.dialog_ended(tab, accepted);
}

/// Whether the question may still be answered for the agent. One that waits on a tab the person took meanwhile is
/// shown to them; one that ended needs no answer.
fn may_still_accept(state: &mut State, tab: &str, dialog: &PendingDialog) -> bool {
    let events = &mut state.frames.page;
    if !events.is_accepting(tab, dialog.seq) {
        return false;
    }
    let Some(entry) = state.tabs.get_mut(tab) else {
        return false;
    };
    if entry.controller == Controller::Agent {
        return true;
    }
    events.dialog_not_accepted(tab, dialog.seq);
    entry.dialog = Some(dialog.clone());
    entry.changed.notify_waiters();
    false
}

/// Lets an agent's tab leave a page that asks to stay, and keeps a record that its unsaved work was left. The
/// record comes first, so the navigation the answer sets free finds it. A dialog the browser would not close is
/// shown like any other.
fn accept_beforeunload(
    browser: &Arc<Browser>,
    tab: String,
    target: CdpTarget,
    dialog: PendingDialog,
) {
    {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        let state = &mut *state;
        let record = AcceptedDialog {
            seq: dialog.seq,
            kind: dialog.kind.clone(),
            origin: dialog.origin.clone(),
            at: chrono::Utc::now().timestamp_millis(),
        };
        let tabs = &state.tabs;
        let is_open = |id: &str| tabs.contains_key(id);
        state.frames.page.dialog_accepted(&tab, record, is_open);
    }
    let browser = browser.clone();
    tokio::spawn(async move {
        let call = browser.call_target(
            &target,
            "Page.handleJavaScriptDialog",
            json!({"accept": true}),
            Instant::now() + CALL_BUDGET,
        );
        let allowed = |state: &mut State| may_still_accept(state, &tab, &dialog);
        let Some(answer) = call_while(&browser, call, allowed).await else {
            return;
        };
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        let state = &mut *state;
        let events = &mut state.frames.page;
        let Err(error) = answer else {
            // Another question may have opened since: only this one is settled here.
            if events.is_accepting(&tab, dialog.seq) {
                events.dialog_ended(&tab, true);
            }
            tracing::info!("direct CDP: a page that asked to stay was left for the agent");
            return;
        };
        let gone = matches!(&error, CdpError::Protocol { message, .. } if message.contains("No dialog is showing"));
        let is_open = !gone && events.is_accepting(&tab, dialog.seq);
        events.dialog_not_accepted(&tab, dialog.seq);
        if let Some(entry) = state.tabs.get_mut(&tab)
            && is_open
        {
            entry.dialog = Some(dialog);
            entry.changed.notify_waiters();
        }
    });
}

fn on_request_paused(
    browser: &Arc<Browser>,
    session: Option<&str>,
    raw_target: Option<&CdpTarget>,
    params: &Value,
) {
    let reply_target = reply_target(session, raw_target);
    // An older Chrome does not announce navigations; their paused requests do.
    if str_at(params, "/resourceType") == Some("Document")
        && let (Some(frame), Some(loader)) =
            (str_at(params, "/frameId"), str_at(params, "/networkId"))
    {
        on_frame_leaves(browser, session, frame, loader, false);
    }
    let is_browser_level = session.is_none()
        && raw_target.is_none_or(|t| t.external_tab_id.is_none() && t.session_id.is_none());
    let allowed = guard_allows(browser, session, is_browser_level, params);
    if !allowed && let Some(sender) = super::fetch_fence::unknown_sender(browser, params) {
        let (browser, session) = (browser.clone(), session.map(str::to_owned));
        let params = params.clone();
        tokio::spawn(async move {
            let session = session.as_deref();
            let allows = |state: &mut State| {
                guard_judges(&browser, state, session, is_browser_level, &params)
            };
            let allowed = sender.judge(&browser, allows).await;
            answer_paused(&browser, session, reply_target, &params, allowed);
        });
        return;
    }
    answer_paused(browser, session, reply_target, params, allowed);
}

/// Sends the guard's decision for one paused request, or the answer of the route that claims it.
fn answer_paused(
    browser: &Arc<Browser>,
    session: Option<&str>,
    reply_target: CdpTarget,
    params: &Value,
    allowed: bool,
) {
    let Some(request_id) = str_at(params, "/requestId") else {
        return;
    };
    // A route only changes the answer to a request the guard allowed (ops_routes.rs).
    if allowed
        && let Some(session) = session
        && let Some(matched) = super::ops_routes::claim(browser, session, params)
    {
        let (browser, session, params) = (browser.clone(), session.to_owned(), params.clone());
        tokio::spawn(async move {
            let still_allowed = || guard_allows(&browser, Some(&session), false, &params);
            super::ops_routes::answer(&browser, &reply_target, &params, matched, still_allowed)
                .await;
        });
        return;
    }
    let (method, verdict) = if allowed {
        ("Fetch.continueRequest", json!({"requestId": request_id}))
    } else {
        (
            "Fetch.failRequest",
            json!({"requestId": request_id, "errorReason": "BlockedByClient"}),
        )
    };
    let (browser, session) = (browser.clone(), session.map(str::to_owned));
    tokio::spawn(async move {
        let _ = browser
            .call_target(&reply_target, method, verdict, Instant::now() + CALL_BUDGET)
            .await;
        if let Some(session) = session {
            super::ops_routes::stop_leftover(&browser, &session, &reply_target).await;
        }
    });
}

/// The egress guard's decision for one paused request. Anything it does not positively know fails.
fn guard_allows(
    browser: &Browser,
    session: Option<&str>,
    is_browser_level: bool,
    params: &Value,
) -> bool {
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    guard_judges(browser, &mut state, session, is_browser_level, params)
}

fn guard_judges(
    browser: &Browser,
    state: &mut State,
    session: Option<&str>,
    is_browser_level: bool,
    params: &Value,
) -> bool {
    let request_id = str_at(params, "/requestId").unwrap_or_default();
    let frame_id = str_at(params, "/frameId");
    let is_document = str_at(params, "/resourceType") == Some("Document");
    match str_at(params, "/request/url") {
        None => false,
        Some(_) if is_browser_level => {
            // Browser-level Fetch fence event (catches sandboxed `srcdoc` and early OOPIFs).
            super::fetch_fence::evaluate_browser_paused(browser, state, params)
        }
        Some(url) if session.is_some() => {
            let session = session.unwrap_or_default();
            let role = state.sessions.get(session).cloned();
            let (tab, worker_url, context_id) = match &role {
                Some(SessionRole::Tab(tab)) => (Some(tab.clone()), None, None),
                Some(SessionRole::Child {
                    tab,
                    context,
                    worker_url,
                }) => (tab.clone(), worker_url.clone(), context.clone()),
                // A session the guard does not know: nothing it sends may pass.
                None => (None, None, None),
            };
            let entry = tab.as_ref().and_then(|t| state.tabs.get(t));
            // An attached Chrome tab's frames may predate the attach: an unknown one is judged as the page.
            let attached_page = entry
                .filter(|t| t.external_tab_id.is_some())
                .map(|t| t.url.clone());
            // Chrome let an attached page of this computer reach this computer before anything was
            // intercepted; the guard still asks that the page itself is one.
            let egress = match attached_page.as_deref() {
                Some(page) if super::fetch_fence::is_explicit_loopback_http_url(page) => {
                    super::egress::EgressOptions {
                        allow_loopback: true,
                    }
                }
                _ => browser.egress,
            };
            let context = entry
                .map(|t| t.context.clone())
                .or_else(|| context_id.and_then(|id| state.contexts.get(&id).cloned()));
            let previous = str_at(params, "/redirectedRequestId")
                .and_then(|id| state.hops.get(id))
                .cloned();
            let decision = match (role.is_some(), context) {
                (true, Some(context)) => {
                    let is_main_frame = matches!(role, Some(SessionRole::Tab(_)))
                        && (entry.is_some_and(|t| Some(t.main_frame_id.as_str()) == frame_id)
                            || (attached_page.is_some()
                                && frame_id.is_some_and(|f| !state.frames.parent.contains_key(f))));
                    // A frame of another process is never taken for the page.
                    let page_url =
                        attached_page.filter(|_| matches!(role, Some(SessionRole::Tab(_))));
                    let frame_url = frame_id
                        .and_then(|f| state.frames.url.get(f).cloned())
                        .or(worker_url)
                        .or(page_url);
                    let parent_url =
                        frame_id.and_then(|f| state.frames.parent_url(f).map(str::to_owned));
                    let effective_parent = super::fetch_fence::effective_child_document_parent(
                        is_main_frame,
                        is_document,
                        frame_url.as_deref(),
                        parent_url.as_deref(),
                    );
                    let asks =
                        super::fetch_fence::shown_document_asks(state, tab.as_deref(), params);
                    let paused = PausedRequest {
                        url,
                        is_document,
                        is_main_frame,
                        frame_url: frame_url.as_deref().filter(|_| asks),
                        parent_frame_url: effective_parent.filter(|_| asks),
                        previous_hop: previous.as_deref(),
                    };
                    let grant_session = browser.grant_session_for(&context.thread_key);
                    let grant_ok = browser
                        .origin_grants
                        .check_origin(grant_session, url)
                        .is_ok();
                    grant_ok
                        && guard::allow_paused(
                            &paused,
                            &(browser.policy)(),
                            egress,
                            &context.grants,
                        )
                }
                _ => false,
            };
            state.remember_hop(request_id, url);
            decision
        }
        // Unknown external tab/session: fail closed.
        Some(_) => false,
    }
}

fn on_attached(
    browser: &Arc<Browser>,
    parent: Option<&str>,
    raw_target: Option<&CdpTarget>,
    params: &Value,
) {
    let (Some(child), Some(target_id), Some(kind)) = (
        str_at(params, "/sessionId"),
        str_at(params, "/targetInfo/targetId"),
        str_at(params, "/targetInfo/type"),
    ) else {
        return;
    };
    let child = child.to_owned();
    let target_id = target_id.to_owned();
    let context_id = str_at(params, "/targetInfo/browserContextId").map(str::to_owned);
    let has_opener = str_at(params, "/targetInfo/openerId").is_some_and(|o| !o.is_empty());
    let deadline = Instant::now() + CALL_BUDGET;
    if kind == "page" {
        let ours = context_id.as_ref().is_some_and(|id| {
            browser
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contexts
                .contains_key(id)
        });
        if ours && !has_opener {
            let page = super::new_pages::WaitingPage {
                target_id,
                session: child,
                context_id: context_id.unwrap_or_default(),
                blank: matches!(
                    str_at(params, "/targetInfo/url"),
                    None | Some("" | "about:blank")
                ),
            };
            let fate = browser
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .new_pages
                .attached(page, Instant::now());
            browser.settle_page(fate);
            return;
        }
        if ours {
            // A page an agent tab opened: adopted as its popup tab before it runs (popup.rs).
            let opener = str_at(params, "/targetInfo/openerId").map(str::to_owned);
            let context_id = context_id.unwrap_or_default();
            tokio::spawn(
                browser
                    .clone()
                    .adopt_popup(target_id, child, context_id, opener),
            );
            return;
        }
        // A page outside our contexts: it runs with every request failed, then it is closed.
        let browser = browser.clone();
        tokio::spawn(async move { browser.discard_popup(&child, &target_id).await });
        return;
    }
    let (tab, external_tab_id) = {
        let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        let tab = match parent.and_then(|p| state.sessions.get(p)) {
            Some(SessionRole::Tab(tab)) => Some(tab.clone()),
            Some(SessionRole::Child { tab, .. }) => tab.clone(),
            None => None,
        };
        let ext_id = raw_target.and_then(|t| t.external_tab_id).or_else(|| {
            tab.as_deref()
                .and_then(|tid| state.tabs.get(tid)?.external_tab_id)
        });
        (tab, ext_id)
    };
    let worker_url = (kind != "iframe")
        .then(|| str_at(params, "/targetInfo/url").map(str::to_owned))
        .flatten();
    {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        if kind == "iframe"
            && let Some(tab_id) = tab.as_deref()
            && let Some(entry) = state.tabs.get_mut(tab_id)
        {
            entry
                .frame_sessions
                .insert(target_id.clone(), child.clone());
            entry.network.frame_left(&target_id);
            // A frame that loaded before we attached sends no frameNavigated for that document.
            if let Some(url) = str_at(params, "/targetInfo/url").filter(|url| !url.is_empty()) {
                let parent = str_at(params, "/targetInfo/parentFrameId");
                state.frames.navigated(&target_id, url, parent);
            }
        }
        state.sessions.insert(
            child.clone(),
            SessionRole::Child {
                tab: tab.clone(),
                context: context_id,
                worker_url,
            },
        );
    }
    let tab_of_child = tab;
    let child_target = match external_tab_id {
        Some(ext_id) => CdpTarget::chrome_tab(ext_id, Some(child.clone())),
        None => CdpTarget::session(child.clone()),
    };
    let browser = browser.clone();
    let is_frame = kind == "iframe";
    let console_tab = tab_of_child.filter(|_| is_frame && external_tab_id.is_none());
    tokio::spawn(async move {
        let call = |method: &'static str, params: Value| {
            let child_target = child_target.clone();
            let browser = browser.clone();
            async move {
                browser
                    .call_target(&child_target, method, params, deadline)
                    .await
            }
        };
        // Without interception the target stays paused (fail closed).
        if call(
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": "*", "requestStage": "Request"}]}),
        )
        .await
        .is_err()
        {
            return;
        }
        if is_frame {
            let _ = call("Page.enable", json!({})).await;
            let _ = call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({
                    "source": super::sensitive_redaction::SENSITIVE_TRACKER_SCRIPT,
                    "worldName": super::tab::WORLD_NAME,
                }),
            )
            .await;
            // The tab's own session has these on for headless tabs only (browser.rs setup_session).
            if external_tab_id.is_none() {
                let _ = call(
                    "Page.addScriptToEvaluateOnNewDocument",
                    json!({
                        "source": super::ops_logs::HISTORY_SCRIPT.as_str(),
                        "worldName": super::tab::WORLD_NAME,
                    }),
                )
                .await;
                let _ = call("Network.enable", json!({})).await;
            }
            if let Some(tab_id) = &console_tab {
                super::ops_logs::enable_if_wanted(&browser, tab_id, &child, deadline).await;
            }
        }
        let _ = call(
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
        )
        .await;
        if is_frame && browser.virtual_screen_headed {
            let _ = call("Input.setInterceptDrags", json!({"enabled": true})).await;
        }
        let _ = call("Runtime.runIfWaitingForDebugger", json!({})).await;
    });
}

/// A navigation of the frame began: until it ends, a request of the frame may be its next document's.
fn on_frame_leaves(
    browser: &Browser,
    session: Option<&str>,
    frame: &str,
    loader: &str,
    history: bool,
) {
    let tab = tab_of_session_or_child(browser, session);
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let tab = tab.or_else(|| super::fetch_fence::resolve_browser_frame(&state, Some(frame)).0);
    if let Some(entry) = tab.and_then(|tab| state.tabs.get_mut(&tab)) {
        entry.network.frame_leaves(frame, loader, history);
    }
}

fn on_frame_navigated(browser: &Arc<Browser>, session: Option<&str>, params: &Value) {
    let (Some(frame), Some(url)) = (str_at(params, "/frame/id"), str_at(params, "/frame/url"))
    else {
        return;
    };
    let parent = str_at(params, "/frame/parentId");
    let loader = str_at(params, "/frame/loaderId").map(str::to_owned);
    let tab = tab_of_session(browser, session);
    let owner = tab_of_session_or_child(browser, session);
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = owner.and_then(|t| state.tabs.get_mut(&t)) {
        let restored = str_at(params, "/type") == Some("BackForwardCacheRestore");
        let loader = loader.as_deref().unwrap_or_default();
        let page = parent.is_none() && tab.is_some();
        entry.network.frame_shows(frame, loader, restored, page);
    }
    state.frames.new_document(frame);
    state.frames.navigated(frame, url, parent);
    if let (Some(session), Some(loader)) = (session, &loader) {
        let reported = (session.to_owned(), loader.clone());
        state.frames.loader.insert(frame.to_owned(), reported);
    }
    let Some(entry) = tab.and_then(|t| state.tabs.get_mut(&t)) else {
        return;
    };
    if parent.is_none()
        && let Some(external) = entry.external_tab_id
    {
        // An attached Chrome tab does not know its main frame's id. The tab's status is no help: it
        // also says "loading" for pushState and for frames, while the document and its requests stay.
        entry
            .network
            .document_changed(loader.as_deref(), Instant::now());
        if entry.network.take_wanted() {
            super::ops_network::record_soon(browser, &entry.tab_id, external);
        }
    }
    if parent.is_some() {
        return;
    }
    if entry.main_frame_id != frame {
        // The first main-frame navigation an external tab reports also names its real main frame.
        if entry.external_tab_id.is_none() {
            return;
        }
        entry.main_frame_id = frame.to_owned();
    }
    let cross_document = entry.loader_id != loader;
    let leaves_site = cross_document && !super::network_record::same_origin(&entry.url, url);
    entry.url = url.to_owned();
    if cross_document {
        entry
            .network
            .document_changed(loader.as_deref(), Instant::now());
        entry.loader_id = loader;
        entry.invalidate_document();
    }
    entry.changed.notify_waiters();
    if leaves_site {
        let tab_id = entry.tab_id.clone();
        super::ops_logs::leave_site(browser, &mut state, &tab_id);
    }
}
