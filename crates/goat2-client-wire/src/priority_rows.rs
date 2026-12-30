//! The rows of Priority on the phones, placed in one call for a list. The rules of one row are in [crate::priority].

use serde::Deserialize;

use crate::priority::{LaunchLift, ThreadPriorityRank, apply_launch_lift, own_rank};

/// What gives a row of the phone's list its place in Priority. Snoozed, pinned and archived rows are left out before.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PriorityRow {
    pub key: String,
    pub needs_person: bool,
    /// A `task.create` child of a thread on another machine.
    pub is_remote_task: bool,
    pub is_running: bool,
    /// Unread, woke or marked unread by the person.
    pub is_unread: bool,
    pub launch_lift: Option<LaunchLift>,
    pub is_settled: bool,
    /// Whether the row was settled when Priority last showed it. None when it did not show it, or let it go.
    pub held_settled: Option<bool>,
    pub prompted_at_ms: i64,
}

/// The rows that Priority shows, in its order, as places in `rows`. The app holds exactly these rows next time.
pub fn place_priority_rows(rows: &[PriorityRow]) -> Vec<(usize, ThreadPriorityRank)> {
    let mut places: Vec<(usize, ThreadPriorityRank)> = rows
        .iter()
        .enumerate()
        .filter_map(|(at, row)| {
            let own = own_rank(
                row.needs_person,
                row.is_remote_task,
                row.is_running,
                row.is_unread,
            );
            let is_held = row.held_settled == Some(row.is_settled);
            apply_launch_lift(own, row.launch_lift)
                .or(is_held.then_some(ThreadPriorityRank::Unread))
                .map(|rank| (at, rank))
        })
        .collect();
    places.sort_by(|(a, a_rank), (b, b_rank)| {
        let (a, b) = (&rows[*a], &rows[*b]);
        a_rank
            .cmp(b_rank)
            .then_with(|| b.prompted_at_ms.cmp(&a.prompted_at_ms))
            .then_with(|| a.key.cmp(&b.key))
    });
    places
}
