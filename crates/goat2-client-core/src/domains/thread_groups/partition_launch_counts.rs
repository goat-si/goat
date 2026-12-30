//! PR #6838 `launch_pages/1` & `launch_pages/2` count deduplication, rollup lifts,
//! launcher group summaries, folded-unseen collection, and external-job row elision.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use super::partition_launch_fold::is_thread_unread;
use super::partition_models::{
    LaunchPageMetadata, LauncherCountRollup, PartitionJobPlacement, PartitionThreadInput,
    PartitionThreadStatus, ResolvedLauncherChildCounts,
};
use super::summary::GroupCounts;
use crate::composer_subagent::{LaunchChildState, LaunchLift, LaunchUnfoldedSummary};

/// Walks `parent_by_child_id` from `thread_id` upward (nearest first, cycle-safe).
pub fn ancestor_ids(
    thread_id: Option<&str>,
    parent_by_child_id: &BTreeMap<String, String>,
) -> Vec<String> {
    let Some(start) = thread_id else {
        return Vec::new();
    };
    let mut ancestors = Vec::new();
    let mut visited = HashSet::from([start.to_owned()]);
    let mut current = parent_by_child_id.get(start);
    while let Some(parent) = current {
        if !visited.insert(parent.clone()) {
            break;
        }
        ancestors.push(parent.clone());
        current = parent_by_child_id.get(parent);
    }
    ancestors
}

/// Collects all folded unseen descendant IDs under `parent_id` (BFS, nearest first).
pub fn collect_folded_unseen_ids(
    parent_id: &str,
    children_by_parent_id: &BTreeMap<String, Vec<String>>,
    unseen_child_ids: &BTreeSet<String>,
) -> Vec<String> {
    let mut found = Vec::new();
    let mut visited = HashSet::from([parent_id]);
    let mut queue = VecDeque::from([parent_id]);
    while let Some(current) = queue.pop_front() {
        if let Some(kids) = children_by_parent_id.get(current) {
            for kid in kids {
                if visited.insert(kid.as_str()) {
                    if unseen_child_ids.contains(kid) {
                        found.push(kid.clone());
                    }
                    queue.push_back(kid.as_str());
                }
            }
        }
    }
    found
}

/// Collects all folded descendant IDs under `root_id` (BFS, cycle-safe).
pub(crate) fn collect_all_folded_descendant_ids(
    root_id: &str,
    children_by_parent_id: &BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut visited = HashSet::from([root_id]);
    let mut queue = VecDeque::from([root_id]);
    while let Some(current) = queue.pop_front() {
        if let Some(kids) = children_by_parent_id.get(current) {
            for kid in kids {
                if visited.insert(kid.as_str()) {
                    out.push(kid.clone());
                    queue.push_back(kid.as_str());
                }
            }
        }
    }
    out
}

/// Exact port of PR #6838 `resolveLauncherChildCounts` (`threadListV2LaunchFold.ts:355-393`),
/// deduplicating loaded children, local SQLite rollups, and `launch_pages/1` / `launch_pages/2`.
pub fn resolve_launcher_child_counts(
    loaded_count: u32,
    sqlite_total: u32,
    unsent: u32,
    host_total: Option<u32>,
    host_cross_machine: bool,
    unfolded_count: u32,
    same_machine_loaded_count: u32,
) -> ResolvedLauncherChildCounts {
    let local_total = loaded_count.max(sqlite_total);
    let host_unsent = match host_total {
        None => unsent,
        Some(total) => {
            let effective_host_total = total.saturating_sub(unfolded_count);
            if host_cross_machine {
                unsent.min(effective_host_total.saturating_sub(local_total))
            } else {
                let same_machine_cached = local_total.min(
                    same_machine_loaded_count.max(effective_host_total.saturating_sub(unsent)),
                );
                unsent.min(effective_host_total.saturating_sub(same_machine_cached))
            }
        }
    };
    ResolvedLauncherChildCounts {
        local_total,
        host_unsent,
        total_count: local_total.saturating_add(host_unsent),
    }
}

/// Lifts a quiet launcher into Priority when unloaded children in `rollup` still need attention
/// or are running after subtracting unfolded children (`resolveLauncherRollupLift`).
pub fn rollup_lift(
    rollup: Option<&LauncherCountRollup>,
    unfolded_for_rollup: Option<&LaunchUnfoldedSummary>,
) -> Option<LaunchLift> {
    let rollup = rollup?;
    let unfolded_att = unfolded_for_rollup.map_or(0, |u| u.attention);
    if rollup.needs_you_cards.saturating_sub(unfolded_att) > 0 {
        return Some(LaunchLift::Approval);
    }
    let unfolded_run = unfolded_for_rollup.map_or(0, |u| u.running);
    if rollup.running_cards.saturating_sub(unfolded_run) > 0 {
        return Some(LaunchLift::Working);
    }
    None
}

/// Computes the canonical [`GroupCounts`] for a launcher row, preferring host `group_rollups`
/// counts first, then combining loaded child states with `shell_launcher_counts` rollups,
/// unfolded exclusions, `launch_pages/1`/`launch_pages/2`, and fallback host `children` counts.
pub fn summarize_launcher_group_counts(
    parent: &PartitionThreadInput,
    children: &[&PartitionThreadInput],
    state_by_id: &BTreeMap<String, LaunchChildState>,
    rollup: Option<&LauncherCountRollup>,
    unfolded_all: Option<&LaunchUnfoldedSummary>,
    unfolded_escaped: Option<&LaunchUnfoldedSummary>,
    launch_page: Option<&LaunchPageMetadata>,
) -> GroupCounts {
    if let Some(group) = parent.host_group_counts {
        return group;
    }

    let loaded_count = u32::try_from(children.len()).unwrap_or(u32::MAX);
    let mut loaded_attention = 0u32;
    let mut loaded_running = 0u32;
    let mut same_machine_loaded = 0u32;
    let mut unread_loaded = 0u64;

    for child in children {
        if child.machine_id == parent.machine_id {
            same_machine_loaded = same_machine_loaded.saturating_add(1);
        }
        // A thread that needs the person and has news counts in both numbers, as in the counts of the host.
        if is_thread_unread(child) || child.is_woke {
            unread_loaded = unread_loaded.saturating_add(1);
        }
        let state = state_by_id
            .get(&child.id)
            .copied()
            .unwrap_or(LaunchChildState::Finished);
        // An open request is something the person has to answer, although it does not lift the coordinator.
        let state = if child.status == PartitionThreadStatus::Request {
            LaunchChildState::Attention
        } else {
            state
        };
        match state {
            LaunchChildState::Attention => {
                loaded_attention = loaded_attention.saturating_add(1);
            }
            LaunchChildState::Working => {
                loaded_running = loaded_running.saturating_add(1);
            }
            LaunchChildState::Finished => {}
        }
    }

    if rollup.is_none() && launch_page.is_none() {
        let has_active_host_children =
            parent.host_children_running > 0 || parent.host_children_needs_you > 0;
        if children.is_empty() && !has_active_host_children {
            return GroupCounts::default();
        }
        let total = loaded_count.max(parent.host_children_total);
        let attention = loaded_attention
            .max(parent.host_children_needs_you)
            .min(total);
        let running = loaded_running
            .max(parent.host_children_running)
            .min(total.saturating_sub(attention));
        return GroupCounts {
            total: u64::from(total),
            running: u64::from(running),
            needs_you: u64::from(attention),
            unread: unread_loaded,
        };
    }

    let rollup_unfolded = match rollup {
        Some(r) if r.includes_pinned_or_detached => unfolded_all,
        Some(_) => unfolded_escaped,
        None => unfolded_all,
    };
    let host_unfolded_total = unfolded_all.map_or(0, |u| u.total);
    let rollup_unfolded_total = rollup_unfolded.map_or(0, |u| u.total);
    let rollup_unfolded_running = rollup_unfolded.map_or(0, |u| u.running);
    let rollup_unfolded_attention = rollup_unfolded.map_or(0, |u| u.attention);

    let sqlite_total = rollup.map_or(0, |r| r.total_cards.saturating_sub(rollup_unfolded_total));
    let resolved = resolve_launcher_child_counts(
        loaded_count,
        sqlite_total,
        launch_page.map_or(0, |p| p.unsent),
        launch_page.and_then(|p| p.host_total),
        launch_page.is_some_and(|p| p.cross_machine_launch_children),
        host_unfolded_total,
        same_machine_loaded,
    );

    if resolved.total_count == 0 {
        return GroupCounts::default();
    }

    let rollup_attention = rollup.map_or(0, |r| {
        r.needs_you_cards.saturating_sub(rollup_unfolded_attention)
    });
    let rollup_running = rollup.map_or(0, |r| {
        r.running_cards.saturating_sub(rollup_unfolded_running)
    });
    let attention = loaded_attention
        .max(rollup_attention)
        .max(parent.host_children_needs_you)
        .min(resolved.total_count);
    let running = loaded_running
        .max(rollup_running)
        .max(parent.host_children_running)
        .min(resolved.total_count.saturating_sub(attention));

    GroupCounts {
        total: u64::from(resolved.total_count),
        running: u64::from(running),
        needs_you: u64::from(attention),
        unread: unread_loaded,
    }
}

/// Removes roots that stand behind an external job (`PartitionJobPlacement::HiddenBehindJob`)
/// when `shows_jobs` is true and the thread is not pinned or already holding a kept list row
/// (`kept_job_row_ids`), promoting any folded children that do not themselves stand behind a job
/// and clearing their parent links (`ExternalJobPlaces.swift:58-61`).
pub fn without_job_threads(
    root_ids: &[String],
    children_by_parent_id: &mut BTreeMap<String, Vec<String>>,
    parent_by_child_id: &mut BTreeMap<String, String>,
    threads_by_id: &HashMap<&str, &PartitionThreadInput>,
    shows_jobs: bool,
    kept_job_row_ids: &BTreeSet<String>,
) -> Vec<String> {
    if !shows_jobs {
        return root_ids.to_vec();
    }
    let has_own_row = |id: &str| -> bool {
        let Some(&thread) = threads_by_id.get(id) else {
            return true;
        };
        thread.job_placement == PartitionJobPlacement::OwnRow
            || thread.is_pinned
            || kept_job_row_ids.contains(id)
    };

    let mut out = Vec::with_capacity(root_ids.len());
    let mut visited = HashSet::with_capacity(root_ids.len());
    let mut stack: Vec<(String, bool)> = root_ids
        .iter()
        .rev()
        .map(|id| (id.clone(), false))
        .collect();
    while let Some((id, promoted)) = stack.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if has_own_row(&id) {
            if promoted {
                parent_by_child_id.remove(&id);
            }
            out.push(id);
        } else if let Some(kids) = children_by_parent_id.remove(&id) {
            for kid in kids.into_iter().rev() {
                parent_by_child_id.remove(&kid);
                stack.push((kid, true));
            }
        }
    }
    out
}
