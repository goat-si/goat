//! Native background commands that outlive their run (a command the agent handed to one of its
//! own background tasks, e.g. Antigravity `run_command`).
//!
//! A run whose prompt answered `end_turn` stays open while such a command has not reported
//! ([Shared::arm_background_hold]). A message the person sends during that hold would wait behind
//! it for up to [BACKGROUND_COMMAND_HOLD]; instead the run ends at once with its reply
//! ([Shared::detach_post_reply_hold], called from `steer`), the host starts the message as the next
//! run, and the command keeps running in the agent. Its later report reaches the thread as a report
//! after the run always did: inside the next run, or as a continuation the host offers when no run
//! is open.
//!
//! A command still running when its run ended (detached, or one the agent named no task for, which
//! no report can match) is kept in [State::outliving_commands], so the host's idle reclaim
//! ([EngineSession::has_pending_background_work]) does not stop the agent process under it: until
//! its report arrives, or for at most `background_command_hold` after its run ended.

use std::time::Instant;

use super::*;

/// The most commands one session keeps after their runs (each also expires after the hold).
pub(super) const MAX_OUTLIVING_COMMANDS: usize = 256;

/// What a run that ends with its commands still running says about them.
pub(super) const DETACHED_COMMAND_NOTICE: &str = "A background command from this reply is still running. Its result will come to this thread when it finishes.";

/// The native background commands of a session still running after their runs ended, with when
/// each run ended. Bounded twice: an entry expires after the hold, and at most
/// [MAX_OUTLIVING_COMMANDS] are kept. Also counts entries dropped solely because their hold
/// expired without an end report, so planned idle reclaim never falsely claims zero interrupted
/// work if an unreported background command may still be running inside the agent process.
#[derive(Debug, Default)]
pub(super) struct OutlivingCommands {
    since: HashMap<String, Instant>,
    expired_count: u64,
}

impl OutlivingCommands {
    /// Keep `task`, whose run ended at `now`. Expired entries go first; when the store is still
    /// full, the oldest entry makes room, so a command that just outlived its run is never the
    /// one dropped. A task already kept keeps its first time.
    pub(super) fn keep(&mut self, task: &str, now: Instant, hold: Duration) {
        self.prune(now, hold);
        if self.since.contains_key(task) {
            return;
        }
        if self.since.len() >= MAX_OUTLIVING_COMMANDS
            && let Some(oldest) = self
                .since
                .iter()
                .min_by_key(|(_, since)| **since)
                .map(|(task, _)| task.clone())
        {
            self.since.remove(&oldest);
            self.expired_count = self.expired_count.saturating_add(1);
        }
        self.since.insert(task.to_owned(), now);
    }

    /// The agent reported `task` ended.
    pub(super) fn forget(&mut self, task: &str) {
        self.since.remove(task);
    }

    /// Whether a kept command may still run at `now`; expired ones are dropped first.
    pub(super) fn any_live(&mut self, now: Instant, hold: Duration) -> bool {
        self.prune(now, hold);
        !self.since.is_empty()
    }

    /// True if at least one tracked outliving command expired past its hold without reporting end.
    pub(super) fn had_expired(&self) -> bool {
        self.expired_count > 0
    }

    pub(super) fn is_empty(&self) -> bool {
        self.since.is_empty()
    }

    pub(super) fn live_ids(&self) -> Vec<String> {
        self.since.keys().cloned().collect()
    }

    /// The agent process ended: every command it ran ended with it.
    pub(super) fn clear(&mut self) {
        self.since.clear();
        self.expired_count = 0;
    }

    fn prune(&mut self, now: Instant, hold: Duration) {
        let before = self.since.len();
        self.since
            .retain(|_, since| now.saturating_duration_since(*since) < hold);
        self.expired_count = self
            .expired_count
            .saturating_add((before - self.since.len()) as u64);
    }
}

/// Keep the native background commands `turn` leaves running as it ends: the ones the agent
/// never reported, and on a detach also the ones whose tool item still runs.
pub(super) fn keep_outliving(
    kept: &mut OutlivingCommands,
    turn: &ActiveTurn,
    detached: bool,
    hold: Duration,
) {
    let now = Instant::now();
    let running_items = if detached {
        turn.projector.unended_background_tasks()
    } else {
        Vec::new()
    };
    for task in turn
        .background_command_tasks
        .iter()
        .chain(running_items.iter())
    {
        kept.keep(task, now, hold);
    }
}

impl Shared {
    /// A follow-up for `turn_id` arrived while its finished run waits only for native
    /// background commands to report: end the run now with its reply and keep the commands
    /// (module docs). False when the run is not in that state (the caller declines as before).
    pub(super) fn detach_post_reply_hold(self: &Arc<Self>, turn_id: &str) -> bool {
        let (prompt_seq, result) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(turn) = state.turn.as_ref() else {
                return false;
            };
            if turn.turn_id != turn_id
                || !detachable(
                    turn,
                    state.pending.is_empty(),
                    state.subagents.blocks_turn(turn_id),
                )
            {
                return false;
            }
            let Some(result) = turn.prompt_settled.clone() else {
                return false;
            };
            (turn.prompt_seq, result)
        };
        self.finalize_detached(turn_id, prompt_seq, result)
    }

    /// End a finished run held only for native background commands, which keep running.
    /// Returns false when the run is no longer in that state.
    pub(super) fn finalize_detached(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
    ) -> bool {
        self.finalize_checked(turn_id, prompt_seq, None, result, false, true)
    }

    /// One look of the hold of run `turn_id` / `prompt_seq` ([Shared::arm_background_hold]) at
    /// its running native subagents, which may work where the wire shows nothing (their own record
    /// grows): their child sessions are taken under the state lock, and their record lengths
    /// measured on the blocking pool with no lock held. None when that run is no longer held (the
    /// hold ends). The caller applies the lengths only to the same held run, under the lock.
    pub(super) async fn measure_held_run_children(
        &self,
        turn_id: &str,
        prompt_seq: u64,
    ) -> Option<Vec<(String, Option<u64>)>> {
        let children = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let turn = state.turn.as_ref()?;
            (turn.turn_id == turn_id
                && turn.prompt_seq == prompt_seq
                && turn.prompt_settled.is_some()
                && !turn.interrupted)
                .then(|| state.subagents.running_children(turn_id))?
        };
        if children.is_empty() {
            return Some(Vec::new());
        }
        let flavor = Arc::clone(&self.flavor);
        let lengths = tokio::task::spawn_blocking(move || {
            children
                .into_iter()
                .map(|child| {
                    let len = flavor.subagent_child_record_len(&child);
                    (child, len)
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        Some(lengths)
    }

    /// A root-session message that reports native background tasks ended (`Task id "<id>"
    /// finished`): those commands no longer keep the process, whether or not a run is open.
    pub(super) fn forget_reported_outliving(&self, update: &Value) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(
            kind,
            "user_message" | "user_message_chunk" | "agent_message" | "agent_message_chunk"
        ) {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.outliving_commands.is_empty() {
            return;
        }
        let Some(text) = user_message_text(update.get("content")) else {
            return;
        };
        for (task, _) in self.flavor.ended_background_command_tasks(&text) {
            state.outliving_commands.forget(&task);
        }
    }
}

/// The finished run is held only for native background commands: its prompt answered, it was
/// not stopped, nothing waits for the person (`nothing_pending`), a flavor that does not defer
/// for subagents holds it ([ActiveTurn::background_only_deferral]), and no subagent it started
/// still runs (`children_running`). Such a flavor's hold does not wait for subagents, but ending
/// the run would end them with it (a completed run completes its running subagents), so a run
/// with one still at work keeps its hold.
pub(super) fn detachable(turn: &ActiveTurn, nothing_pending: bool, children_running: bool) -> bool {
    turn.prompt_settled
        .as_ref()
        .is_some_and(|result| result.is_ok())
        && turn.background_only_deferral
        && !turn.interrupted
        && nothing_pending
        && !children_running
}
