//! A delegated child whose workspace preparation failed tells its parent (P1-01.7, GOAT 1 #3636
//! and #3971). A failed preparation ends no run (nothing reached the engine,
//! `worktree::wiring::prepared_events`), so `actor::after_run` never reports it and the parent
//! waited for a run that does not start.
//!
//! The parent is woken (and any `thread.wait` on the child answered), but no `child.reported` is recorded: the
//! child still holds its task, waiting for Retry, so it stays one of the parent's running children.
//! A Retry that succeeds then reports its run through `after_run`, and a restart during that run
//! is settled like any other running child (`settle.rs`).

use goat2_contracts::{
    ChildResultStatus, InputSource, LogEvent, RunId, ThreadCursor, ThreadId, TurnItemBody,
    WorktreePreparation,
};
use tokio::sync::oneshot;

use super::actor::{Msg, NewInput};
use super::{ChildOutcome, Host};

/// What the parent of `child` is told once a failed preparation is in the child's log.
pub(crate) struct ParentNotice {
    parent: ThreadId,
    child: ThreadId,
    run_id: RunId,
    summary: String,
}

/// The notice for `events` (a finished preparation) when it failed and `child` has a parent.
pub(crate) fn notice(
    child: &ThreadId,
    parent: Option<&ThreadId>,
    events: &[LogEvent],
) -> Option<ParentNotice> {
    let parent = parent?;
    events
        .iter()
        .find_map(failure_of)
        .map(|(run_id, summary)| ParentNotice {
            parent: parent.clone(),
            child: child.clone(),
            run_id,
            summary,
        })
}

fn failure_of(event: &LogEvent) -> Option<(RunId, String)> {
    let LogEvent::ItemCompleted(completed) = event else {
        return None;
    };
    let TurnItemBody::WorkspacePreparation {
        error, can_retry, ..
    } = &completed.item.body
    else {
        return None;
    };
    Some((completed.run_id.clone(), summary(error, *can_retry)))
}

fn summary(error: &str, can_retry: bool) -> String {
    let text = if can_retry {
        format!(
            "Workspace preparation failed: {error}\nNothing was sent to the agent. Retry on the child thread prepares it again and runs the same task; its result is reported then."
        )
    } else {
        format!(
            "Workspace preparation failed: {error}\nNothing was sent to the agent, and this preparation cannot be retried."
        )
    };
    goat2_contracts::text::clamp_bytes(&text, goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES)
}

fn wake_key(child: &ThreadId, run_id: &RunId) -> String {
    format!("child-preparation:{child}:{run_id}")
}

impl ParentNotice {
    /// Answers any `thread.wait` on the child and wakes the parent; the wake is the parent's
    /// durable receipt (a waiter may be another thread, and restart settlement checks the key).
    /// Called after the failure was appended, so the cursor covers it.
    pub(crate) fn send(self, host: &Host) {
        let store = &host.inner.store;
        let outcome = ChildOutcome {
            child_thread_id: self.child.clone(),
            child_run_id: Some(self.run_id.clone()),
            status: ChildResultStatus::Failed,
            summary: self.summary.clone(),
            cursor: ThreadCursor {
                epoch: store
                    .thread_epoch(&self.child)
                    .unwrap_or_else(|| goat2_contracts::Epoch::new("")),
                seq: store.last_seq(&self.child).unwrap_or(0),
            },
        };
        if host.has_live_waiter(&self.child) {
            host.deliver_to_waiters(&outcome);
        }
        let title = store.card(&self.child).map(|c| c.title).unwrap_or_default();
        let input = NewInput {
            context_records: Vec::new(),
            caller_run: None,
            from: InputSource::Child {
                thread_id: self.child.clone(),
            },
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text: format!(
                "[child thread {} \"{title}\" workspace preparation failed]\n{}",
                self.child, self.summary
            ),
            attachments: Vec::new(),
            mode: None,
            client_request_id: wake_key(&self.child, &self.run_id),
            model_override: None,
        };
        let (reply, _) = oneshot::channel();
        host.send(&self.parent, Msg::Wake(input, reply));
    }
}

/// Restart settlement: a running child of `parent` whose preparation failed and waits for Retry
/// tells its parent again if the previous process stopped before the parent took the notice (or
/// the failure happened before this notice existed).
pub(crate) fn resend_if_missing(host: &Host, parent: &ThreadId, child: &ThreadId) {
    let store = &host.inner.store;
    if !store
        .card(child)
        .and_then(|c| c.workspace)
        .is_some_and(|w| w.preparation == Some(WorktreePreparation::Failed))
    {
        return;
    }
    let Some((run_id, summary)) = store
        .read_after(child, 0)
        .ok()
        .and_then(|lines| lines.iter().rev().find_map(|line| failure_of(&line.event)))
    else {
        return;
    };
    let key = wake_key(child, &run_id);
    let taken = store.read_after(parent, 0).is_ok_and(|lines| {
        lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id == key))
    });
    if !taken {
        ParentNotice {
            parent: parent.clone(),
            child: child.clone(),
            run_id,
            summary,
        }
        .send(host);
    }
}
