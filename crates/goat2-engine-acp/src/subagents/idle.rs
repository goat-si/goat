//! Idle-watch tracking, disk-descriptor binding, wake floors, and child record-length progress
//! for agent-native subagents whose completion never arrives on the ACP wire.

use super::*;

/// Bound on pre-turn child session ids kept to exclude stale descriptors from earlier turns.
const MAX_PREEXISTING_CHILDREN: usize = 512;

impl SubagentTracker {
    /// Record child session ids already present on disk before a new turn starts so an unbound
    /// subagent launched in the new turn (or after a session resume) never binds a stale
    /// descriptor from an earlier turn.
    pub fn record_preexisting_children(&mut self, children: HashSet<String>) {
        for child in children {
            if self.preexisting_children.len() >= MAX_PREEXISTING_CHILDREN {
                break;
            }
            self.preexisting_children
                .insert(child.trim().to_ascii_lowercase());
        }
    }

    /// All child session ids already known to belong to earlier turns or other subagents in this
    /// session (normalized lowercase).
    pub(super) fn excluded_children(&self) -> HashSet<String> {
        let mut excluded = self.preexisting_children.clone();
        for subagent in &self.subagents {
            if let Some(child) = &subagent.child_session_id {
                excluded.insert(child.to_ascii_lowercase());
            }
        }
        for (_, child) in &self.finished_children {
            excluded.insert(child.to_ascii_lowercase());
        }
        excluded
    }

    /// Bind a child session id discovered off-lock from disk descriptors to an unbound running
    /// subagent of `turn_id`. Revalidates ownership and exclusivity under the lock, replays any
    /// buffered child frames, and applies any `send_message` wake that raced ahead of discovery.
    pub fn bind_discovered_child(
        &mut self,
        flavor: &dyn AcpFlavor,
        turn_id: &str,
        native_task_id: &str,
        child_session_id: &str,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) -> bool {
        let normalized = child_session_id.trim().to_ascii_lowercase();
        if normalized.is_empty() || self.excluded_children().contains(&normalized) {
            return false;
        }
        let Some(index) = self.subagents.iter().position(|s| {
            s.native_task_id == native_task_id
                && s.owner_turn_id == turn_id
                && !s.quiet
                && blocks_settlement(s.status.clone())
                && s.child_session_id.is_none()
        }) else {
            return false;
        };
        let outcome = self.bind(index, &normalized, flavor);
        self.show_images(index, turn, out);
        if outcome.had_progress {
            self.emit_live(index, turn, out);
        }
        if let Some((status, result)) = outcome.stashed_state {
            self.child_state(flavor, &normalized, status, result, turn, out);
        }
        true
    }

    /// A message to a child (agy `send_message` from the parent or a peer) wakes it. Its quiet
    /// window starts again, its earlier report no longer stands for what it does next, and an idle
    /// answer counts only from a record line written after the message (review round 2: agy may
    /// take longer than the quiet window to start the new work, and the record's old `DONE` must
    /// not complete a child that is working again).
    ///
    /// A child the idle watch already completed in its still-running turn reopens, as a Codex
    /// child turn reopens its subagent (v1 `reopen`): running again with its old result cleared,
    /// so its card does not say Completed while it works (final review P1).
    ///
    /// If the recipient is not bound to any active subagent yet (for instance, `send_message`
    /// arrives before disk discovery binds `child_session_id`), its wake floor is stashed in
    /// `pending_wakes` and applied immediately upon discovery.
    pub(super) fn note_woken(
        &mut self,
        flavor: &dyn AcpFlavor,
        recipients: &[String],
        turn: &Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        if recipients.is_empty() {
            return;
        }
        let now = now_ms();
        let active = turn.as_ref().map(|t| t.turn_id);
        let mut reopened = Vec::new();
        let mut matched_recipients: HashSet<String> = HashSet::new();
        for (index, subagent) in self.subagents.iter_mut().enumerate() {
            let Some(child) = subagent.child_session_id.as_deref() else {
                continue;
            };
            if !recipients.iter().any(|r| r.eq_ignore_ascii_case(child)) {
                continue;
            }
            matched_recipients.insert(child.to_ascii_lowercase());
            subagent.last_ms = subagent.last_ms.max(now);
            subagent.activity += 1;
            subagent.report = None;
            subagent.stop_requested = false;
            subagent.idle_floor = Some(flavor.subagent_child_record_len(child).unwrap_or(u64::MAX));
            if subagent.status == TurnItemStatus::Completed
                && !subagent.quiet
                && active == Some(subagent.owner_turn_id.as_str())
            {
                subagent.status = TurnItemStatus::Running;
                subagent.written = None;
                subagent.result = None;
                subagent.messages.clear();
                subagent.assistant_text.clear();
                subagent.live_progress = None;
                subagent.last_live = None;
                reopened.push(index);
            }
        }
        let has_unbound = self.subagents.iter().any(|s| {
            !s.quiet && blocks_settlement(s.status.clone()) && s.child_session_id.is_none()
        });
        if has_unbound {
            for recipient in recipients {
                let normalized = recipient.trim().to_ascii_lowercase();
                if normalized.is_empty()
                    || matched_recipients.contains(&normalized)
                    || normalized.eq_ignore_ascii_case(&self.session_id)
                {
                    continue;
                }
                if self.pending_wakes.contains_key(&normalized)
                    || self.pending_wakes.len() < MAX_PENDING_CHILDREN
                {
                    let floor = flavor
                        .subagent_child_record_len(&normalized)
                        .unwrap_or(u64::MAX);
                    self.pending_wakes.insert(normalized, (now, floor));
                }
            }
        }
        for index in reopened {
            self.publish(index, turn, out);
        }
    }

    /// A dispatched batch stays live even while some workers have no inbox on disk yet.
    pub(crate) fn batch_blocks_turn(&self, turn_id: &str) -> bool {
        self.subagents.iter().any(|s| {
            s.owner_turn_id == turn_id && s.batch.is_some() && blocks_settlement(s.status.clone())
        })
    }

    /// A subagent started on its own still works in a session the watch can read.
    pub(crate) fn bound_child_blocks_turn(&self, turn_id: &str) -> bool {
        self.subagents.iter().any(|s| {
            s.owner_turn_id == turn_id
                && s.batch.is_none()
                && s.child_session_id.is_some()
                && !s.quiet
                && blocks_settlement(s.status.clone())
        })
    }

    /// The bound and unbound running subagents of `turn_id` that an idle watch
    /// ([crate::flavor::SubagentIdleWatch]) should check now.
    ///
    /// Returns `None` only when `turn_id` has no running subagents to watch (neither bound nor
    /// unbound with a non-empty role title), allowing the watch task to stop cleanly.
    pub fn idle_watch_due(
        &self,
        turn_id: &str,
        now_ms: i64,
        quiet_ms: i64,
    ) -> Option<IdleWatchDue> {
        let mut watched = false;
        let mut bound = Vec::new();
        let mut unbound = Vec::new();
        for s in self.subagents.iter().filter(|s| {
            s.owner_turn_id == turn_id && !s.quiet && blocks_settlement(s.status.clone())
        }) {
            let quiet_ready = now_ms.saturating_sub(s.last_ms) >= quiet_ms;
            if let Some(child) = s.child_session_id.as_ref() {
                watched = true;
                if quiet_ready {
                    bound.push((child.clone(), s.activity));
                }
            } else if let Some(role) = s.title.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                watched = true;
                unbound.push(crate::flavor::UnboundSubagent {
                    batch: s.batch.clone(),
                    native_task_id: s.native_task_id.clone(),
                    role: role.to_owned(),
                    prompt: s.prompt.clone(),
                    seen_activity: s.activity,
                    quiet_ready,
                });
            }
        }
        if !watched {
            return None;
        }
        let excluded_children = if unbound.is_empty() {
            HashSet::new()
        } else {
            self.excluded_children()
        };
        Some(IdleWatchDue {
            bound,
            unbound,
            excluded_children,
        })
    }

    /// The child's own record shows it idle (agy 1.5 leaves a finished subagent alive and idle and
    /// never says so on the wire): its running subagent completes, with the child's report to its
    /// caller as the result, else the record's last answer. `scrub` takes the session's own
    /// secrets out of the report (the record's answer comes scrubbed).
    ///
    /// The record was read off the lock ([IdleRead]); a read taken before the child's latest
    /// activity, or for another turn, no longer counts (review P1).
    ///
    /// A child whose record says its parent stopped it ends as stopped (`Cancelled`), with its
    /// report to its caller if it sent one: it never wakes again, so a read taken before its
    /// latest activity still holds, and its own transcript (which may end in a line cut off by
    /// the stop) gives no answer and no error.
    pub fn child_idle(
        &mut self,
        flavor: &dyn AcpFlavor,
        read: IdleRead<'_>,
        scrub: &dyn Fn(&str) -> String,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let IdleRead {
            turn_id,
            child,
            seen_activity,
            final_response,
            model,
            step_offset,
            stopped,
            permanent_stop,
        } = read;
        let Some(index) = self.by_child(child) else {
            return;
        };
        let subagent = &self.subagents[index];
        if subagent.quiet
            || !blocks_settlement(subagent.status.clone())
            || subagent.owner_turn_id != turn_id
            || (!permanent_stop
                && (subagent.activity != seen_activity
                    || subagent.idle_floor.is_some_and(|floor| step_offset < floor)))
        {
            return;
        }
        // Redacted whole, then cut: a secret across the cut would keep its prefix (final review P1).
        let result = subagent
            .report
            .as_deref()
            .map(|report| {
                cut_text(
                    &scrub(&goat2_secret_redaction::redact_text(report)),
                    REPORT_MAX_UTF16,
                )
                .0
            })
            .or(final_response);
        let update = SubagentUpdate {
            native_task_id: subagent.native_task_id.clone(),
            child_session_id: Some(child.to_owned()),
            prompt: subagent.prompt.clone(),
            title: subagent.title.clone(),
            model: subagent
                .model
                .as_deref()
                .and_then(|m| clean_live_name(m, 200, scrub))
                .or(model),
            status: if stopped || subagent.stop_requested {
                TurnItemStatus::Cancelled
            } else {
                TurnItemStatus::Completed
            },
            result,
        };
        self.apply(flavor, update, turn, out);
    }

    /// The child sessions of `turn_id`'s running subagents, whose records a look measures
    /// ([Self::note_child_record_lengths]).
    pub fn running_children(&self, turn_id: &str) -> Vec<String> {
        self.subagents
            .iter()
            .filter(|s| {
                s.owner_turn_id == turn_id && !s.quiet && blocks_settlement(s.status.clone())
            })
            .filter_map(|s| s.child_session_id.clone())
            .collect()
    }

    /// Record lengths measured off the lock ([AcpFlavor::subagent_child_record_len]) for
    /// `turn_id`'s children: true when the record of a child still running in that turn grew
    /// since its previous measure, so it works even where the wire shows nothing. The first
    /// measure of a child only sets its baseline; a length that could not be told, or one for a
    /// child that finished or belongs to another turn by now, is ignored.
    pub fn note_child_record_lengths(
        &mut self,
        turn_id: &str,
        lengths: &[(String, Option<u64>)],
    ) -> bool {
        let mut grew = false;
        for (child, len) in lengths {
            let Some(len) = *len else {
                continue;
            };
            let Some(subagent) = self.subagents.iter_mut().find(|s| {
                s.child_session_id.as_deref() == Some(child.as_str())
                    && s.owner_turn_id == turn_id
                    && !s.quiet
                    && blocks_settlement(s.status.clone())
            }) else {
                continue;
            };
            grew |= subagent.record_len_seen.is_some_and(|seen| len > seen);
            subagent.record_len_seen = Some(len);
        }
        grew
    }
}
