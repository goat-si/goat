//! Results of a bot's background work that the person has not been told yet.
//!
//! A worker's report wakes its bot. The bot may read it and stay silent on purpose, because more
//! work for the same request is still running. So a silent wake neither settles a result nor loses
//! it: the result is held here, stored with the host's data ([HELD_RESULTS_FILE]), until one of
//! three things happens ([HeldResults::next]).
//!
//! 1. The bot answers the person ([HeldResults::answered]).
//! 2. No work is left, or the result waited too long: the bot is woken once for all of them.
//! 3. That wake brings no answer either, or the bot cannot run: the host writes one short line for
//!    each result.
//!
//! Pure state: the caller brings the clock and what the thread is doing ([ThreadNow]).

use std::path::Path;

use goat2_contracts::{ChildResultStatus, InputId, RunId, ThreadId};
use serde::{Deserialize, Serialize};

use super::reply_sink::{load_json, save_json};

/// The file the host keeps the held results in.
pub const HELD_RESULTS_FILE: &str = "bot-held-results.json";
/// Prefix of the `client_request_id` of a wake that asks a bot to report held results.
pub const HELD_WAKE_KEY: &str = "held-results:";
/// How a wake's text starts. A queued input does not keep its `client_request_id`, so this tells
/// a queued wake.
pub const HELD_WAKE_HEAD: &str =
    "[GOAT] The person has not heard about these results of your background work yet:";
/// Results one wake names; the rest are counted.
const WAKE_NAMES_MAX: usize = 20;

/// The run that took an input, and the thread's last log seq when it did: an answer of the run to
/// that input stands after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reader {
    pub run_id: RunId,
    #[serde(default)]
    pub after_seq: u64,
}

/// The one wake that asks the bot to report a held result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldWake {
    /// Its `client_request_id`.
    pub key: String,
    pub sent_at_ms: i64,
    /// The input it became, once the thread accepted it.
    #[serde(default)]
    pub input_id: Option<InputId>,
    #[serde(default)]
    pub reader: Option<Reader>,
}

/// One result the person has not been told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldResult {
    /// The bot's input that carries the worker's report.
    pub input_id: InputId,
    pub thread_id: ThreadId,
    pub worker_id: ThreadId,
    #[serde(default)]
    pub worker_run: Option<RunId>,
    /// Redacted and cut, as the line shows it.
    pub title: String,
    pub status: ChildResultStatus,
    /// The worker ended without saying anything.
    #[serde(default)]
    pub silent: bool,
    pub reported_at_ms: i64,
    /// The run that read the report; None while its input waits.
    #[serde(default)]
    pub reader: Option<Reader>,
    #[serde(default)]
    pub wake: Option<HeldWake>,
    /// The bot will not report it (the person stopped it, or its engine failed): the host writes
    /// the line next.
    #[serde(default)]
    pub line_due: bool,
}

impl HeldResult {
    /// A result the person should hear about even while other work goes on.
    fn is_urgent(&self) -> bool {
        self.status != ChildResultStatus::Completed
    }

    fn read_by(&self, run: &RunId) -> bool {
        let is = |r: &Option<Reader>| r.as_ref().is_some_and(|r| &r.run_id == run);
        is(&self.reader) || self.wake.as_ref().is_some_and(|w| is(&w.reader))
    }
}

/// How long a result may wait.
#[derive(Debug, Clone, Copy)]
pub struct HoldLimits {
    /// The bot's own time to answer, from the report or from the wake.
    pub answer_ms: i64,
    /// More of it while the bot's answer is being written.
    pub streaming_ms: i64,
    /// The longest a completed result waits behind other work.
    pub hold_ms: i64,
    /// The longest any other result waits, and the longest a woken bot may work on its answer.
    pub urgent_ms: i64,
}

/// What the bot's thread is doing.
#[derive(Debug, Clone, Default)]
pub struct ThreadNow {
    pub active_run: Option<RunId>,
    pub streaming: bool,
    /// Inputs wait and no run takes them: the bot cannot run.
    pub stuck: bool,
    /// Inputs wait to be taken.
    pub queued: bool,
    /// The thread was still busy at the last look: a worker that just ended may be about to
    /// report.
    pub settling: bool,
    /// Work the bot handed on is still running.
    pub work_left: bool,
}

/// What to do for a thread's held results now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Nothing is held.
    Done,
    /// Look again later.
    Wait,
    /// Wake the bot once for these.
    Wake(Vec<InputId>),
    /// Write a line for each of these.
    Lines(Vec<InputId>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldResults {
    #[serde(default)]
    pub held: Vec<HeldResult>,
}

impl HeldResults {
    /// Hold a result. The same report again changes nothing.
    pub fn hold(&mut self, result: HeldResult) -> bool {
        if self.held.iter().any(|h| h.input_id == result.input_id) {
            return false;
        }
        self.held.push(result);
        true
    }

    pub fn on<'a>(&'a self, thread: &'a ThreadId) -> impl Iterator<Item = &'a HeldResult> {
        self.held.iter().filter(move |h| &h.thread_id == thread)
    }

    /// Every thread with a held result, each once.
    pub fn threads(&self) -> Vec<ThreadId> {
        let mut threads: Vec<ThreadId> = Vec::new();
        for h in &self.held {
            if !threads.contains(&h.thread_id) {
                threads.push(h.thread_id.clone());
            }
        }
        threads
    }

    /// `run` took these inputs (it started with them, or took them as steers).
    pub fn bound(&mut self, run: &RunId, inputs: &[InputId], after_seq: u64) -> bool {
        let reader = Reader {
            run_id: run.clone(),
            after_seq,
        };
        let mut changed = false;
        for h in &mut self.held {
            if inputs.contains(&h.input_id) {
                h.reader = Some(reader.clone());
                changed = true;
            }
            if let Some(w) = &mut h.wake
                && w.input_id.as_ref().is_some_and(|i| inputs.contains(i))
            {
                w.reader = Some(reader.clone());
                changed = true;
            }
        }
        changed
    }

    /// A held result one of these inputs carries, or carries a wake for.
    pub fn carrying(&self, inputs: &[InputId]) -> Option<&HeldResult> {
        self.held.iter().find(|h| {
            inputs.contains(&h.input_id)
                || (h.wake.as_ref())
                    .and_then(|w| w.input_id.as_ref())
                    .is_some_and(|i| inputs.contains(i))
        })
    }

    /// `run` did not take these inputs after all.
    pub fn unbound(&mut self, run: &RunId, inputs: &[InputId]) -> bool {
        let mut changed = false;
        let mut release = |input: Option<&InputId>, reader: &mut Option<Reader>| {
            if input.is_some_and(|i| inputs.contains(i))
                && reader.as_ref().is_some_and(|r| &r.run_id == run)
            {
                *reader = None;
                changed = true;
            }
        };
        for h in &mut self.held {
            release(Some(&h.input_id), &mut h.reader);
            if let Some(w) = &mut h.wake {
                release(w.input_id.as_ref(), &mut w.reader);
            }
        }
        changed
    }

    /// The thread accepted the wake with this key.
    pub fn woken(&mut self, key: &str, input: &InputId) -> bool {
        let mut changed = false;
        for w in self.held.iter_mut().filter_map(|h| h.wake.as_mut()) {
            if w.key == key && w.input_id.is_none() {
                w.input_id = Some(input.clone());
                changed = true;
            }
        }
        changed
    }

    /// Whether `run` carries a held result or a wake for one.
    pub fn read_by(&self, run: &RunId) -> bool {
        self.held.iter().any(|h| h.read_by(run))
    }

    /// `run` gave the person its word on `thread`. It settles the results the run carries. An
    /// answer about the bot's own work (`own_work`: the run read a worker's report) also settles
    /// every other completed result the bot had read by then: that is how it sums up chained
    /// work. It never settles another worker's failure, which the person has to hear about.
    pub fn answered(&mut self, thread: &ThreadId, run: &RunId, own_work: bool) -> bool {
        self.settle_where(|h| {
            &h.thread_id == thread
                && (h.read_by(run) || (own_work && h.reader.is_some() && !h.is_urgent()))
        })
    }

    /// Drop the results `told` picks. A wake that names one of them and was not read yet is
    /// taken back from the others too ([Self::owns_wake]): they get a new one that names only what
    /// is left.
    fn settle_where(&mut self, told: impl Fn(&HeldResult) -> bool) -> bool {
        let unread: Vec<String> = (self.held.iter().filter(|h| told(h)))
            .filter_map(|h| h.wake.as_ref())
            .filter(|w| w.reader.is_none())
            .map(|w| w.key.clone())
            .collect();
        let before = self.held.len();
        self.held.retain(|h| !told(h));
        for h in self.held.iter_mut().filter(|h| !h.line_due) {
            if (h.wake.as_ref()).is_some_and(|w| unread.contains(&w.key)) {
                h.wake = None;
            }
        }
        self.held.len() != before
    }

    /// Whether the wake with this key still asks for something.
    pub fn owns_wake_key(&self, key: &str) -> bool {
        (self.held.iter()).any(|h| !h.line_due && h.wake.as_ref().is_some_and(|w| w.key == key))
    }

    /// Whether the queued wake `input` on `thread` still asks for something. While a wake's input
    /// is not known yet, any queued one may be it.
    pub fn owns_wake(&self, thread: &ThreadId, input: &InputId) -> bool {
        (self.on(thread).filter(|h| !h.line_due))
            .filter_map(|h| h.wake.as_ref())
            .any(|w| w.input_id.as_ref().is_none_or(|i| i == input))
    }

    /// After a restart, a wake that still waits in the queue counts from now: the time the host
    /// was down is not the bot's.
    pub fn wakes_wait_from(&mut self, queued: &[InputId], now_ms: i64) -> bool {
        let mut changed = false;
        for w in self.held.iter_mut().filter_map(|h| h.wake.as_mut()) {
            if w.reader.is_none() && w.input_id.as_ref().is_some_and(|i| queued.contains(i)) {
                w.sent_at_ms = now_ms;
                changed = true;
            }
        }
        changed
    }

    /// The bot will not report these: a line is due.
    pub fn give_up(&mut self, which: impl Fn(&HeldResult) -> bool) -> bool {
        let mut changed = false;
        for h in self.held.iter_mut().filter(|h| !h.line_due && which(h)) {
            h.line_due = true;
            changed = true;
        }
        changed
    }

    /// Results of these inputs are settled.
    pub fn settle(&mut self, inputs: &[InputId]) -> bool {
        self.settle_where(|h| inputs.contains(&h.input_id))
    }

    /// One wake goes out for these results.
    pub fn wake(&mut self, inputs: &[InputId], key: &str, now_ms: i64) {
        for h in self
            .held
            .iter_mut()
            .filter(|h| inputs.contains(&h.input_id))
        {
            h.wake = Some(HeldWake {
                key: key.to_owned(),
                sent_at_ms: now_ms,
                input_id: None,
                reader: None,
            });
        }
    }

    /// What to do for `thread` now.
    pub fn next(
        &self,
        thread: &ThreadId,
        now_ms: i64,
        limits: HoldLimits,
        state: &ThreadNow,
    ) -> Next {
        if self.on(thread).next().is_none() {
            return Next::Done;
        }
        let active = |reader: &Option<Reader>| {
            reader.is_some() && reader.as_ref().map(|r| &r.run_id) == state.active_run.as_ref()
        };
        let writing = if state.streaming {
            limits.streaming_ms
        } else {
            0
        };
        let line_due = |h: &HeldResult| {
            if h.line_due {
                return true;
            }
            match &h.wake {
                Some(w) => {
                    let limit = if active(&w.reader) {
                        limits.urgent_ms + writing
                    } else {
                        limits.answer_ms
                    };
                    now_ms - w.sent_at_ms >= limit
                }
                None => state.stuck && now_ms - h.reported_at_ms >= limits.answer_ms,
            }
        };
        let lines: Vec<InputId> = (self.on(thread).filter(|h| line_due(h)))
            .map(|h| h.input_id.clone())
            .collect();
        if !lines.is_empty() {
            return Next::Lines(lines);
        }
        let idle = state.active_run.is_none() && !state.queued && !state.settling;
        let due = |h: &HeldResult| {
            let age = now_ms - h.reported_at_ms;
            let longest = if h.is_urgent() {
                limits.urgent_ms
            } else {
                limits.hold_ms
            };
            h.wake.is_none()
                && (age >= longest + writing
                    || (idle && age >= limits.answer_ms && (h.is_urgent() || !state.work_left)))
        };
        if !self.on(thread).any(due) {
            return Next::Wait;
        }
        // One wake, one answer: it takes every result the bot has read along.
        Next::Wake(
            self.on(thread)
                .filter(|h| h.wake.is_none() && (h.reader.is_some() || due(h)))
                .map(|h| h.input_id.clone())
                .collect(),
        )
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        load_json(path)
    }

    /// Write them whole (a unique temp file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        save_json(self, path)
    }
}

/// The wake's text. `recaps` tells what workers did that ended without a word.
pub fn wake_text(results: &[HeldResult], work_left: bool, recaps: &[String]) -> String {
    let mut out = HELD_WAKE_HEAD.to_owned();
    for h in results.iter().take(WAKE_NAMES_MAX) {
        let state = match h.status {
            ChildResultStatus::Completed => "completed",
            ChildResultStatus::Failed => "failed",
            ChildResultStatus::Interrupted | ChildResultStatus::InterruptedByRestart => "stopped",
            _ => "ended",
        };
        out.push_str(&format!("\n- {} ({state}, {})", h.title, h.worker_id));
    }
    if results.len() > WAKE_NAMES_MAX {
        out.push_str(&format!("\n- and {} more", results.len() - WAKE_NAMES_MAX));
    }
    for recap in recaps {
        out.push('\n');
        out.push_str(recap);
    }
    out.push_str("\nTheir reports are in this conversation, and in full in each worker's thread. Tell the person now, in their language and your own words, in one final message that covers all of them, with anything that failed first.");
    if work_left {
        out.push_str(" Other work is still running: say what is still open.");
    }
    out.push_str(" If you already told them, say so in one short sentence. Do not end this turn with NO_REPLY or only an acknowledgement.");
    out
}

#[cfg(test)]
#[path = "held_results_tests.rs"]
mod tests;
