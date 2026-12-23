//! What child frames log: which of their events the tab's log ring takes, and reading the field values
//! that mask those lines.

use super::super::browser::{Browser, State};
use super::super::{
    ops,
    tab::{FrameScope, TabHandle},
};
use super::{
    FrameMap, MAX_FRAME_DEPTH, TREE_BUDGET, frame_secrets, inherits_parent, is_fenced_frame_url,
};
use futures_util::future::join_all;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// How long one background read of a child session may take.
const CHILD_SWEEP_BUDGET: Duration = Duration::from_secs(2);

/// Reads the sensitive values of every admitted child frame into the tab's seen secrets and answers
/// the sessions that were read. Log lines of any other session cannot be masked.
pub(crate) async fn sweep_secrets(handle: &TabHandle) -> HashSet<String> {
    let Some(map) = FrameMap::read(handle).await else {
        return HashSet::new();
    };
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let swept = join_all(
        map.sessions
            .keys()
            .filter_map(|frame| map.admit(frame, &blocked_hosts))
            .map(|scope| async move {
                let session = scope.session_id.clone();
                let on = handle.scoped(scope);
                let values = tokio::time::timeout(TREE_BUDGET, frame_secrets(&on))
                    .await
                    .ok()??;
                Some((session, values))
            }),
    )
    .await;
    let mut sessions = HashSet::new();
    for (session, values) in swept.into_iter().flatten() {
        handle.with_tab(|t| ops::remember_secrets(t, &values.secret_values()));
        sessions.insert(session);
    }
    sessions
}

/// Reads the field values of one child session in the background after a line of it was kept
/// ([child_log_tab] just found its frames open), so a value it logs and clears afterwards is still
/// masked. A page can clear a field within milliseconds, so this asks no other session anything (one
/// busy frame would delay the masking of all) and never pauses. One read runs per session at a time,
/// and lines logged meanwhile share the next one.
pub(crate) fn sweep_after_child_log(browser: &Arc<Browser>, tab_id: &str, session: &str) {
    let start = browser
        .with_tab(tab_id, |t| {
            if let Some(again) = t.oopif.sweeps.get_mut(session) {
                *again = true;
                return None;
            }
            let root = t
                .frame_sessions
                .iter()
                .find_map(|(frame, child)| (child == session).then(|| frame.clone()))?;
            t.oopif.sweeps.insert(session.to_owned(), false);
            Some((root, t.session_id.clone(), t.external_tab_id))
        })
        .flatten();
    let Some((root, tab_session, external_tab_id)) = start else {
        return;
    };
    let browser = browser.clone();
    let (tab_id, session) = (tab_id.to_owned(), session.to_owned());
    tokio::spawn(async move {
        loop {
            let handle = TabHandle {
                browser: browser.clone(),
                tab_id: tab_id.clone(),
                session_id: tab_session.clone(),
                external_tab_id,
                request_id: String::new(),
                deadline: Instant::now() + CHILD_SWEEP_BUDGET,
                frame: None,
            };
            let loader_id = {
                let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                let reported = state.frames.loader.get(&root);
                reported
                    .filter(|(by, _)| *by == session)
                    .map_or_else(String::new, |(_, loader)| loader.clone())
            };
            let on = handle.scoped(FrameScope {
                frame_id: root.clone(),
                session_id: session.clone(),
                loader_id,
            });
            if let Ok(Some(values)) =
                tokio::time::timeout(CHILD_SWEEP_BUDGET, frame_secrets(&on)).await
            {
                handle.with_tab(|t| ops::remember_secrets(t, &values.secret_values()));
            }
            let again = browser.with_tab(&tab_id, |t| {
                let again = t.oopif.sweeps.get_mut(&session).is_some_and(std::mem::take);
                if !again {
                    t.oopif.sweeps.remove(&session);
                }
                again
            });
            if again != Some(true) {
                break;
            }
        }
    });
}

/// Script contexts remembered per child session.
const MAX_CONTEXTS: usize = 1024;

/// Child session -> script context id -> its frame id and origin. A session serves every frame of its process that
/// belongs to the same page, so the session alone does not tell which frame logged something.
#[derive(Debug, Default)]
pub(crate) struct ChildContexts(HashMap<String, HashMap<i64, (String, String)>>);

impl ChildContexts {
    fn track(&mut self, session: &str, method: &str, params: &Value) {
        match method {
            "Runtime.executionContextCreated" => {
                if let (Some(id), Some(frame)) = (
                    params.pointer("/context/id").and_then(Value::as_i64),
                    params
                        .pointer("/context/auxData/frameId")
                        .and_then(Value::as_str),
                ) {
                    let contexts = self.0.entry(session.to_owned()).or_default();
                    if contexts.len() >= MAX_CONTEXTS {
                        contexts.clear();
                    }
                    let origin = params.pointer("/context/origin").and_then(Value::as_str);
                    contexts.insert(
                        id,
                        (frame.to_owned(), origin.unwrap_or_default().to_owned()),
                    );
                }
            }
            "Runtime.executionContextDestroyed" => {
                if let (Some(contexts), Some(id)) = (
                    self.0.get_mut(session),
                    params["executionContextId"].as_i64(),
                ) {
                    contexts.remove(&id);
                }
            }
            "Runtime.executionContextsCleared" => {
                self.0.remove(session);
            }
            _ => {}
        }
    }
}

/// Whether the tab's log ring takes this event of the child session `session` (the state lock is
/// held). Nothing masks what a payment or sign-in frame prints, so the event must come from a known
/// frame that is not fenced, under no fenced frame, and whose fields [sweep_secrets] can read: the
/// session's root frame, or a frame reached from it through its own origin only.
pub(crate) fn child_log_tab(
    state: &mut State,
    tab_id: &str,
    session: &str,
    method: &str,
    params: &Value,
    blocked_hosts: &[String],
) -> bool {
    if method.starts_with("Runtime.executionContext") {
        let State {
            child_contexts,
            sessions,
            ..
        } = state;
        child_contexts
            .0
            .retain(|known, _| sessions.contains_key(known));
        child_contexts.track(session, method, params);
        return false;
    }
    let Some(tab) = state.tabs.get(tab_id) else {
        return false;
    };
    let Some(root) = tab
        .frame_sessions
        .iter()
        .find_map(|(frame, child)| (child == session).then_some(frame))
    else {
        return false;
    };
    let context = match method {
        "Runtime.consoleAPICalled" => &params["executionContextId"],
        "Runtime.exceptionThrown" => &params["exceptionDetails"]["executionContextId"],
        "Network.requestWillBeSent" | "Network.responseReceived" => &Value::Null,
        // These two name no frame; they only matter for a request recorded before (ops_logs.rs).
        "Network.loadingFailed" | "Network.loadingFinished" => return true,
        _ => return false,
    };
    let contexts = state.child_contexts.0.get(session);
    let frame = match context.as_i64() {
        Some(id) => contexts
            .and_then(|known| known.get(&id))
            .map(|(frame, _)| frame.as_str()),
        None => params["frameId"].as_str(),
    };
    let Some(frame) = frame else { return false };
    let origin = |url: &str| {
        url::Url::parse(url)
            .ok()
            .map(|u| u.origin())
            .filter(url::Origin::is_tuple)
    };
    let url_of = |frame: &str| state.frames.url.get(frame);
    let Some(root_origin) = url_of(root).and_then(|url| origin(url)) else {
        return false;
    };
    // A sandboxed frame keeps its address but not its origin, and its fields cannot be read from the
    // root frame; only its script contexts tell.
    let shares_origin = |frame: &str| {
        contexts.is_some_and(|known| {
            known
                .values()
                .any(|(of, origin)| of == frame && *origin == root_origin.ascii_serialization())
        })
    };
    if frame != root && !shares_origin(frame) {
        return false;
    }
    let mut current = frame;
    let mut in_session = true;
    for _ in 0..=2 * MAX_FRAME_DEPTH {
        if current == tab.main_frame_id {
            return !in_session;
        }
        let Some(url) = url_of(current) else {
            return false;
        };
        let inherits = !in_session && inherits_parent(url);
        if !inherits && is_fenced_frame_url(url, blocked_hosts) {
            return false;
        }
        if in_session && origin(url).as_ref() != Some(&root_origin) {
            return false;
        }
        in_session &= current != root;
        let Some(parent) = state.frames.parent.get(current) else {
            return false;
        };
        current = parent;
    }
    false
}
