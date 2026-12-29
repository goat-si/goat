//! Actor methods: End-of-turn settlement, child reporting, and wait-child cancellation.

use super::*;

impl Actor {
    /// A run ended while an end-of-turn settle is armed (v1 ThreadSettlementAfterRun.ts
    /// `make` :115-135 for the asked run, `settleAfterRun` :66-73 for its follow-ups).
    pub(in crate::core::actor) fn settle_after_run_ended(
        &mut self,
        run_id: &RunId,
        outcome: &RunOutcome,
        steers: &RunSteers,
    ) {
        let Some(armed) = &mut self.settle_after else {
            return;
        };
        let keep = if Instant::now() > armed.deadline {
            false
        } else if armed.run_id == *run_id {
            // Only a completed run settles, and not when a steer joined it after the request or
            // the engine read an earlier one after it.
            armed.run_done = true;
            *outcome == RunOutcome::Completed
                && steers.accepted <= armed.steers
                && !steers.read.iter().any(|r| armed.unread.contains(r))
        } else {
            // An automatic follow-up that did not complete leaves the thread active.
            !armed.run_done || *outcome == RunOutcome::Completed
        };
        if !keep {
            self.settle_after = None;
        }
    }

    /// Settle now if an armed end-of-turn settle's run is done and nothing but held automatic
    /// wakes is left (v1 ThreadSettlementAfterRun.ts:37-93). Automatic wakes still to run make
    /// it wait for their runs; a queued message of a person or a parent leaves the thread
    /// active.
    pub(in crate::core::actor) async fn try_settle_after(&mut self) {
        if !self.settle_after.as_ref().is_some_and(|s| s.run_done) {
            return;
        }
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        let continuations: Vec<InputId> =
            self.continuations.iter().map(|(i, _)| i.clone()).collect();
        let pending = self.pending();
        if pending
            .iter()
            .any(|q| !crate::thread_actions::rules::is_automatic(q, &continuations))
        {
            self.settle_after = None;
            return;
        }
        if !pending.is_empty() && !self.held {
            return;
        }
        let armed = self.settle_after.take();
        let op = crate::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        };
        if let Err(refusal) = self.organize(op).await {
            // v1 keeps waiting after a refused settle (:86-92 answer false, so the stream waits
            // for the next run update): it is tried again at the next run end.
            tracing::debug!(thread = %self.id, reason = %refusal.message, "end-of-turn settle refused; kept");
            self.settle_after = armed;
        }
    }

    /// After a run of a worker: report to the parent (waiters first, then the parent's log).
    pub(in crate::core::actor) async fn after_run(
        &mut self,
        run_id: Option<RunId>,
        mut status: ChildResultStatus,
        reason: Option<&str>,
    ) {
        self.untold_end = None;
        let mut last_answer = String::new();
        let mut report = None;
        self.host.runtime_update(&self.id, |rt| {
            report = rt.report.take();
            last_answer = std::mem::take(&mut rt.last_answer);
            rt.notified.clear();
        });
        if let Some(saved) = self.fold().and_then(|f| f.report)
            && run_id.as_ref() == Some(&saved.run_id)
        {
            use goat2_contracts::ThreadReportOutcome as SavedOutcome;
            report = match saved.outcome {
                SavedOutcome::Succeeded => Some((ReportOutcome::Succeeded, saved.summary)),
                SavedOutcome::Failed => Some((ReportOutcome::Failed, saved.summary)),
                SavedOutcome::Blocked => Some((ReportOutcome::Blocked, saved.summary)),
                SavedOutcome::Cancelled => Some((ReportOutcome::Cancelled, saved.summary)),
                SavedOutcome::Unknown(_) => None,
            };
        }
        let parent = self.parent.clone();
        if parent.is_none() && !self.host.has_live_waiter(&self.id) {
            if let Some(run_id) = run_id.as_ref() {
                self.host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .record_local_run_wait_delivered(&self.id, run_id, false);
            }
            return;
        }
        let mut summary = last_answer;
        if let Some((outcome, text)) = report {
            summary = match outcome {
                ReportOutcome::Succeeded | ReportOutcome::Failed => text,
                ReportOutcome::Blocked => format!("blocked: {text}"),
                ReportOutcome::Cancelled => format!("cancelled: {text}"),
            };
            status = match outcome {
                ReportOutcome::Succeeded => ChildResultStatus::Completed,
                ReportOutcome::Failed | ReportOutcome::Blocked => ChildResultStatus::Failed,
                ReportOutcome::Cancelled => ChildResultStatus::Interrupted,
            };
        } else if let Some(reason) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            if summary.is_empty() {
                summary = reason.to_owned();
            } else if matches!(
                status,
                ChildResultStatus::Failed | ChildResultStatus::KnownUnknown
            ) && !summary.contains(reason)
            {
                summary = format!("{summary}\n\n{reason}");
            }
        }
        let store = &self.host.inner.store;
        let cursor = ThreadCursor {
            epoch: store
                .thread_epoch(&self.id)
                .unwrap_or_else(|| goat2_contracts::Epoch::new("")),
            seq: store.last_seq(&self.id).unwrap_or(0),
        };
        let outcome = ChildOutcome {
            child_thread_id: self.id.clone(),
            child_run_id: run_id,
            status,
            summary: clamp_bytes(&summary, CHILD_SUMMARY_MAX_BYTES),
            cursor,
        };
        if let Some(parent) = parent {
            // The parent records the result first, then releases waiters (child_result).
            self.host.send(
                &parent,
                Msg::ChildResult {
                    outcome,
                    only_if_running: false,
                },
            );
        } else {
            // Launched top-level thread (`parent: None`): wake live `thread.wait` callers directly
            // and record whether a waiter received the outcome so the local completion watcher does
            // not emit a duplicate wake input (owner rule 2026-11-28).
            let delivered = self.host.deliver_to_waiters(&outcome);
            if let Some(run_id) = outcome.child_run_id.as_ref() {
                self.host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .record_local_run_wait_delivered(&self.id, run_id, delivered);
            }
        }
    }

    /// Parent side: record `child.reported` first, then wake with an input (PRD runtime.md).
    #[inline(never)]
    pub(in crate::core::actor) fn child_result(
        &mut self,
        outcome: ChildOutcome,
        only_if_running: bool,
    ) -> BoxFuture<'_, ()> {
        Box::pin(self.child_result_inner(outcome, only_if_running))
    }

    pub(in crate::core::actor) async fn child_result_inner(
        &mut self,
        mut outcome: ChildOutcome,
        only_if_running: bool,
    ) {
        if only_if_running
            && !self
                .fold()
                .is_some_and(|f| f.running_child_ids.contains(&outcome.child_thread_id))
        {
            return;
        }
        self.strip_purged_child(&mut outcome);
        let child = self.host.inner.store.card(&outcome.child_thread_id);
        // A child detached since it finished (#7242) wakes its old parent no more.
        let ours = (child.as_ref())
            .is_none_or(|c| (c.parent.as_ref()).is_some_and(|p| p.thread_id == self.id));
        let as_sent = outcome.clone();
        let admitted = self.host.admit_child_outcome(&self.id, &mut outcome);
        // A channel conversation (a Slack thread) wakes the model only for an escalation.
        let wakes = goat2_contracts::child_result_wakes_parent(
            &outcome.child_thread_id,
            child.as_ref().and_then(|c| c.parent.as_ref()),
            &outcome.status,
        );
        // P0-01: a routine result goes to the parent's board, if it takes it (fenced: on recovery).
        let wakes = ours
            && (self.is_fenced()
                || !super::board_wake::route_child(&self.host, &self.id, &outcome, false).await)
            && wakes;
        let title = child_title(child.filter(|_| admitted));
        let reported = ChildReported {
            child_thread_id: outcome.child_thread_id.clone(),
            child_run_id: outcome.child_run_id.clone(),
            status: outcome.status.clone(),
            summary: outcome.summary.clone(),
            child_cursor: outcome.cursor.clone(),
        };
        // A wait still blocked on this child gets the result in its tool call, so no extra wake
        // input (owner 2026-11-28). Record first, then release the waiter.
        let pre = if self
            .host
            .has_live_child_waiter(&outcome.child_thread_id, &self.id)
        {
            let recorded = self
                .append_async(vec![LogEvent::ChildReported(reported.clone())])
                .await
                .is_some();
            if recorded && self.host.deliver_to_parent_waiters(&outcome, &self.id) {
                return;
            }
            // The waiter went away in between: the result wakes as it would have without a wait.
            if !wakes {
                if !recorded {
                    let _ = self
                        .append_async(vec![LogEvent::ChildReported(reported)])
                        .await;
                }
                return;
            }
            Vec::new()
        } else {
            // Other callers can wait on it too. What each may read is checked where its result leaves.
            self.host.deliver_to_waiters(&as_sent);
            let suppressed_wait = self
                .stopped_wait_children
                .remove(&outcome.child_thread_id)
                .is_some_and(|expected_run| {
                    (expected_run.is_none() || expected_run == outcome.child_run_id)
                        && outcome.status == ChildResultStatus::Interrupted
                });
            if suppressed_wait || !wakes {
                let _ = self
                    .append_async(vec![LogEvent::ChildReported(reported)])
                    .await;
                return;
            }
            vec![LogEvent::ChildReported(reported)]
        };
        let _ = self
            .accept_with_ceiling(
                self.host.child_wake(&self.id, &outcome, &title, admitted),
                pre,
                false,
                None,
                Some((&outcome, &title)),
                None,
            )
            .await;
    }

    // ------------------------------------------------------------------ stop / requests / queue

    pub(in crate::core::actor) fn stop_wait_children(&mut self, run_id: &RunId) {
        self.stop_wait_children_with_hold(run_id, false);
    }

    pub(in crate::core::actor) fn stop_wait_children_with_hold(
        &mut self,
        run_id: &RunId,
        hold: bool,
    ) -> Vec<ThreadId> {
        let mut children = self.host.wait_mode_children(run_id);
        // Waits a person's follow-up promoted to the background are still this run's work: Stop
        // them too while they still run, and record their interrupted report without a wake, as
        // a cancelled wait's. One that already finished reported normally and is left alone.
        for child in self.host.take_promoted_waits(run_id) {
            let Some(rt) = self.host.runtime_of(&child).filter(|rt| rt.busy) else {
                continue;
            };
            if !children.contains(&child) {
                let active_run = rt.active_run;
                self.stopped_wait_children.insert(child.clone(), active_run);
                children.push(child);
            }
        }
        for child in &children {
            if self.host.has_live_waiter(child) {
                let active_run = self.host.runtime_of(child).and_then(|rt| rt.active_run);
                self.stopped_wait_children.insert(child.clone(), active_run);
            }
            let msg = if hold {
                Msg::StopCascade { hold: true }
            } else {
                Msg::Stop {
                    hold: false,
                    fence: None,
                    reply: None,
                }
            };
            self.host.send(child, msg);
        }
        self.host.drop_waiters_of(run_id);
        self.host.forget_wait_mode_children(run_id, &children);
        children
    }
}
