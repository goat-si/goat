//! Session state of one native Muse thread (engine-helper muse/index.ts `MuseSession` fields).

use std::collections::{BTreeMap, HashMap, HashSet};

use goat2_contracts::RuntimeMode;
use serde_json::Value;
use tokio::sync::watch;

use super::agents::{Agent, Outliving};
use super::goal::KnownGoal;
use super::skills::SkillRefresh;
use super::tasks::{BackgroundTasks, FinishedItems};
use crate::muse::approvals::ShownQuestion;
use crate::muse::items::BoundedDelta;
use goat2_usage::muse::usage::ThreadUsage;

/// index.ts: a turn's inbox and a held wake turn's buffer stop at this many events.
pub(super) const EVENT_BUFFER_CAP: usize = 2048;

/// One GOAT turn and the Muse turn it runs on (index.ts `Active`).
pub(super) struct Turn {
    /// The id the host knows (Muse's own for a started turn, a GOAT id for a continuation).
    pub(super) id: String,
    /// Muse's turn id.
    pub(super) native: String,
    pub(super) interrupted: bool,
    /// `turn/start` was acknowledged (or the turn is a continuation).
    pub(super) admitted: bool,
    /// Notifications are queued until admission replays them in order.
    pub(super) draining: bool,
    pub(super) queue: Vec<(String, Value)>,
    /// Latest revision of each native item, in first-seen order (a JS `Map`).
    pub(super) items: Vec<(String, Value)>,
    pub(super) deltas: BoundedDelta,
    pub(super) completed: HashSet<String>,
    /// Further Muse turns that run inside this GOAT turn (a held wake, a queued turn).
    pub(super) joined: HashSet<String>,
    /// The held wake turn this start adopted (its offer was withdrawn); offered again if the start sends nothing.
    pub(super) adopted_wake: Option<String>,
    /// `session/compact` runs, not a Muse turn (session/compact.rs).
    pub(super) compacting: bool,
    /// `turn/foregroundCompleted`: what still runs is background work.
    pub(super) foreground_completed: bool,
    /// The turn's subagents and workflows, by native item id.
    pub(super) agents: HashMap<String, Agent>,
    pub(super) done: watch::Sender<bool>,
}

impl Turn {
    pub(super) fn new(id: String, native: String, admitted: bool) -> Self {
        Self {
            id,
            native,
            interrupted: false,
            admitted,
            draining: true,
            queue: Vec::new(),
            items: Vec::new(),
            deltas: BoundedDelta::default(),
            completed: HashSet::new(),
            joined: HashSet::new(),
            adopted_wake: None,
            compacting: false,
            foreground_completed: false,
            agents: HashMap::new(),
            done: watch::channel(false).0,
        }
    }

    pub(super) fn item(&self, id: &str) -> Option<&Value> {
        self.items.iter().find(|(key, _)| key == id).map(|(_, v)| v)
    }

    /// `Map.set`: replace in place, or append.
    pub(super) fn set_item(&mut self, id: String, native: Value) {
        match self.items.iter_mut().find(|(key, _)| *key == id) {
            Some((_, slot)) => *slot = native,
            None => self.items.push((id, native)),
        }
    }

    /// Wakes whoever waits for this turn's end (an interrupt).
    pub(super) fn finish(&self) {
        self.done.send_replace(true);
    }
}

/// A request shown to the host (index.ts `pending` entries).
pub(super) struct Pending {
    /// The native `approval/*` or `userInput/*` params.
    pub(super) params: Value,
    /// Shown without a turn (a session request).
    pub(super) runless: bool,
    pub(super) shown: Vec<ShownQuestion>,
    pub(super) is_screen: bool,
    pub(super) non_cacheable: bool,
}

/// A Muse turn that started with no GOAT turn running, offered as a continuation.
pub(super) struct Wake {
    pub(super) id: String,
    pub(super) offer: String,
    pub(super) events: Vec<(String, Value)>,
}

pub(super) struct State {
    /// The mode Muse last confirmed.
    pub(super) runtime_mode: RuntimeMode,
    /// A mode change went out and Muse has not confirmed it: either mode may be in effect.
    pub(super) mode_unconfirmed: bool,
    /// Moves when a `set_config` begins and when it ends. A start that overlaps one cannot tell whose settings
    /// are newer, so it is declined.
    pub(super) config_epoch: u64,
    /// The last wanted mode needs the other sandbox flag.
    pub(super) needs_new_process: bool,
    pub(super) background: BackgroundTasks,
    pub(super) finished: FinishedItems,
    /// Agents and background tool calls still running after their turn, by native item id.
    pub(super) outliving: BTreeMap<String, Outliving>,
    pub(super) active: Option<Turn>,
    pub(super) closed: bool,
    pub(super) starting: bool,
    pub(super) uncertain: bool,
    /// An unnamed interrupt (the host's stop of a start in flight) landed while `starting`: the start is
    /// declined if `turn/start` has not gone out, or its turn is interrupted as soon as Muse admits it.
    pub(super) start_stopped: bool,
    /// Shown requests by handle, in shown order.
    pub(super) pending: Vec<(String, Pending)>,
    /// Native key (`approval:<id>` / `question:<id>`) to the handle it is shown under.
    pub(super) shown_keys: HashMap<String, String>,
    /// Workflow-child approvals GOAT is accepting itself, with the token of the latest accept.
    pub(super) child_accepts: HashMap<String, u64>,
    pub(super) next_token: u64,
    pub(super) wake: Option<Wake>,
    pub(super) usage: ThreadUsage,
    pub(super) preamble: String,
    pub(super) preamble_sent: bool,
    /// The model Muse last confirmed. Blank: unknown.
    pub(super) model: String,
    pub(super) delta_kinds: HashMap<String, &'static str>,
    pub(super) goal: KnownGoal,
    pub(super) skill_refresh: SkillRefresh,
}

impl State {
    pub(super) fn new(runtime_mode: RuntimeMode, model: String, preamble: String) -> Self {
        Self {
            runtime_mode,
            mode_unconfirmed: false,
            config_epoch: 0,
            needs_new_process: false,
            background: BackgroundTasks::default(),
            finished: FinishedItems::default(),
            outliving: BTreeMap::new(),
            active: None,
            closed: false,
            starting: false,
            uncertain: false,
            start_stopped: false,
            pending: Vec::new(),
            shown_keys: HashMap::new(),
            child_accepts: HashMap::new(),
            next_token: 0,
            wake: None,
            usage: ThreadUsage::default(),
            preamble,
            preamble_sent: false,
            model,
            delta_kinds: HashMap::new(),
            goal: watch::channel(None).0,
            skill_refresh: SkillRefresh::default(),
        }
    }

    /// Something in this process would be lost with it.
    pub(super) fn has_pending_work(&self) -> bool {
        !self.closed
            && (self.starting
                || self.active.is_some()
                || self.wake.is_some()
                || !self.pending.is_empty()
                || !self.child_accepts.is_empty()
                || self.background.is_running())
    }

    pub(super) fn pending(&self, key: &str) -> Option<&Pending> {
        self.pending.iter().find(|(k, _)| k == key).map(|(_, p)| p)
    }

    pub(super) fn remove_pending(&mut self, key: &str) -> Option<Pending> {
        let at = self.pending.iter().position(|(k, _)| k == key)?;
        Some(self.pending.remove(at).1)
    }

    pub(super) fn set_pending(&mut self, key: String, pending: Pending) {
        match self.pending.iter_mut().find(|(k, _)| *k == key) {
            Some((_, slot)) => *slot = pending,
            None => self.pending.push((key, pending)),
        }
    }

    /// Forget the native key a handle was shown for (its request closed without a resolution).
    pub(super) fn forget_shown(&mut self, key: &str) {
        self.shown_keys.retain(|_, shown| shown != key);
    }
}
