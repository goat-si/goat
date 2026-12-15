//! Where a bot execution's reply may go, and the person's replies a bot still owes.
//!
//! Every bot execution has an origin ([ExecutionOrigin]) and a reply sink ([ReplySink]). The host
//! enforces the sink at every delivery point ([DeliveryTarget]): an execution that serves internal
//! board or bot-to-bot work ([ReplySink::InternalBoard]) never reaches the person's chat, an
//! external channel (Slack, Telegram, Discord) or the person's memory, whatever text it writes.
//! A model's own "no reply" marker is never the boundary; the sink is.
//!
//! When a person's message ends up inside such an execution (steered into it while it ran), its
//! answer is withheld with everything else the execution writes, so the person's reply becomes a
//! separate, durable obligation ([ReplyObligations]). It waits for the work it needs, then one
//! wake at a time per thread asks the bot to answer it; only the run that carries that wake
//! settles the obligations bound to it ([ReplyObligations::deliver_run]). Each step is stored
//! with the host's data, so a restart resumes it ([ReplyObligation::wake_after_seq] tells where
//! in the thread's log to look for a reply written just before it).
//!
//! The marks that make an input internal ([InputMarks]) are stored too: an input queued behind
//! another run keeps its sink across a restart.

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;

use goat2_contracts::{InputId, RunId, ThreadId};
use serde::{Deserialize, Serialize};

/// Who started a bot execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionOrigin {
    /// A person's message (in the app or a connected channel).
    Person,
    /// A scheduled routine.
    Routine,
    /// Internal board or bot-to-bot work: no person reads its output directly.
    InternalBoard,
}

/// Where an execution's reply may be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplySink {
    /// The person's chat with the bot in GOAT.
    UserChat,
    /// A connected external channel (its replies are mirrored in the bot's chat too).
    ExternalChannel,
    /// Internal work: nothing is delivered to a person, a channel or memory.
    InternalBoard,
}

/// A place a reply or its side effects can reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeliveryTarget {
    UserChat,
    ExternalChannel,
    /// The person's own memory (a bot's notes, memory captures).
    PersonalMemory,
}

impl ExecutionOrigin {
    /// The sink an execution of this origin gets when nothing narrower is set.
    pub fn reply_sink(self) -> ReplySink {
        match self {
            Self::Person | Self::Routine => ReplySink::UserChat,
            Self::InternalBoard => ReplySink::InternalBoard,
        }
    }
}

impl ReplySink {
    fn rank(self) -> u8 {
        match self {
            Self::UserChat => 0,
            Self::ExternalChannel => 1,
            Self::InternalBoard => 2,
        }
    }

    /// The narrower of two sinks: an execution that carries internal work stays internal.
    pub fn narrowest(self, other: Self) -> Self {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }

    /// Whether a reply of this sink may reach `target`. Text from an external channel never
    /// enters the person's memory; internal work reaches nothing.
    pub fn allows(self, target: DeliveryTarget) -> bool {
        match self {
            Self::UserChat => true,
            Self::ExternalChannel => target != DeliveryTarget::PersonalMemory,
            Self::InternalBoard => false,
        }
    }
}

/// Settled obligations remembered so a settled one is never opened or delivered again.
pub const SETTLED_MAX: usize = 512;
/// Open obligations kept at most (the oldest are dropped first, loudly, by the host).
pub const OPEN_MAX: usize = 256;
/// Wakes sent for one obligation before the host answers it with its fixed line.
pub const MAX_WAKES: u32 = 3;
/// The file the host keeps the obligations in.
pub const OBLIGATIONS_FILE: &str = "bot-reply-obligations.json";

/// A person's message on a bot thread that still needs its reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyObligation {
    pub thread_id: ThreadId,
    pub input_id: InputId,
    pub opened_at_ms: i64,
    /// The language tag the host writes its own lines in for this message.
    #[serde(default)]
    pub lang: String,
    /// Work (worker threads) the reply waits for; empty: due now.
    #[serde(default)]
    pub waiting_on: BTreeSet<ThreadId>,
    /// A wake for it is under way ([ReplyObligations::next_wake]) and not yet released or
    /// settled: no second wake is sent for its thread meanwhile.
    #[serde(default)]
    pub wake_pending: bool,
    /// The input of that wake, once the thread accepted it.
    #[serde(default)]
    pub wake_input: Option<InputId>,
    /// The run that carries the wake, once it started (or took it as a steer).
    #[serde(default)]
    pub wake_run: Option<RunId>,
    /// The thread's last log seq when the wake run took the wake: its reply, if written, is
    /// after it.
    #[serde(default)]
    pub wake_after_seq: Option<u64>,
    /// Wakes sent for it ([MAX_WAKES]).
    #[serde(default)]
    pub wakes: u32,
}

impl ReplyObligation {
    pub fn is_due(&self) -> bool {
        self.waiting_on.is_empty()
    }

    fn release(&mut self) {
        self.wake_pending = false;
        self.wake_input = None;
        self.wake_run = None;
        self.wake_after_seq = None;
    }
}

/// The open obligations and the recently settled ones. Pure state: no clock, no disk access
/// beyond [Self::load] and [Self::save].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyObligations {
    #[serde(default)]
    pub open: Vec<ReplyObligation>,
    #[serde(default)]
    pub settled: VecDeque<InputId>,
}

impl ReplyObligations {
    /// Open an obligation for the person's `input` on `thread`, waiting on `waiting_on`. An
    /// input already open or already settled opens nothing (returns false).
    pub fn open(
        &mut self,
        thread: &ThreadId,
        input: &InputId,
        lang: &str,
        waiting_on: BTreeSet<ThreadId>,
        now_ms: i64,
    ) -> bool {
        if self.settled.contains(input) || self.open.iter().any(|o| &o.input_id == input) {
            return false;
        }
        self.open.push(ReplyObligation {
            thread_id: thread.clone(),
            input_id: input.clone(),
            opened_at_ms: now_ms,
            lang: lang.to_owned(),
            waiting_on,
            wake_pending: false,
            wake_input: None,
            wake_run: None,
            wake_after_seq: None,
            wakes: 0,
        });
        if self.open.len() > OPEN_MAX {
            let over = self.open.len() - OPEN_MAX;
            self.open.drain(..over);
        }
        true
    }

    /// Work `work` finished: obligations waiting on it stop waiting. Returns whether anything
    /// changed (to be written) and the threads with an obligation that became due.
    pub fn work_finished(&mut self, work: &ThreadId) -> (bool, Vec<ThreadId>) {
        let mut changed = false;
        let mut due = Vec::new();
        for o in &mut self.open {
            if o.waiting_on.remove(work) {
                changed = true;
                if o.is_due() && !due.contains(&o.thread_id) {
                    due.push(o.thread_id.clone());
                }
            }
        }
        (changed, due)
    }

    /// Every worker some open obligation waits on.
    pub fn waiting_workers(&self) -> BTreeSet<ThreadId> {
        self.open
            .iter()
            .flat_map(|o| o.waiting_on.iter().cloned())
            .collect()
    }

    /// Whether a wake is under way on `thread`.
    pub fn waking(&self, thread: &ThreadId) -> bool {
        self.open
            .iter()
            .any(|o| &o.thread_id == thread && o.wake_pending)
    }

    /// The next wake for `thread`: every due obligation there that has no wake yet is bound to
    /// it and counts it. None while another wake is under way on the thread, or nothing is due.
    /// Returns the oldest bound input and the highest wake count (for the wake's key).
    pub fn next_wake(&mut self, thread: &ThreadId) -> Option<(InputId, u32)> {
        if self.waking(thread) {
            return None;
        }
        let mut first: Option<(InputId, u32)> = None;
        for o in self
            .open
            .iter_mut()
            .filter(|o| &o.thread_id == thread && o.is_due())
        {
            o.wake_pending = true;
            o.wakes += 1;
            first = Some(match first {
                None => (o.input_id.clone(), o.wakes),
                Some((input, n)) => (input, n.max(o.wakes)),
            });
        }
        first
    }

    /// The thread accepted wake input `wake`: the obligations its pending wake is for take it.
    pub fn woken(&mut self, thread: &ThreadId, wake: &InputId) -> bool {
        let mut changed = false;
        for o in self
            .open
            .iter_mut()
            .filter(|o| &o.thread_id == thread && o.wake_pending && o.wake_input.is_none())
        {
            o.wake_input = Some(wake.clone());
            changed = true;
        }
        changed
    }

    /// Run `run` took wake input `wake` (started with it, or as a steer) when the thread's log
    /// was at `after_seq`. Returns the thread it answers on.
    pub fn bound_run(&mut self, wake: &InputId, run: &RunId, after_seq: u64) -> Option<ThreadId> {
        let mut thread = None;
        for o in self
            .open
            .iter_mut()
            .filter(|o| o.wake_input.as_ref() == Some(wake))
        {
            o.wake_run = Some(run.clone());
            o.wake_after_seq = Some(after_seq);
            thread = Some(o.thread_id.clone());
        }
        thread
    }

    /// The wake run `run` wrote its reply: the obligations bound to it are settled, exactly
    /// once. Others on the thread (due later, or waiting) stay.
    pub fn deliver_run(&mut self, run: &RunId) -> Vec<ReplyObligation> {
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|o| o.wake_run.as_ref() == Some(run));
        self.open = keep;
        for o in &done {
            self.settled.push_back(o.input_id.clone());
        }
        while self.settled.len() > SETTLED_MAX {
            self.settled.pop_front();
        }
        done
    }

    /// The wake run `run` ended without a reply: its obligations wait for `waiting_on` (work the
    /// thread still runs) and may be woken again. Returns the threads released.
    pub fn release_run(&mut self, run: &RunId, waiting_on: &BTreeSet<ThreadId>) -> Vec<ThreadId> {
        let mut threads = Vec::new();
        for o in self
            .open
            .iter_mut()
            .filter(|o| o.wake_run.as_ref() == Some(run))
        {
            o.release();
            o.waiting_on = waiting_on.clone();
            if !threads.contains(&o.thread_id) {
                threads.push(o.thread_id.clone());
            }
        }
        threads
    }

    /// The pending wake of `thread` never reached it (the send failed, or the input was lost):
    /// its obligations may be woken again.
    pub fn release_unsent(&mut self, thread: &ThreadId) -> bool {
        let mut changed = false;
        for o in self
            .open
            .iter_mut()
            .filter(|o| &o.thread_id == thread && o.wake_pending && o.wake_run.is_none())
        {
            o.release();
            changed = true;
        }
        changed
    }

    /// Settle `thread`'s due obligations that used up their wakes ([MAX_WAKES]) and are not
    /// under way: the host answers them with its fixed line.
    pub fn exhausted(&self, thread: &ThreadId) -> bool {
        self.open.iter().any(|o| {
            &o.thread_id == thread && o.is_due() && !o.wake_pending && o.wakes >= MAX_WAKES
        })
    }

    /// Settle the obligations of `thread` [Self::exhausted] names.
    pub fn settle_exhausted(&mut self, thread: &ThreadId) -> Vec<ReplyObligation> {
        let (done, keep): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.open).into_iter().partition(|o| {
                &o.thread_id == thread && o.is_due() && !o.wake_pending && o.wakes >= MAX_WAKES
            });
        self.open = keep;
        for o in &done {
            self.settled.push_back(o.input_id.clone());
        }
        while self.settled.len() > SETTLED_MAX {
            self.settled.pop_front();
        }
        done
    }

    /// Settle the obligations of `thread` named by `inputs` (answered by the host's own line).
    pub fn settle_inputs(&mut self, inputs: &[InputId]) -> usize {
        let before = self.open.len();
        self.open.retain(|o| !inputs.contains(&o.input_id));
        for input in inputs {
            if !self.settled.contains(input) {
                self.settled.push_back(input.clone());
            }
        }
        while self.settled.len() > SETTLED_MAX {
            self.settled.pop_front();
        }
        before - self.open.len()
    }

    /// The open obligations of `thread`, oldest first.
    pub fn owed(&self, thread: &ThreadId) -> Vec<&ReplyObligation> {
        self.open
            .iter()
            .filter(|o| &o.thread_id == thread)
            .collect()
    }

    /// Whether `thread` has an obligation that is due now.
    pub fn has_due(&self, thread: &ThreadId) -> bool {
        self.open
            .iter()
            .any(|o| &o.thread_id == thread && o.is_due())
    }

    /// Threads with an obligation that is due now.
    pub fn due_threads(&self) -> Vec<ThreadId> {
        let mut out: Vec<ThreadId> = Vec::new();
        for o in self.open.iter().filter(|o| o.is_due()) {
            if !out.contains(&o.thread_id) {
                out.push(o.thread_id.clone());
            }
        }
        out
    }

    /// The thread is gone: its obligations go with it.
    pub fn forget_thread(&mut self, thread: &ThreadId) -> bool {
        let before = self.open.len();
        self.open.retain(|o| &o.thread_id != thread);
        self.open.len() != before
    }

    /// Read them; a missing file is none.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        load_json(path)
    }

    /// Write them whole (a unique temp file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        save_json(self, path)
    }
}

/// Input marks kept at most: past it marking fails (the caller must not send the input).
pub const MARKS_MAX: usize = 16_384;
/// A mark older than this belongs to an input that never ran: it is pruned.
pub const MARK_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The file the host keeps input marks in.
pub const MARKS_FILE: &str = "bot-reply-sinks.json";

/// The sink set on an input before it was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputMark {
    pub input_id: InputId,
    pub sink: ReplySink,
    pub at_ms: i64,
}

/// No room for another input mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarksFull;

/// The marks of inputs not yet run, stored so a queued input keeps its sink across a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputMarks {
    #[serde(default)]
    pub marks: Vec<InputMark>,
}

impl InputMarks {
    /// Mark `input` (narrowing a mark it has). Expired marks go first; past [MARKS_MAX] the
    /// mark is refused.
    pub fn mark(&mut self, input: &InputId, sink: ReplySink, now_ms: i64) -> Result<(), MarksFull> {
        if let Some(m) = self.marks.iter_mut().find(|m| &m.input_id == input) {
            m.sink = m.sink.narrowest(sink);
            return Ok(());
        }
        self.marks.retain(|m| now_ms - m.at_ms < MARK_TTL_MS);
        if self.marks.len() >= MARKS_MAX {
            return Err(MarksFull);
        }
        self.marks.push(InputMark {
            input_id: input.clone(),
            sink,
            at_ms: now_ms,
        });
        Ok(())
    }

    /// The narrowest sink marked on `inputs`, taking their marks.
    pub fn take(&mut self, inputs: &[InputId]) -> Option<ReplySink> {
        let mut sink: Option<ReplySink> = None;
        self.marks.retain(|m| {
            if inputs.contains(&m.input_id) {
                sink = Some(sink.map_or(m.sink, |cur| cur.narrowest(m.sink)));
                false
            } else {
                true
            }
        });
        sink
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        load_json(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        save_json(self, path)
    }
}

fn load_json<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> std::io::Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(err) => Err(err),
    }
}

fn save_json<T: Serialize>(value: &T, path: &Path) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

#[cfg(test)]
#[path = "reply_sink_tests.rs"]
mod tests;
