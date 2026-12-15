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
//! separate, durable obligation ([ReplyObligations]): it waits for the work it needs, and the
//! next reply the bot delivers to the person settles it exactly once. The obligations are stored
//! with the host's data, so a restart does not lose them.

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;

use goat2_contracts::{InputId, ThreadId};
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
/// The file the host keeps them in.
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
    /// The input that last woke the bot to answer it ([ReplyObligations::woken]): only the run
    /// that carries it settles the obligation, so an unrelated reply never does.
    #[serde(default)]
    pub wake_input: Option<InputId>,
    /// How many wakes were sent for it (each wake's key is new, so a wake whose run was lost can
    /// be sent again).
    #[serde(default)]
    pub wakes: u32,
}

impl ReplyObligation {
    pub fn is_due(&self) -> bool {
        self.waiting_on.is_empty()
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
            wake_input: None,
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

    /// The next wake for `thread`'s due obligations: its count goes up (returned, for the wake's
    /// key). None when nothing is due there.
    pub fn next_wake(&mut self, thread: &ThreadId) -> Option<(InputId, u32)> {
        let o = self
            .open
            .iter_mut()
            .find(|o| &o.thread_id == thread && o.is_due())?;
        o.wakes += 1;
        Some((o.input_id.clone(), o.wakes))
    }

    /// The bot was woken for `thread` with input `wake`: its due obligations are answered by
    /// the run that carries it.
    pub fn woken(&mut self, thread: &ThreadId, wake: &InputId) -> bool {
        let mut changed = false;
        for o in self
            .open
            .iter_mut()
            .filter(|o| &o.thread_id == thread && o.is_due())
        {
            if o.wake_input.as_ref() != Some(wake) {
                o.wake_input = Some(wake.clone());
                changed = true;
            }
        }
        changed
    }

    /// Whether `input` is the wake of an open obligation on `thread`.
    pub fn is_wake(&self, thread: &ThreadId, input: &InputId) -> bool {
        self.open
            .iter()
            .any(|o| &o.thread_id == thread && o.wake_input.as_ref() == Some(input))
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

    /// Threads with an obligation due now.
    pub fn due_threads(&self) -> Vec<ThreadId> {
        let mut out: Vec<ThreadId> = Vec::new();
        for o in self.open.iter().filter(|o| o.is_due()) {
            if !out.contains(&o.thread_id) {
                out.push(o.thread_id.clone());
            }
        }
        out
    }

    /// A reply reached the person on `thread`: every due obligation there is settled, exactly
    /// once (a later call returns nothing for them). Obligations still waiting on work stay.
    pub fn deliver(&mut self, thread: &ThreadId) -> Vec<ReplyObligation> {
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|o| &o.thread_id == thread && o.is_due());
        self.open = keep;
        for o in &done {
            self.settled.push_back(o.input_id.clone());
        }
        while self.settled.len() > SETTLED_MAX {
            self.settled.pop_front();
        }
        done
    }

    /// The thread is gone: its obligations go with it.
    pub fn forget_thread(&mut self, thread: &ThreadId) -> bool {
        let before = self.open.len();
        self.open.retain(|o| &o.thread_id != thread);
        self.open.len() != before
    }

    /// Read them; a missing file is none.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    /// Write them whole (a unique temp file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
    }
}

#[cfg(test)]
#[path = "reply_sink_tests.rs"]
mod tests;
