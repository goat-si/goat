//! Turning a headless tab's console on when a reader first asks for it.
//!
//! `Runtime.enable` is visible to page scripts, so it goes out only when logs or analyze needs the
//! console (the desktop does the same, AutomationPortLogs.ts). V8 keeps the document's latest messages
//! and replays them before it answers, so the first read still holds what the page logged earlier.
//!
//! What was logged before the console was on is only shown when it can be masked. The isolated-world
//! history (js/sensitive_history.js) knows every value the page's sensitive fields held since the
//! document started, and the script contexts, which come with the console, tell whose document a
//! child frame's request belongs to. A line without that knowledge is withheld and counted as dropped.

use super::super::browser::{Browser, State};
use super::super::oopif::{self, LogSource};
use super::super::scripts::{HISTORY_FN, HISTORY_READ_FN, SENSITIVE_VALUES_FN};
use super::super::tab::TabHandle;
use super::super::transport::CdpTarget;
use super::LogEntry;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::{Mutex, OwnedMutexGuard, watch};
use tokio::time::Instant;

/// Longest a read waits for the console of the tab and all its child frames.
const CONSOLE_ENABLE_BUDGET: Duration = Duration::from_secs(2);
/// Longest a page of another site may take to turn it off. A reader waits no longer than for the console itself.
const LEAVE_BUDGET: Duration = Duration::from_secs(30);
/// Sensitive values kept per tab for masking its log lines.
const MAX_LOG_SECRETS: usize = 4096;

/// Stands for the frame of withheld messages nobody can place; no real frame id is empty.
const NO_FRAME: &str = "";

/// Runs in every new document of a headless tab, before the page's own scripts.
pub(crate) static HISTORY_SCRIPT: LazyLock<String> =
    LazyLock::new(|| format!("{}({SENSITIVE_VALUES_FN}, true);", HISTORY_FN.trim_end()));
/// Starts the history in a document that has none, as after a reattach.
static HISTORY_LATE_FN: LazyLock<String> = LazyLock::new(|| {
    format!(
        "(function () {{ {}({SENSITIVE_VALUES_FN}, false); return true; }})",
        HISTORY_FN.trim_end()
    )
});

/// A child frame's request recorded while no script context told whose document it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unjudged {
    session: String,
    frame: String,
    loader: Option<String>,
}

/// A session whose console was asked for.
struct Asked {
    at: f64,
    /// What the ring already held then.
    held: HashMap<Option<String>, f64>,
    /// Locked until it answered. Turning it off waits for that, or the command to turn it on could come last.
    asking: Arc<Mutex<()>>,
}

/// What is known about the console of one tab's sessions.
#[derive(Default)]
pub(crate) struct Console {
    /// A reader asked for it: new child frames and a reattached session turn it on by themselves.
    wanted: bool,
    /// Sessions it is on for.
    on: HashMap<String, Asked>,
    /// The page's time of the newest message kept per frame (None: the tab's own documents).
    newest: HashMap<Option<String>, f64>,
    /// Closes once the console is off after the tab went to another site.
    leaving: Option<watch::Receiver<()>>,
    secrets: Vec<String>,
    secrets_overflow: bool,
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl Console {
    /// Whether `session` must be asked for its console now; only once per session. The guard is kept until it answered.
    pub(super) fn claim(&mut self, session: &str) -> Option<OwnedMutexGuard<()>> {
        if !self.wanted || self.on.contains_key(session) {
            return None;
        }
        let asked = Asked {
            at: now_ms(),
            held: self.newest.clone(),
            asking: Arc::default(),
        };
        self.on.insert(session.to_owned(), asked);
        self.asking(session)
    }

    pub(super) fn asking(&self, session: &str) -> Option<OwnedMutexGuard<()>> {
        self.on.get(session)?.asking.clone().try_lock_owned().ok()
    }

    /// The end to wait for while the console is on its way off.
    fn going_off(&self) -> Option<watch::Receiver<()>> {
        self.leaving.clone().filter(|off| off.has_changed().is_ok())
    }

    /// None for a message the ring already holds (a reattached session replays it), else whether it was
    /// logged before the console was on.
    pub(super) fn admit(
        &mut self,
        session: &str,
        child: Option<&str>,
        logged_at: f64,
    ) -> Option<bool> {
        let child = child.map(str::to_owned);
        let mut replayed = false;
        if let Some(asked) = self.on.get(session) {
            if asked
                .held
                .get(&child)
                .is_some_and(|newest| logged_at <= *newest)
            {
                return None;
            }
            replayed = logged_at < asked.at;
        }
        let newest = self.newest.entry(child).or_insert(logged_at);
        *newest = newest.max(logged_at);
        Some(replayed)
    }

    /// A message that names no living script context. V8 forgets the context when its document goes, so
    /// nobody can tell whose it was. A new page clears what the old one logged, so it was a child
    /// frame's. Its time does not matter: the clock may have been set, and the frame may go while the
    /// console is being turned on. None when it is not such a message, else whether it counts as
    /// withheld: a session that replays what an earlier one brought does not count twice.
    fn orphan(&mut self, session: &str, method: &str, params: &Value) -> Option<bool> {
        let context = match method {
            "Runtime.consoleAPICalled" => &params["executionContextId"],
            "Runtime.exceptionThrown" => &params["exceptionDetails"]["executionContextId"],
            _ => return None,
        };
        let held = &self.on.get(session)?.held;
        let at = params["timestamp"].as_f64().unwrap_or(0.0);
        if context.as_i64().is_some_and(|id| id != 0) {
            return None;
        }
        let counts = held.values().all(|newest| at > *newest);
        self.unplaced(at);
        Some(counts)
    }

    fn unplaced(&mut self, at: f64) {
        let newest = self.newest.entry(Some(NO_FRAME.to_owned())).or_insert(at);
        *newest = newest.max(at);
    }

    /// The frame is gone. What it logged comes without a frame when it is replayed.
    pub(crate) fn frame_left(&mut self, frame: &str) {
        if let Some(at) = self.newest.remove(&Some(frame.to_owned())) {
            self.unplaced(at);
        }
    }

    fn remember(&mut self, values: Vec<String>) {
        for value in values {
            if value.is_empty() || self.secrets.contains(&value) {
                continue;
            }
            if self.secrets.len() >= MAX_LOG_SECRETS {
                self.secrets_overflow = true;
                return;
            }
            self.secrets.push(value);
        }
    }

    /// Every value kept for masking the ring; None when there were more than are kept.
    pub(super) fn secrets(&self) -> Option<&[String]> {
        (!self.secrets_overflow).then_some(self.secrets.as_slice())
    }
}

/// Turns the console of one session on when the tab wants it. The caller bounds the wait.
pub(crate) async fn enable_if_wanted(
    browser: &Browser,
    tab_id: &str,
    session: &str,
    deadline: Instant,
) {
    let claimed = browser.with_tab(tab_id, |t| t.logs.console.claim(session));
    let Some(_asking) = claimed.flatten() else {
        return;
    };
    let answered = browser
        .call_target(
            &CdpTarget::session(session.to_owned()),
            "Runtime.enable",
            json!({}),
            deadline,
        )
        .await;
    // A session that refused is asked again by the next reader. One that is only late is on.
    if answered.is_err_and(|e| e != super::super::transport::CdpError::Timeout) {
        browser.with_tab(tab_id, |t| t.logs.console.on.remove(session));
    }
}

/// Turns the console off again when the tab shows another site, which would see it too (the state lock is held).
/// A reader there turns it back on, and gets what that page logged until then.
pub(crate) fn leave_site(browser: &Arc<Browser>, state: &mut State, tab_id: &str) {
    let Some(tab) = state.tabs.get_mut(tab_id) else {
        return;
    };
    let console = &mut tab.logs.console;
    console.wanted = false;
    let own_session = tab.session_id.clone();
    let sessions: Vec<(String, Asked)> = console.on.drain().collect();
    if sessions.is_empty() {
        return;
    }
    for (session, _) in &sessions {
        state.child_contexts.forget(session);
    }
    let (own, frames): (Vec<_>, Vec<_>) = sessions
        .into_iter()
        .partition(|(session, _)| *session == own_session);
    let (done, leaving) = watch::channel(());
    console.leaving = Some(leaving);
    let browser = browser.clone();
    tokio::spawn(async move {
        let deadline = Instant::now() + LEAVE_BUDGET;
        let turn_off = |(session, asked): (String, Asked)| {
            let browser = &browser;
            async move {
                let _asked = tokio::time::timeout_at(deadline, asked.asking.lock()).await;
                let target = CdpTarget::session(session);
                let _ = browser
                    .call_target(&target, "Runtime.disable", json!({}), deadline)
                    .await;
            }
        };
        let page = async {
            futures_util::future::join_all(own.into_iter().map(turn_off)).await;
            // The last events from before the answers are ignored first.
            if let Some(handled) = browser.transport.mark_events() {
                let _ = tokio::time::timeout_at(deadline, handled).await;
            }
            drop(done);
        };
        // Nobody waits for the frames of the page before: they are gone, and may never answer.
        let frames = futures_util::future::join_all(frames.into_iter().map(turn_off));
        tokio::join!(page, frames);
    });
}

/// Whether the session's console is off, or on its way there. Its last events are then ignored: they would leave behind script
/// contexts nobody hears the end of, and the next reader gets the lines again.
pub(crate) fn is_off(state: &State, tab_id: &str, session: &str) -> bool {
    state.tabs.get(tab_id).is_some_and(|tab| {
        tab.external_tab_id.is_none() && !tab.logs.console.on.contains_key(session)
    })
}

/// Whether the tab can have a console. A person's own Chrome tab cannot: its pages would see the client that turns it
/// on, and no history tells which values to mask in what they logged before. A read says so instead of showing nothing.
pub(crate) fn is_available(handle: &TabHandle) -> bool {
    handle.external_tab_id.is_none()
}

/// Turns the console of the tab and its child frames on and waits, bounded, until what they logged
/// earlier is in the ring. A page that waits on a dialog cannot answer.
pub(crate) async fn enable(handle: &TabHandle) {
    if !is_available(handle) {
        return;
    }
    let until = handle.deadline.min(Instant::now() + CONSOLE_ENABLE_BUDGET);
    // Twice, because the tab may go to another site meanwhile, and the reader wants what that page logged.
    for _ in 0..2 {
        let sessions = loop {
            let asked = handle.with_tab(|t| {
                if t.dialog.is_some() {
                    return Ok(Vec::new());
                }
                // On only after off: then the page repeats all it logged, and nothing of it arrives twice.
                if let Some(off) = t.logs.console.going_off() {
                    return Err(off);
                }
                t.logs.console.wanted = true;
                let mut sessions: Vec<String> = t.frame_sessions.values().cloned().collect();
                sessions.push(t.session_id.clone());
                let current = &sessions;
                t.logs.console.on.retain(|on, _| current.contains(on));
                Ok(sessions)
            });
            match asked {
                None => return,
                Some(Ok(sessions)) => break sessions,
                Some(Err(mut off)) => {
                    if tokio::time::timeout_at(until, off.changed()).await.is_err() {
                        return;
                    }
                }
            }
        };
        if sessions.is_empty() {
            return;
        }
        futures_util::future::join_all(
            sessions
                .iter()
                .map(|session| enable_if_wanted(&handle.browser, &handle.tab_id, session, until)),
        )
        .await;
        // The replayed messages were queued before the answers: wait until they are handled.
        if let Some(handled) = handle.browser.transport.mark_events() {
            let _ = tokio::time::timeout_at(until, handled).await;
        }
        if handle.with_tab(|t| t.logs.console.wanted) != Some(false) {
            return;
        }
    }
}

/// How far the history of one document (with the frames it can read) covers its messages.
pub(crate) struct Covered {
    since: f64,
    complete: bool,
    /// Times nobody watched the fields, each from its start up to (not including) its end.
    gaps: Vec<(f64, f64)>,
}

impl Covered {
    /// None when the answer cannot be read, so it covers nothing.
    fn parse(read: &Value) -> Option<Self> {
        let gap = |gap: &Value| Some((gap[0].as_f64()?, gap[1].as_f64()?));
        Some(Self {
            since: read["since"].as_f64()?,
            complete: read["complete"].as_bool()?,
            gaps: read["gaps"]
                .as_array()?
                .iter()
                .map(gap)
                .collect::<Option<_>>()?,
        })
    }

    /// Whether every value a sensitive field held when this was logged is known.
    fn covers(&self, logged_at: f64) -> bool {
        self.complete
            && logged_at >= self.since
            && !self
                .gaps
                .iter()
                .any(|(from, to)| (*from..*to).contains(&logged_at))
    }
}

/// Reads the values the sensitive fields of the handle's document held into the tab's log secrets.
/// None when the document cannot be read.
pub(crate) async fn read_history(handle: &TabHandle) -> Option<Covered> {
    if handle.external_tab_id.is_some() {
        return None;
    }
    handle.call_world(&HISTORY_LATE_FN, &[]).await.ok()?;
    let read = handle.call_world(HISTORY_READ_FN, &[]).await.ok()?;
    let values = read["values"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    handle.with_tab(|t| t.logs.console.remember(values));
    Covered::parse(&read)
}

/// Withholds a message whose document is gone ([Console::orphan]); returns whether it was one.
pub(crate) fn withhold_orphan(
    state: &mut State,
    tab_id: &str,
    session: &str,
    method: &str,
    params: &Value,
) -> bool {
    let Some(tab) = state.tabs.get_mut(tab_id) else {
        return false;
    };
    let Some(counts) = tab.logs.console.orphan(session, method, params) else {
        return false;
    };
    tab.logs.dropped += u64::from(counts);
    true
}

/// Whose request this is cannot be told yet: it names a child frame, and the session's script contexts
/// are not known. [settle] asks again once they are.
pub(crate) fn unjudged(
    state: &State,
    tab_id: &str,
    session: &str,
    method: &str,
    params: &Value,
) -> Option<Unjudged> {
    let tab = state.tabs.get(tab_id)?;
    let frame = params["frameId"].as_str()?;
    if !method.starts_with("Network.")
        || tab.external_tab_id.is_some()
        || frame == tab.main_frame_id
        || state.child_contexts.knows(session)
    {
        return None;
    }
    Some(Unjudged {
        session: session.to_owned(),
        frame: frame.to_owned(),
        loader: params["loaderId"].as_str().map(str::to_owned),
    })
}

/// The child frame the request belongs to (None: the tab's own), or Err when it must not be shown.
fn judge(
    state: &mut State,
    tab_id: &str,
    unjudged: &Unjudged,
    blocked_hosts: &[String],
) -> Result<Option<String>, ()> {
    let same_document = state
        .frames
        .loader
        .get(&unjudged.frame)
        .is_none_or(|(_, now)| unjudged.loader.as_ref().is_none_or(|then| then == now));
    if !same_document
        || !state.child_contexts.knows(&unjudged.session)
        || !state.frames.url.contains_key(&unjudged.frame)
    {
        return Err(());
    }
    let source = oopif::log_source(
        state,
        tab_id,
        &unjudged.session,
        "Network.requestWillBeSent",
        &json!({"frameId": unjudged.frame}),
        blocked_hosts,
    );
    match source {
        Some(LogSource::Tab) => Ok(None),
        Some(LogSource::Frame(frame)) => Ok(Some(frame)),
        None => Err(()),
    }
}

/// First half of settling: finds the child frame of every request recorded before the script contexts
/// were known, and withholds those that stay unknown.
pub(super) fn judge_requests(handle: &TabHandle) {
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let mut state = handle
        .browser
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(tab) = state.tabs.get_mut(&handle.tab_id) else {
        return;
    };
    let entries = std::mem::take(&mut tab.logs.entries);
    let mut withheld = 0;
    let kept = entries
        .into_iter()
        .filter_map(|mut entry: LogEntry| {
            if let Some(unjudged) = entry.unjudged.take() {
                match judge(&mut state, &handle.tab_id, &unjudged, &blocked_hosts) {
                    Ok(child) => entry.child = child,
                    Err(()) => {
                        withheld += 1;
                        return None;
                    }
                }
            }
            Some(entry)
        })
        .collect();
    if let Some(tab) = state.tabs.get_mut(&handle.tab_id) {
        tab.logs.entries = kept;
        tab.logs.dropped += withheld;
    }
}

/// Second half: a message logged before the console was on stays only when the history of its document
/// covers it. Later reads keep the answer, as the document may be gone by then.
pub(super) fn settle_replayed(
    handle: &TabHandle,
    own: Option<&Covered>,
    frames: &HashMap<String, Option<Covered>>,
) {
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let mut state = handle
        .browser
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let State {
        tabs,
        frames: known,
        ..
    } = &mut *state;
    let Some(tab) = tabs.get_mut(&handle.tab_id) else {
        return;
    };
    let main = tab.main_frame_id.clone();
    // The child frame was open to agents under every address its document had.
    let always_open = |frame: &str| {
        let mut current = Some(frame.to_owned());
        for _ in 0..64 {
            let Some(at) = current else {
                return false;
            };
            if at == main {
                return true;
            }
            let closed = |url: &str| {
                !oopif::inherits_parent(url) && oopif::is_fenced_frame_url(url, &blocked_hosts)
            };
            if known
                .addresses(&at)
                .any(|url| url.is_empty() || closed(url))
            {
                return false;
            }
            current = known.parent.get(&at).cloned();
        }
        false
    };
    let before = tab.logs.entries.len();
    tab.logs.entries.retain_mut(|entry| {
        let Some(replay) = entry.replayed.take() else {
            return true;
        };
        let (covered, frame) = match &entry.child {
            None => (own, main.as_str()),
            Some(frame) => (frames.get(frame).and_then(Option::as_ref), frame.as_str()),
        };
        known.loader.get(frame).map(|(_, loader)| loader) == replay.document.as_ref()
            && covered.is_some_and(|c| c.covers(replay.logged_at))
            && (entry.child.is_none() || always_open(frame))
    });
    tab.logs.dropped += (before - tab.logs.entries.len()) as u64;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_covers_nothing_before_it_began_or_inside_a_gap() {
        let answer =
            json!({"values": [], "complete": true, "since": 10.0, "gaps": [[20, 23], [30, 31]]});
        let covered = Covered::parse(&answer).unwrap();
        for (at, shown) in [
            (9.9, false),
            (10.0, true),
            (19.9, true),
            (20.0, false),
            (22.9, false),
            (23.0, true),
            (30.5, false),
            (31.0, true),
        ] {
            assert_eq!(covered.covers(at), shown, "{at}");
        }
        let mut partial = answer.clone();
        partial["complete"] = json!(false);
        assert!(!Covered::parse(&partial).unwrap().covers(15.0));
        for gaps in [json!(null), json!([[20]]), json!([["a", 23]])] {
            let mut unreadable = answer.clone();
            unreadable["gaps"] = gaps;
            assert!(Covered::parse(&unreadable).is_none(), "{unreadable}");
        }
    }
}
