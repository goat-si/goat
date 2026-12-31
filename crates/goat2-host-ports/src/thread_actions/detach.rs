//! #7242: cutting a thread off the thread that started it. Unlike a display move
//! ([super::display_parent]) this ends ownership: completion wakes, the parent's say over the
//! thread, and the parent's deletion guard.
use std::collections::HashSet;

use super::{Reason, Refusal, ThreadCard, ThreadChanged, ThreadId, refuse};
use crate::core::cross_thread::runtime_mode_exceeds;
use goat2_contracts::{
    ChildReported, ChildResultStatus, OriginClient, RuntimeMode, ThreadCursor, ThreadKind,
};

pub const CARRIES_LIMITS: &str = "This thread stays linked: the thread that started it belongs to a bot or runs with limited access, and those limits apply through the link.";

/// The change that detaches `card`, or why it cannot be detached. An archived thread can.
pub fn decide(
    card: &ThreadCard,
    running: bool,
    ceiling: Option<&RuntimeMode>,
) -> Result<ThreadChanged, Refusal> {
    let id = &card.id;
    if ceiling.is_some_and(|mode| runtime_mode_exceeds(mode, &card.engine.runtime_mode)) {
        return Err(Refusal::new(
            Reason::RuntimeModeEscalationDenied,
            "Thread exceeds the caller's runtime mode.",
        ));
    }
    if card.parent.is_none() && card.launched_by.is_none() {
        return Err(refuse(format!(
            "Thread {id} is already a top-level thread."
        )));
    }
    // The launch link is what limits a thread another machine started here (its history, memory and
    // push trust are read through it), so this machine never drops it.
    if (card.launched_by.as_ref()).is_some_and(|launch| launch.environment_id.is_some()) {
        return Err(refuse(format!(
            "Thread {id} was launched from another machine and stays linked to it. Its launcher can turn the completion wakes off with thread.unwatch."
        )));
    }
    // A worker owes its running task's result to its parent. A launched thread owes nothing.
    if card.parent.is_some() && running {
        return Err(refuse(format!(
            "Thread {id} is still running. Stop it before detaching."
        )));
    }
    Ok(ThreadChanged {
        parent: card.parent.is_some().then_some(None),
        launched_by: card.launched_by.is_some().then_some(None),
        kind: (card.kind == ThreadKind::Worker).then_some(ThreadKind::User),
        // A row placed under another thread by hand moves to the top level too.
        organized_parent_thread_id: matches!(card.organized_parent_thread_id, Some(Some(_)))
            .then_some(None),
        ..ThreadChanged::default()
    })
}

/// What the old parent's log says of a round it still counted as running when `card` was detached.
pub fn ended_round(card: &ThreadCard) -> ChildReported {
    ChildReported {
        child_thread_id: card.id.clone(),
        child_run_id: None,
        status: ChildResultStatus::Interrupted,
        summary: "The thread was detached before it finished.".into(),
        child_cursor: ThreadCursor {
            epoch: card.epoch.clone(),
            seq: card.applied_seq,
        },
    }
}

/// The local thread a card is linked to: its parent, else its launcher.
pub fn link_owner(card: &ThreadCard) -> Option<ThreadId> {
    let parent = card.parent.as_ref().map(|p| p.thread_id.clone());
    parent.or_else(|| {
        let launch = card.launched_by.as_ref()?;
        Some(ThreadId::new(launch.thread_id.as_str()))
    })
}

/// The client outside GOAT that started `thread`, or a thread it comes from. What its agent may do depends on it, so
/// a thread that loses its link takes it along.
pub fn outside_origin(
    thread: &ThreadId,
    card: impl Fn(&ThreadId) -> Option<ThreadCard>,
) -> Option<OriginClient> {
    let (mut pending, mut seen) = (vec![thread.clone()], HashSet::new());
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(card) = card(&id) else {
            continue;
        };
        if card.origin_client.is_some() {
            return card.origin_client;
        }
        pending.extend(linked(&card).map(ThreadId::new));
    }
    None
}

/// The threads a card names as its parent, launcher, fork source and side chat owner. Content moves
/// both ways over each: tasks and history down, results and merge-backs up.
pub fn linked(card: &ThreadCard) -> impl Iterator<Item = String> + use<> {
    [
        card.parent
            .as_ref()
            .map(|p| p.thread_id.as_str().to_owned()),
        card.launched_by
            .as_ref()
            .map(|l| l.thread_id.as_str().to_owned()),
        card.forked_from
            .as_ref()
            .map(|f| f.thread_id.as_str().to_owned()),
        card.side_chat_of.as_ref().map(|t| t.as_str().to_owned()),
    ]
    .into_iter()
    .flatten()
}
