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
    /// The child session of a subagent the wire named none for, from the agent's own records.
    pub(super) async fn unbound_child(&self, item_id: &str) -> Option<String> {
        let parent = self.session_id.get().cloned()?;
        let (native_id, siblings, excluded) =
            self.state().subagents.unbound_lookup_for_item(item_id)?;
        let flavor = Arc::clone(&self.flavor);
        tokio::task::spawn_blocking(move || {
            flavor
                .resolve_subagent_children(&parent, &siblings, &excluded)
                .into_iter()
                .find(|(native, _)| *native == native_id)
                .map(|(_, child)| child)
        })
        .await
        .ok()
        .flatten()
    }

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
            if due.bound.is_empty() && due.unbound.is_empty() {
                continue;
            }
            let flavor = Arc::clone(&self.flavor);
            let redaction = Arc::clone(&self.tool_redaction);
            let parent = self.session_id();
            let (discovered, discovered_idle, bound_idle) =
                tokio::task::spawn_blocking(move || {
                    let scrub = |text: &str| redaction.replace_all(text);
                    let mut discovered_idle = Vec::new();
                    let mut bound_idle = Vec::new();
                    let discovered = if due.unbound.is_empty() {
                        Vec::new()
                    } else {
                        flavor.resolve_subagent_children(
                            &parent,
                            &due.unbound,
                            &due.excluded_children,
                        )
                    };
                    for (native_task_id, child) in &discovered {
                        if let Some(req) = due
                            .unbound
                            .iter()
                            .find(|u| u.native_task_id == *native_task_id)
                            && req.quiet_ready
                            && let Some(read) = flavor.subagent_child_idle(&parent, child, &scrub)
                        {
                            discovered_idle.push((
                                native_task_id.clone(),
                                child.clone(),
                                req.seen_activity,
                                read,
                            ));
                        }
                    }
                    for (child, seen_activity) in due.bound {
                        if let Some(read) = flavor.subagent_child_idle(&parent, &child, &scrub) {
                            bound_idle.push((child, seen_activity, read));
                        }
                    }
                    (discovered, discovered_idle, bound_idle)
                })
                .await
                .unwrap_or_default();
            if discovered.is_empty() && discovered_idle.is_empty() && bound_idle.is_empty() {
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
                let mut accepted_binds = std::collections::HashSet::new();
                for (native_task_id, child) in discovered {
                    if state.subagents.bind_discovered_child(
                        self.flavor.as_ref(),
                        &turn_id,
                        &native_task_id,
                        &child,
                        &mut turn,
                        &mut out,
                    ) {
                        accepted_binds.insert((native_task_id, child));
                    }
                }
                // Apply discovered idle reads only for `(native_task_id, child)` pairs that this
                // tick actually bound (never onto another subagent if binding was rejected).
                for (native_task_id, child, seen_activity, idle) in discovered_idle {
                    if !accepted_binds.contains(&(native_task_id, child.clone())) {
                        continue;
                    }
                    state.subagents.child_idle(
                        self.flavor.as_ref(),
                        crate::subagents::IdleRead {
                            turn_id: &turn_id,
                            child: &child,
                            seen_activity,
                            final_response: idle.final_response,
                            model: idle.model,
                            step_offset: idle.step_offset,
                            stopped: idle.stopped,
                            permanent_stop: idle.permanent_stop,
                        },
                        &|text| redaction.replace_all(text),
                        &mut turn,
                        &mut out,
                    );
                }
                // Applied only when the child is still the one read: same turn, no activity or
                // wake since it was picked (the read ran off the lock).
                for (child, seen_activity, idle) in bound_idle {
                    state.subagents.child_idle(
                        self.flavor.as_ref(),
                        crate::subagents::IdleRead {
                            turn_id: &turn_id,
                            child: &child,
                            seen_activity,
                            final_response: idle.final_response,
                            model: idle.model,
                            step_offset: idle.step_offset,
                            stopped: idle.stopped,
                            permanent_stop: idle.permanent_stop,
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
