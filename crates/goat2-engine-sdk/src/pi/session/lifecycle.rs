//! What the engine says its session is doing: the get_state answer, and the lifecycle an OmO engine also
//! sends on every change. Every reader of either one goes through here.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

/// The wait for a get_state answer at an idle check. The host's thread waits with it.
const IDLE_READ: Duration = PROBE_TIMEOUT;
/// Idle checks in a row that keep an engine whose answer did not come. After them the last state it
/// reported decides, so an engine that hangs is still stopped.
const UNANSWERED_READS: u8 = 2;
/// How long the engine is kept after its last background work ended, in a turn or after it. OmO holds a
/// monitor's event back to join it with later ones (terminal setting coalesceWindowMs, 2 s unless set,
/// 60 s at most) and says done and quiet meanwhile, so the wake is on its way without a sign of it.
pub(super) const WAKE_GRACE: Duration = Duration::from_secs(60);

/// Why an OmO session is not quiet although its process does nothing for it: a person has to act, and
/// the session file keeps what they have to act on. A turn that ends with a question to the person is
/// one of these. A reason that is not listed needs the process.
const WAITS_FOR_PERSON: [&str; 13] = [
    "question",
    "approval",
    "human_wait",
    "goal_blocked",
    "goal_paused",
    "interrupted_run",
    "run_paused",
    "held",
    "session_hold",
    "inherited_hold",
    "run_fence",
    "engine_turn_cap",
    "blocked_by_history",
];

/// The data of one get_state answer.
pub(super) struct EngineState<'a>(pub(super) &'a Value);

impl EngineState<'_> {
    fn queued(&self) -> bool {
        self.0["pendingMessageCount"].as_u64().unwrap_or(0) > 0
    }
    /// No run, compaction or queued message: a turn that settled is over and the next one may start.
    /// This says nothing about work that goes on between runs ([Self::owed]).
    pub(super) fn between_runs(&self) -> bool {
        self.0["isStreaming"] == false && self.0["isCompacting"] != true && !self.queued()
    }
    /// The engine is at work on a run, or gets to its queue after one.
    pub(super) fn busy(&self) -> bool {
        let lifecycle = &self.0["lifecycle"];
        self.0["isStreaming"] == true
            || self.0["isCompacting"] == true
            || self.queued()
            || lifecycle["state"] == "running"
            || lifecycle["restoring"] == true
    }
    /// What the session still waits for. None: this engine does not report it.
    pub(super) fn owed(&self) -> Option<OwedWork> {
        let (lifecycle, quiescence) = (&self.0["lifecycle"], &self.0["quiescence"]);
        if !lifecycle.is_object() && !quiescence.is_object() {
            return None;
        }
        let mut owed = OwedWork::from_lifecycle(lifecycle);
        if quiescence["quiet"] == false {
            let blockers: Vec<&str> = quiescence["blockers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            owed.holds |= blockers.is_empty()
                || blockers.iter().any(|blocker| match *blocker {
                    "retry" => !self.retry_is_over(),
                    other => !WAITS_FOR_PERSON.contains(&other),
                });
            if blockers.contains(&"background") || blockers.contains(&"bash") {
                owed.background = owed.background.max(1);
            }
            if blockers.contains(&"children") {
                owed.children = owed.children.max(1);
            }
        }
        Some(owed)
    }
    /// A failed run keeps naming its retry time after that has passed. A run that still retries is
    /// never failed.
    fn retry_is_over(&self) -> bool {
        let lifecycle = &self.0["lifecycle"];
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as f64;
        lifecycle["state"] == "failed"
            && lifecycle["failure"]["retryAtMs"]
                .as_f64()
                .is_some_and(|at| at <= now)
            && self.0["retryWait"].is_null()
            && self.0["retryAttempt"].as_u64().unwrap_or(0) == 0
    }
}

/// Work of the session that goes on, or comes back, without a turn of GOAT's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct OwedWork {
    /// The engine's number for this state; a later one is never lower.
    seq: Option<u64>,
    /// It ends with the process.
    pub(super) holds: bool,
    /// Monitors, background shells and the like that can still wake the session.
    pub(super) background: u64,
    /// Child tasks that have not reported back.
    pub(super) children: u64,
}

impl OwedWork {
    pub(super) fn from_lifecycle(lifecycle: &Value) -> Self {
        let waits = &lifecycle["waitingOn"];
        let mut background = waits["background"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|source| source["activeCount"].as_u64().unwrap_or(1).max(1))
            .fold(
                waits["backgroundOmitted"].as_u64().unwrap_or(0),
                u64::saturating_add,
            );
        let mut children = waits["children"].as_u64().unwrap_or(0);
        // The state counts also where the engine lists no waits. A wait for a person or a hold comes
        // before these two in the state, so the lists count under every state.
        match lifecycle["state"].as_str() {
            Some("waiting_background") => background = background.max(1),
            Some("waiting_children") => children = children.max(1),
            _ => {}
        }
        Self {
            seq: lifecycle["seq"].as_u64(),
            holds: background > 0
                || children > 0
                || lifecycle["state"] == "running"
                || lifecycle["restoring"] == true,
            background,
            children,
        }
    }
}

/// How the engine answered a get_state that [ask_state] sent.
#[derive(Debug, Clone, Copy)]
pub(super) struct StateReply {
    /// It answered, and did not refuse.
    pub(super) answered: bool,
    /// A turn may start.
    pub(super) idle: bool,
    /// [EngineState::busy].
    pub(super) busy: bool,
}

pub(super) enum AskError {
    Exited,
    Unsent(CallError),
}

impl Shared {
    /// Takes what the engine reported, unless a later state is known already.
    pub(super) fn record_owed(&mut self, owed: OwedWork) {
        let older = matches!((owed.seq, self.owed.seq), (Some(new), Some(known)) if new < known);
        if !older {
            self.owed = owed;
        }
    }
    /// Reads one answer the pump routes: what the session waits for is recorded, and the caller hears
    /// about its runs.
    pub(super) fn read_state(&mut self, record: &Value) -> StateReply {
        let state = EngineState(&record["data"]);
        let answered = record["success"] == true;
        if answered && let Some(owed) = state.owed() {
            self.record_owed(owed);
        }
        StateReply {
            answered,
            idle: answered && (self.wake.is_some() || (state.between_runs() && !self.unowned)),
            busy: answered && state.busy(),
        }
    }
    /// The background and child tasks that end with this process and would have woken the session.
    pub(super) fn waits(&self) -> (u64, u64) {
        let background = self.owed.background.max(self.background_items);
        (background, self.owed.children)
    }
}

/// Asks for the engine's state behind everything it has written so far: the pump answers in order.
pub(super) async fn ask_state(
    shared: &StateLock,
    client: &Client,
) -> Result<(String, oneshot::Receiver<StateReply>), AskError> {
    let id = client.next_id();
    let (reply, answer) = oneshot::channel();
    {
        let mut state = shared.lock().await;
        // Checked with the barrier inserted under the same lock: after Exited nothing is written to
        // the engine and there is nothing to wait for.
        if state.exited {
            return Err(AskError::Exited);
        }
        state.barriers.retain(|_, waiting| !waiting.is_closed());
        state.barriers.insert(id.clone(), reply);
    }
    let request = json!({"type":"get_state","id":id});
    if let Err(error) = client.conn.send(&request).await {
        shared.lock().await.barriers.remove(&id);
        return Err(AskError::Unsent(error));
    }
    Ok((id, answer))
}

/// [ask_state] within wait, everything included. None: no answer.
pub(super) async fn read_within(
    shared: &StateLock,
    client: &Client,
    wait: Duration,
) -> Option<StateReply> {
    let read = async {
        let (_, answer) = ask_state(shared, client).await.ok()?;
        answer.await.ok().filter(|reply| reply.answered)
    };
    tokio::time::timeout(wait, read).await.ok().flatten()
}

impl PiSession {
    /// Whether this process is still needed, as the engine says now: a change it did not announce, and
    /// quiescence, which it never announces, count too.
    pub(super) async fn needed_now(&self) -> bool {
        let answer = read_within(&self.shared, &self.client, IDLE_READ).await;
        if answer.is_some() {
            self.unanswered_reads.store(0, Ordering::SeqCst);
        } else if !self.is_exited()
            && self.unanswered_reads.fetch_add(1, Ordering::SeqCst) < u64::from(UNANSWERED_READS)
        {
            return true;
        }
        self.flags.needs_process()
    }
    /// What to tell the person when this process ends before the work it waited for did, once.
    pub(super) fn dropped_work(&self) -> Option<String> {
        let count = |n: &AtomicU64, one: &str| match n.load(Ordering::SeqCst) {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {one}s")),
        };
        let tasks: Vec<String> = [
            count(&self.flags.background, "background task"),
            count(&self.flags.children, "child task"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let them = match tasks.as_slice() {
            [] => return None,
            [one] if one.starts_with("1 ") => "it",
            _ => "them",
        };
        if self.told_dropped_work.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(format!(
            "{} stopped with {} still running. That work ended with it and will not wake this thread. Send a message to have the agent check on {them}.",
            self.profile.name(),
            tasks.join(" and "),
        ))
    }
}
