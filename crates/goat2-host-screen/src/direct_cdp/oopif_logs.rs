//! What child frames log: which of their events the tab's log ring takes, and reading the field values
//! that mask those lines.

use super::super::browser::{Browser, State};
use super::super::{
    ops,
    ops_logs::{self, Covered},
    tab::{FrameScope, TabHandle},
};
use super::{
    FrameMap, MAX_FRAME_DEPTH, TREE_BUDGET, frame_secrets, inherits_parent, is_fenced_frame_url,
    is_opaque_origin,
};
use futures_util::future::join_all;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// How long one background read of a child session may take.
const CHILD_SWEEP_BUDGET: Duration = Duration::from_secs(2);

/// Reads the sensitive values of every admitted child frame into the tab's seen secrets and answers
/// the frames that were read, with how far their history covers earlier lines. Log lines of any other
/// child frame cannot be masked.
pub(crate) async fn sweep_secrets(handle: &TabHandle) -> HashMap<String, Option<Covered>> {
    let Some(map) = FrameMap::read(handle).await else {
        return HashMap::new();
    };
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let swept = join_all(
        map.sessions
            .keys()
            .filter_map(|frame| map.admit(frame, &blocked_hosts))
            .map(|scope| async move {
                let frame = scope.frame_id.clone();
                let on = handle.scoped(scope);
                let values = tokio::time::timeout(TREE_BUDGET, frame_secrets(&on))
                    .await
                    .ok()??;
                let history = tokio::time::timeout(TREE_BUDGET, ops_logs::read_history(&on));
                Some((frame, values, history.await.ok().flatten()))
            }),
    )
    .await;
    let mut frames = HashMap::new();
    for (frame, values, covered) in swept.into_iter().flatten() {
        handle.with_tab(|t| ops::remember_secrets(t, &values.secret_values()));
        frames.insert(frame, covered);
    }
    frames
}

/// Reads the field values of one child frame in the background after a line of it was kept
/// ([log_source] just found it open), so a value it logs and clears afterwards is still masked. A page
/// can clear a field within milliseconds, so this asks no other session anything (one busy frame would
/// delay the masking of all) and never pauses. One read runs per frame at a time, and lines logged
/// meanwhile share the next one. `session` is the one the line came from.
pub(crate) fn sweep_after_child_log(
    browser: &Arc<Browser>,
    tab_id: &str,
    session: &str,
    frame: &str,
) {
    let start = browser
        .with_tab(tab_id, |t| {
            if let Some(again) = t.oopif.sweeps.get_mut(frame) {
                *again = true;
                return None;
            }
            t.oopif.sweeps.insert(frame.to_owned(), false);
            Some((t.session_id.clone(), t.external_tab_id))
        })
        .flatten();
    let Some((tab_session, external_tab_id)) = start else {
        return;
    };
    let browser = browser.clone();
    let (tab_id, session, frame) = (tab_id.to_owned(), session.to_owned(), frame.to_owned());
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
                let reported = state.frames.loader.get(&frame);
                reported
                    .filter(|(by, _)| *by == session)
                    .map_or_else(String::new, |(_, loader)| loader.clone())
            };
            let on = handle.scoped(FrameScope {
                frame_id: frame.clone(),
                session_id: session.clone(),
                loader_id,
                card_gateway: false,
            });
            if let Ok(Some(values)) =
                tokio::time::timeout(CHILD_SWEEP_BUDGET, frame_secrets(&on)).await
            {
                handle.with_tab(|t| ops::remember_secrets(t, &values.secret_values()));
            }
            let again = browser.with_tab(&tab_id, |t| {
                let again = t.oopif.sweeps.get_mut(&frame).is_some_and(std::mem::take);
                if !again {
                    t.oopif.sweeps.remove(&frame);
                }
                again
            });
            if again != Some(true) {
                break;
            }
        }
    });
}

/// Script contexts remembered per session; the oldest go first.
const MAX_CONTEXTS: usize = 4096;

/// The frame a script context runs in.
#[derive(Debug)]
struct ContextFrame {
    frame: String,
    origin: String,
    /// The page's own context, whose origin is the document's.
    is_default: bool,
}

/// Session -> script context id -> its frame. A session serves every frame of its process that belongs
/// to the same page, so the session alone does not tell which frame logged something.
#[derive(Debug, Default)]
pub(crate) struct ChildContexts(HashMap<String, BTreeMap<i64, ContextFrame>>);

impl ChildContexts {
    /// Whether the session reports its script contexts, which it does once its console is on.
    pub(crate) fn knows(&self, session: &str) -> bool {
        self.0.contains_key(session)
    }

    /// The session no longer tells when a context goes.
    pub(crate) fn forget(&mut self, session: &str) {
        self.0.remove(session);
    }

    fn track(&mut self, session: &str, method: &str, params: &Value) {
        let text = |pointer: &str| params.pointer(pointer).and_then(Value::as_str);
        match method {
            "Runtime.executionContextCreated" => {
                if let (Some(id), Some(frame)) = (
                    params.pointer("/context/id").and_then(Value::as_i64),
                    text("/context/auxData/frameId"),
                ) {
                    let contexts = self.0.entry(session.to_owned()).or_default();
                    if contexts.len() >= MAX_CONTEXTS {
                        contexts.pop_first();
                    }
                    contexts.insert(
                        id,
                        ContextFrame {
                            frame: frame.to_owned(),
                            origin: text("/context/origin").unwrap_or_default().to_owned(),
                            is_default: params.pointer("/context/auxData/isDefault")
                                == Some(&Value::Bool(true)),
                        },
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

/// Whose field values mask what an event says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LogSource {
    /// The tab's own document, or a frame it can read.
    Tab,
    /// This child frame, or a frame it can read.
    Frame(String),
}

/// Which document an event of the tab's session or of a child session belongs to (the state lock is
/// held), or None when the tab's log ring must not take it. Nothing masks what a payment or sign-in
/// frame prints, so a line of a child frame is taken only when that frame is known, neither it nor a
/// frame above it is fenced, and [sweep_secrets] can read its fields. The end of a request names no
/// frame: the log ring knows whose request it was (ops_logs.rs).
pub(crate) fn log_source(
    state: &mut State,
    tab_id: &str,
    session: &str,
    method: &str,
    params: &Value,
    blocked_hosts: &[String],
) -> Option<LogSource> {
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
        return None;
    }
    let tab = state.tabs.get(tab_id)?;
    let is_tab_session = tab.session_id == session;
    let of_tab = is_tab_session.then_some(LogSource::Tab);
    let contexts = state.child_contexts.0.get(session);
    let context = match method {
        "Runtime.consoleAPICalled" => &params["executionContextId"],
        "Runtime.exceptionThrown" => &params["exceptionDetails"]["executionContextId"],
        "Network.requestWillBeSent" | "Network.responseReceived" => &Value::Null,
        "Network.loadingFailed" | "Network.loadingFinished" => return Some(LogSource::Tab),
        _ => return of_tab,
    };
    let frame = match (context.as_i64(), contexts) {
        (Some(id), Some(known)) => known.get(&id)?.frame.as_str(),
        // The console is being turned off or on, and its replay says whose line it was.
        (Some(_), None) => return of_tab.filter(|_| tab.external_tab_id.is_some()),
        (None, _) => match params["frameId"].as_str() {
            Some(frame) => frame,
            None => return of_tab,
        },
    };
    let root = if is_tab_session {
        tab.main_frame_id.as_str()
    } else {
        tab.frame_sessions
            .iter()
            .find_map(|(frame, child)| (child == session).then_some(frame))?
    };
    let url_of = |frame: &str| state.frames.url.get(frame).map(String::as_str);
    let parent_of = |frame: &str| state.frames.parent.get(frame).map(String::as_str);
    // The script context tells a sandboxed frame, whose address looks like any other.
    let origin_of = |frame: &str| -> Option<String> {
        contexts
            .and_then(|known| {
                known
                    .values()
                    .rev()
                    .find(|c| c.is_default && c.frame == frame && !c.origin.is_empty())
            })
            .map(|c| c.origin.clone())
            .or_else(|| {
                let origin = url::Url::parse(url_of(frame)?).ok()?.origin();
                origin.is_tuple().then(|| origin.ascii_serialization())
            })
    };
    // The outermost frame that can read the one that logged.
    let mut reader = None;
    let mut current = frame;
    for _ in 0..=2 * MAX_FRAME_DEPTH {
        if current == root {
            break;
        }
        let Some(parent) = parent_of(current) else {
            // Without a parent it is the page itself, whose id an external tab may not know yet.
            return of_tab.filter(|_| reader.is_none());
        };
        if reader.is_none()
            && let Some(origin) = origin_of(current)
        {
            let mut around = Some(parent);
            let mut outer = None;
            for _ in 0..=2 * MAX_FRAME_DEPTH {
                let Some(frame) = around else { break };
                outer = origin_of(frame);
                if outer.is_some() || frame == root {
                    break;
                }
                around = parent_of(frame);
            }
            if is_opaque_origin(&origin) || outer.as_ref() != Some(&origin) {
                reader = Some(current);
            }
        }
        current = parent;
    }
    if current != root {
        return None;
    }
    let reader = match reader {
        Some(frame) => frame,
        None if is_tab_session => return Some(LogSource::Tab),
        None => root,
    };
    if is_fenced_frame_url(url_of(reader)?, blocked_hosts) {
        return None;
    }
    let mut current = frame;
    for _ in 0..=2 * MAX_FRAME_DEPTH {
        if current == tab.main_frame_id {
            return Some(LogSource::Frame(reader.to_owned()));
        }
        let url = url_of(current)?;
        if !inherits_parent(url) && is_fenced_frame_url(url, blocked_hosts) {
            return None;
        }
        current = parent_of(current)?;
    }
    None
}
