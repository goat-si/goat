//! What `delete_finished_threads` (#7237) may touch: the threads below one, children first, and why one
//! stays. No I/O; the host feeds it cards and what only it knows.

use std::collections::{BTreeMap, HashMap, HashSet};

use goat2_contracts::{ThreadCard, ThreadCleanupReason as Why, ThreadId, ThreadKind, ThreadStatus};

/// One thread below the named one.
#[derive(Debug, Clone)]
pub struct Below {
    pub card: ThreadCard,
    pub parent: ThreadId,
    /// A person moved it to another place in the sidebar. What it owns stays with it.
    pub moved_elsewhere: bool,
}

/// A delete that only runs while the thread is idle ([crate::thread_rules]: a person's or an agent's).
#[derive(Debug, Clone, Copy, Default)]
pub struct IdleDelete {
    /// Refused when the thread's log has moved past this line since the caller looked at it.
    pub at_seq: Option<u64>,
}

/// What the card does not say about a thread.
#[derive(Debug, Clone, Copy, Default)]
pub struct Live {
    /// A run is going or starting, or input waits for one.
    pub busy: bool,
    pub subagents: bool,
    pub background_processes: bool,
    pub queue_held: bool,
}

/// The local thread that owns `card`: its worker parent, else its launcher.
fn owner(card: &ThreadCard) -> Option<ThreadId> {
    if let Some(parent) = &card.parent {
        return Some(parent.thread_id.clone());
    }
    let launch = card.launched_by.as_ref()?;
    launch
        .environment_id
        .is_none()
        .then(|| ThreadId::from(launch.thread_id.as_str()))
}

/// Everything below `root`, children before their parents, oldest first. `launched` names the launcher of a
/// thread whose card does not (launches recorded by the host alone).
#[must_use]
pub fn below(
    root: &ThreadId,
    cards: Vec<ThreadCard>,
    launched: impl Fn(&ThreadCard) -> Option<ThreadId>,
) -> Vec<Below> {
    let mut children: HashMap<ThreadId, Vec<ThreadCard>> = HashMap::new();
    for card in cards {
        // Threads of other machines are listed and deleted there.
        if card.machine.is_some() || &card.id == root {
            continue;
        }
        if let Some(owner) = owner(&card).or_else(|| launched(&card)) {
            children.entry(owner).or_default().push(card);
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::from([root.clone()]);
    // Parents first and newest first, then reversed: no recursion, however deep the tree is.
    let mut open = vec![root.clone()];
    while let Some(parent) = open.pop() {
        let mut own = children.remove(&parent).unwrap_or_default();
        own.sort_by_key(|card| {
            let at = card.created_at.as_ref().map(|at| at.0.clone());
            std::cmp::Reverse((at, card.id.clone()))
        });
        for card in own {
            if !seen.insert(card.id.clone()) {
                continue;
            }
            let moved_elsewhere = card.parent.is_none()
                && card
                    .organized_parent_thread_id
                    .as_ref()
                    .is_some_and(|shown| shown.as_ref() != Some(&parent));
            if !moved_elsewhere {
                open.push(card.id.clone());
            }
            out.push(Below {
                card,
                parent: parent.clone(),
                moved_elsewhere,
            });
        }
    }
    out.reverse();
    out
}

/// Why this thread stays whatever is below it, or None.
#[must_use]
pub fn keep_reason(thread: &Below, live: Live) -> Option<Why> {
    let card = &thread.card;
    let why = if thread.moved_elsewhere {
        Why::MovedElsewhere
    } else if card.kind == ThreadKind::Bot {
        Why::Bot
    } else if card.open_asks > 0
        || card.open_resends.unwrap_or(0) > 0
        || card.status == ThreadStatus::NeedsYou
    {
        Why::NeedsYou
    } else if card.active_run_id.is_some() || card.status == ThreadStatus::Running {
        Why::Running
    } else if live.queue_held || card.status == ThreadStatus::Queued {
        Why::Queued
    } else if live.busy || !matches!(card.status, ThreadStatus::Idle | ThreadStatus::Failed) {
        Why::Running
    } else if live.subagents || live.background_processes {
        Why::BackgroundWork
    } else if card.pinned_at.is_some() {
        Why::Pinned
    } else if card.latest_run_completed_at.is_none() {
        Why::NeverFinished
    } else {
        return None;
    };
    Some(why)
}

/// Adds [Why::HasKeptChild] to every thread with a kept one below it. `rows` is in [below]'s order.
pub fn keep_ancestors(rows: &[Below], kept: &mut BTreeMap<ThreadId, Why>) {
    for row in rows {
        if kept.contains_key(&row.card.id) {
            kept.entry(row.parent.clone()).or_insert(Why::HasKeptChild);
        }
    }
}

#[cfg(test)]
#[path = "cleanup_tests.rs"]
mod tests;
