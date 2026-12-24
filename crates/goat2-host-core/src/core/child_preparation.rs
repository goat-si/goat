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
    ChildResultStatus, InputSource, LogEvent, ThreadCursor, ThreadId, WorktreePreparation,
};
pub(crate) use goat2_host_ports::core::child_preparation::notice;
use goat2_host_ports::core::child_preparation::{ParentNotice, failure_of, wake_key};
use tokio::sync::oneshot;

use super::actor::{Msg, NewInput};
use super::{ChildOutcome, Host};

/// Answers any `thread.wait` on the child and wakes the parent; the wake is the parent's
/// durable receipt (a waiter may be another thread, and restart settlement checks the key).
/// Called after the failure was appended, so the cursor covers it.
pub(crate) fn send(notice: ParentNotice, host: &Host) {
    let store = &host.inner.store;
    let outcome = ChildOutcome {
        child_thread_id: notice.child.clone(),
        child_run_id: Some(notice.run_id.clone()),
        status: ChildResultStatus::Failed,
        summary: notice.summary.clone(),
        cursor: ThreadCursor {
            epoch: store
                .thread_epoch(&notice.child)
                .unwrap_or_else(|| goat2_contracts::Epoch::new("")),
            seq: store.last_seq(&notice.child).unwrap_or(0),
        },
    };
    if host.has_live_waiter(&notice.child) {
        host.deliver_to_waiters(&outcome);
    }
    let title = store
        .card(&notice.child)
        .map(|c| c.title)
        .unwrap_or_default();
    let input = NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::Child {
            thread_id: notice.child.clone(),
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
            notice.child, notice.summary
        ),
        attachments: Vec::new(),
        mode: None,
        client_request_id: wake_key(&notice.child, &notice.run_id),
        model_override: None,
    };
    let (reply, _) = oneshot::channel();
    host.send(&notice.parent, Msg::Wake(input, reply));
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
        let notice = ParentNotice {
            parent: parent.clone(),
            child: child.clone(),
            run_id,
            summary,
        };
        send(notice, host);
    }
}
