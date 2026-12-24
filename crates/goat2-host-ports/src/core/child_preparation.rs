//! What a parent is told when its child's workspace preparation failed: the pure half of
//! goat2-host-core `core::child_preparation`, which sends it.

use goat2_contracts::{LogEvent, RunId, ThreadId, TurnItemBody};

/// What the parent of `child` is told once a failed preparation is in the child's log.
pub struct ParentNotice {
    pub parent: ThreadId,
    pub child: ThreadId,
    pub run_id: RunId,
    pub summary: String,
}

/// The notice for `events` (a finished preparation) when it failed and `child` has a parent.
pub fn notice(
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

pub fn failure_of(event: &LogEvent) -> Option<(RunId, String)> {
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

pub fn summary(error: &str, can_retry: bool) -> String {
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

pub fn wake_key(child: &ThreadId, run_id: &RunId) -> String {
    format!("child-preparation:{child}:{run_id}")
}
