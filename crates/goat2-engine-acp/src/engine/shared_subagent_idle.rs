//! The idle watch over agent-native subagents whose end never reaches the wire
//! ([AcpFlavor::subagent_idle_watch]; agy 1.5: a child reports with `send_message` and goes idle,
//! and `invoke_subagent` already answered when the child was dispatched).
//!
//! While the active turn has a running subagent with a known child session, one task per session
//! checks every `poll_interval` the children whose own wire activity was quiet for `quiet`, reads
//! their state off the async runtime ([AcpFlavor::subagent_child_idle]) and completes the idle
//! ones in the turn that started them. The parent's own output never delays a check, so a parent
//! that keeps working for an hour no longer leaves a finished child "Working".

use super::*;

impl Shared {
    /// Start the watch when the flavor has one, the active turn has a running subagent with a
    /// known child session, and no watch runs yet. Cheap; called after every session update.
    pub(super) fn ensure_subagent_idle_watch(self: &Arc<Self>) {
        let Some(policy) = self.subagent_idle_watch else {
            return;
        };
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let state = &mut *guard;
            if state.subagent_idle_watch {
                return;
            }
            let Some(turn) = state.turn.as_ref() else {
                return;
            };
            if state
                .subagents
                .idle_watch_due(&turn.turn_id, 0, i64::MAX)
                .is_none()
            {
                return;
            }
            state.subagent_idle_watch = true;
        }
        let shared = Arc::clone(self);
        tokio::spawn(async move { shared.run_subagent_idle_watch(policy).await });
    }

    async fn run_subagent_idle_watch(self: Arc<Self>, policy: SubagentIdleWatch) {
        let quiet_ms = i64::try_from(policy.quiet.as_millis()).unwrap_or(i64::MAX);
        loop {
            tokio::time::sleep(policy.poll_interval).await;
            let (turn_id, due) = {
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let state = &mut *guard;
                let due = state.turn.as_ref().and_then(|turn| {
                    state
                        .subagents
                        .idle_watch_due(&turn.turn_id, now_ms(), quiet_ms)
                        .map(|due| (turn.turn_id.clone(), due))
                });
                match due {
                    Some(due) => due,
                    None => {
                        // Cleared under the same lock [Self::ensure_subagent_idle_watch] reads, so
                        // a subagent started after this check starts a new watch.
                        state.subagent_idle_watch = false;
                        return;
                    }
                }
            };
            if due.is_empty() {
                continue;
            }
            let flavor = Arc::clone(&self.flavor);
            let redaction = Arc::clone(&self.tool_redaction);
            let parent = self.session_id();
            let idle = tokio::task::spawn_blocking(move || {
                due.into_iter()
                    .filter_map(|(child, seen_activity)| {
                        flavor
                            .subagent_child_idle(&parent, &child, &|text| {
                                redaction.replace_all(text)
                            })
                            .map(|idle| (child, seen_activity, idle))
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            if idle.is_empty() {
                continue;
            }
            let mut out = Vec::new();
            {
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let state = &mut *guard;
                let mut turn = state.turn.as_mut().map(|t| TurnRef {
                    turn_id: &t.turn_id,
                    projector: &mut t.projector,
                });
                let redaction = Arc::clone(&self.tool_redaction);
                // Applied only when the child is still the one read: same turn, no activity or
                // wake since it was picked (the read ran off the lock).
                for (child, seen_activity, idle) in idle {
                    state.subagents.child_idle(
                        self.flavor.as_ref(),
                        crate::subagents::IdleRead {
                            turn_id: &turn_id,
                            child: &child,
                            seen_activity,
                            final_response: idle.final_response,
                            step_offset: idle.step_offset,
                            stopped: idle.stopped,
                        },
                        &|text| redaction.replace_all(text),
                        &mut turn,
                        &mut out,
                    );
                }
            }
            if out.is_empty() {
                continue;
            }
            for event in out {
                emit(&self, event);
            }
            // A subagent that ended no longer holds the turn's settlement.
            self.rearm_deferred_finalize();
            self.rearm_idle_settlement();
            self.rearm_transcript_settlement();
        }
    }
}
