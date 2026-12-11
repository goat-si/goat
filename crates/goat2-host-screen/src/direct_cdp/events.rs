//! The browser's event loop: the Fetch egress guard, auto-attached targets, frame tracking, tab
//! lifecycle and dialogs. Events are handled in order; anything that needs a CDP round trip runs
//! in its own task so a slow call never holds up the next paused request.

use super::browser::{Browser, SessionRole};
use super::guard::{self, PausedRequest};
use super::tab::{FileChooserEvent, PendingDialog};
use super::transport::{CdpEvent, CdpEvents, CdpTarget, TransportDetachReason, TransportEvent};
use serde_json::{Value, json};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::mpsc;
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

/// Event loop for external transports (`TransportEvent`) such as Chrome MV3 Native Messaging.
#[allow(dead_code)] // reason: wired by ChromeExtensionEngine in PR E4
pub(crate) async fn run_transport_events(
    browser: Weak<Browser>,
    mut events: mpsc::UnboundedReceiver<TransportEvent>,
) {
    while let Some(event) = events.recv().await {
        let Some(browser) = browser.upgrade() else {
            return;
        };
        handle_transport_event(&browser, event);
    }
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

#[allow(dead_code)] // reason: wired by ChromeExtensionEngine in PR E4
pub(crate) fn handle_transport_event(browser: &Arc<Browser>, event: TransportEvent) {
    match event {
        TransportEvent::Cdp {
            target,
            method,
            params,
        } => {
            let resolved_session = match (&target.external_tab_id, &target.session_id) {
                (Some(ext_id), None) => {
                    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                    state
                        .tabs
                        .values()
                        .find(|t| t.external_tab_id == Some(*ext_id))
                        .map(|t| t.session_id.clone())
                }
                (_, Some(sid)) => Some(sid.clone()),
                (None, None) => None,
            };
            handle_with_target(
                browser,
                CdpEvent {
                    session_id: resolved_session,
                    method,
                    params,
                },
                Some(&target),
            );
        }
        TransportEvent::Detached {
            external_tab_id,
            session_id,
            reason,
        } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            let matched_tab_id = state
                .tabs
                .values()
                .find(|t| {
                    (external_tab_id.is_some() && t.external_tab_id == external_tab_id)
                        || session_id.as_deref().is_some_and(|sid| t.session_id == sid)
                })
                .map(|t| t.tab_id.clone());
            if let Some(tab_id) = matched_tab_id {
                match reason {
                    TransportDetachReason::CanceledByUser => {
                        if let Some(tab) = state.tabs.get_mut(&tab_id) {
                            tab.mark_user_in_control("canceled_by_user");
                        }
                    }
                    TransportDetachReason::ReplacedWithDevtools => {
                        if let Some(tab) = state.tabs.get_mut(&tab_id) {
                            tab.mark_devtools_open();
                        }
                    }
                    TransportDetachReason::TargetClosed => {
                        // Distinguish internal COOP/renderer swap detach from permanent TabRemoved.
                        if let Some(tab) = state.tabs.get_mut(&tab_id) {
                            tab.enter_reattaching(Instant::now() + COOP_REATTACH_WINDOW);
                        }
                    }
                    TransportDetachReason::TransportLost => {
                        state.drop_tab(&tab_id);
                    }
                }
            }
        }
        TransportEvent::HumanYield {
            external_tab_id,
            reason,
        } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tab) = state
                .tabs
                .values_mut()
                .find(|t| t.external_tab_id == Some(external_tab_id))
            {
                tab.mark_user_in_control(reason);
            }
        }
        TransportEvent::HumanResume { external_tab_id } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tab) = state
                .tabs
                .values_mut()
                .find(|t| t.external_tab_id == Some(external_tab_id))
            {
                tab.mark_human_resumed();
            }
        }
        TransportEvent::TabUpdated {
            external_tab_id,
            url,
            title,
            status,
            ..
        } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tab) = state
                .tabs
                .values_mut()
                .find(|t| t.external_tab_id == Some(external_tab_id))
            {
                if let Some(url) = url {
                    tab.url = url;
                }
                if let Some(title) = title {
                    tab.title = title;
                }
                if let Some(status) = status {
                    tab.nav_phase = if status == "loading" {
                        "loading"
                    } else {
                        "loaded"
                    };
                    if status == "complete" {
                        tab.load_fired = true;
                    }
                }
                tab.changed.notify_waiters();
            }
        }
        TransportEvent::TabRemoved { external_tab_id } => {
            let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            let tab_id = state
                .tabs
                .values()
                .find(|t| t.external_tab_id == Some(external_tab_id))
                .map(|t| t.tab_id.clone());
            if let Some(tab_id) = tab_id {
                state.drop_tab(&tab_id);
            }
        }
        TransportEvent::DownloadObserved { .. } => {}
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

fn handle(browser: &Arc<Browser>, event: CdpEvent) {
    handle_with_target(browser, event, None);
}

fn handle_with_target(browser: &Arc<Browser>, event: CdpEvent, raw_target: Option<&CdpTarget>) {
    let session = event.session_id.as_deref();
    let params = &event.params;
    match event.method.as_str() {
        "Fetch.requestPaused" => on_request_paused(browser, session, raw_target, params),
        "Target.attachedToTarget" => on_attached(browser, session, raw_target, params),
        "Target.detachedFromTarget" => {
            if let Some(detached) = str_at(params, "/sessionId") {
                let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                match state.sessions.get(detached).cloned() {
                    Some(SessionRole::Tab(tab)) => {
                        state.drop_tab(&tab);
                    }
                    Some(SessionRole::Child { tab, .. }) => {
                        state.sessions.remove(detached);
                        if let Some(tab_id) = tab
                            && let Some(entry) = state.tabs.get_mut(&tab_id)
                        {
                            entry.frame_sessions.retain(|_, sid| sid != detached);
                        }
                    }
                    None => {}
                }
            }
        }
        "Target.targetDestroyed" | "Target.targetCrashed" => {
            if let Some(target) = str_at(params, "/targetId") {
                let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                state.pending_pages.remove(target);
                let tab = state
                    .tabs
                    .values()
                    .find(|t| t.target_id == target)
                    .map(|t| t.tab_id.clone());
                if let Some(tab) = tab {
                    state.drop_tab(&tab);
                }
            }
        }
        "Inspector.targetCrashed" => {
            if let Some(tab) = tab_of_session(browser, session) {
                browser
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .drop_tab(&tab);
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
            if let Some(frame) = str_at(params, "/frameId") {
                browser
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .frames
                    .detached(frame);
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
            state.frames.navigated(frame, url, None);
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
        | "Page.loadEventFired" => on_lifecycle(browser, session, &event.method, params),
        "Page.javascriptDialogOpening" => {
            if let Some(tab) = tab_of_session(browser, session) {
                let kind = str_at(params, "/type").unwrap_or("alert").to_owned();
                let message = crate::secrets::redact::replacement().to_owned();
                browser.with_tab(&tab, |t| {
                    t.dialog_seq = t.dialog_seq.saturating_add(1);
                    t.dialog = Some(PendingDialog {
                        seq: t.dialog_seq,
                        kind,
                        // The dialog blocks the page's scripts, so the field values it might quote cannot
                        // be read to redact them: the message is withheld (its kind still shows).
                        message,
                    });
                    t.changed.notify_waiters();
                });
            }
        }
        "Page.javascriptDialogClosed" => {
            if let Some(tab) = tab_of_session(browser, session) {
                browser.with_tab(&tab, |t| t.dialog = None);
            }
        }
        "Page.fileChooserOpened" => {
            let tab = tab_of_session(browser, session).or_else(|| {
                let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                match state.sessions.get(session?) {
                    Some(SessionRole::Child { tab: Some(t), .. }) => Some(t.clone()),
                    _ => None,
                }
            });
            if let Some(tab) = tab {
                let backend_node_id = params
                    .get("backendNodeId")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let frame_id = str_at(params, "/frameId").unwrap_or("").to_owned();
                let mode = str_at(params, "/mode").unwrap_or("selectSingle").to_owned();
                let ev = FileChooserEvent {
                    session_id: session.map(str::to_owned),
                    frame_id,
                    backend_node_id,
                    mode,
                };
                browser.with_tab(&tab, |t| {
                    t.pending_file_chooser = Some(ev);
                    t.changed.notify_waiters();
                });
            }
        }
        // The tab's console, exceptions and requests for logs (ops_logs.rs).
        method if method.starts_with("Runtime.") || method.starts_with("Network.") => {
            if let Some(tab) = tab_of_session(browser, session) {
                browser.with_tab(&tab, |t| t.logs.record(method, params));
                if matches!(
                    method,
                    "Runtime.consoleAPICalled" | "Runtime.exceptionThrown"
                ) {
                    super::ops_logs::sweep_after_log(browser, &tab);
                }
            }
        }
        _ => {}
    }
}

fn on_request_paused(
    browser: &Arc<Browser>,
    session: Option<&str>,
    raw_target: Option<&CdpTarget>,
    params: &Value,
) {
    let (Some(request_id), Some(url)) =
        (str_at(params, "/requestId"), str_at(params, "/request/url"))
    else {
        return;
    };
    let reply_target = match raw_target {
        Some(target) => target.clone(),
        None => match session {
            Some(s) => CdpTarget::session(s.to_owned()),
            None => return,
        },
    };
    let frame_id = str_at(params, "/frameId");
    let is_document = str_at(params, "/resourceType") == Some("Document");
    let allowed = if let Some(session) = session {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let context = entry
            .map(|t| t.context.clone())
            .or_else(|| context_id.and_then(|id| state.contexts.get(&id).cloned()));
        let previous = str_at(params, "/redirectedRequestId")
            .and_then(|id| state.hops.get(id))
            .cloned();
        let decision = match (role.is_some(), context) {
            (true, Some(context)) => {
                let is_main_frame = matches!(role, Some(SessionRole::Tab(_)))
                    && entry.is_some_and(|t| Some(t.main_frame_id.as_str()) == frame_id);
                let frame_url = frame_id
                    .and_then(|f| state.frames.url.get(f).cloned())
                    .or(worker_url);
                let parent_url =
                    frame_id.and_then(|f| state.frames.parent_url(f).map(str::to_owned));
                let paused = PausedRequest {
                    url,
                    is_document,
                    is_main_frame,
                    frame_url: frame_url.as_deref(),
                    parent_frame_url: parent_url.as_deref(),
                    previous_hop: previous.as_deref(),
                };
                guard::allow_paused(
                    &paused,
                    &(browser.policy)(),
                    browser.egress,
                    &context.grants,
                )
            }
            _ => false,
        };
        state.remember_hop(request_id, url);
        decision
    } else {
        // Unknown external tab/session: fail closed.
        false
    };
    let (method, verdict) = if allowed {
        ("Fetch.continueRequest", json!({"requestId": request_id}))
    } else {
        (
            "Fetch.failRequest",
            json!({"requestId": request_id, "errorReason": "BlockedByClient"}),
        )
    };
    let browser = browser.clone();
    tokio::spawn(async move {
        let _ = browser
            .call_target(&reply_target, method, verdict, Instant::now() + CALL_BUDGET)
            .await;
    });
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
            browser
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending_pages
                .insert(target_id, child);
            browser.attached.notify_waiters();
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
        }
        state.sessions.insert(
            child.clone(),
            SessionRole::Child {
                tab,
                context: context_id,
                worker_url,
            },
        );
    }
    let child_target = match external_tab_id {
        Some(ext_id) => CdpTarget::chrome_tab(ext_id, Some(child.clone())),
        None => CdpTarget::session(child.clone()),
    };
    let browser = browser.clone();
    let is_frame = kind == "iframe";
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
        }
        let _ = call(
            "Target.setAutoAttach",
            json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}),
        )
        .await;
        let _ = call("Runtime.runIfWaitingForDebugger", json!({})).await;
    });
}

fn on_frame_navigated(browser: &Arc<Browser>, session: Option<&str>, params: &Value) {
    let (Some(frame), Some(url)) = (str_at(params, "/frame/id"), str_at(params, "/frame/url"))
    else {
        return;
    };
    let parent = str_at(params, "/frame/parentId");
    let loader = str_at(params, "/frame/loaderId").map(str::to_owned);
    let tab = tab_of_session(browser, session);
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    state.frames.navigated(frame, url, parent);
    let Some(entry) = tab.and_then(|t| state.tabs.get_mut(&t)) else {
        return;
    };
    if parent.is_some() || entry.main_frame_id != frame {
        return;
    }
    let cross_document = entry.loader_id != loader;
    entry.url = url.to_owned();
    if cross_document {
        entry.loader_id = loader;
        entry.doc_generation += 1;
        entry.surface_generation += 1;
        entry.world = None;
        entry.pierced_closed_nodes.clear();
        entry.pending_file_chooser = None;
        entry.screenshot_scale = None;
    }
    entry.changed.notify_waiters();
}

fn on_lifecycle(browser: &Arc<Browser>, session: Option<&str>, method: &str, params: &Value) {
    let Some(tab) = tab_of_session(browser, session) else {
        return;
    };
    let frame = str_at(params, "/frameId");
    browser.with_tab(&tab, |entry| {
        if frame.is_some_and(|f| f != entry.main_frame_id) {
            return;
        }
        match (method, str_at(params, "/name")) {
            ("Page.frameStartedLoading", _) => {
                entry.nav_phase = "loading";
                entry.load_fired = false;
            }
            ("Page.frameStoppedLoading", _)
            | ("Page.loadEventFired", _)
            | ("Page.lifecycleEvent", Some("load")) => {
                entry.nav_phase = "loaded";
                entry.load_fired = true;
            }
            _ => return,
        }
        entry.changed.notify_waiters();
    });
}
