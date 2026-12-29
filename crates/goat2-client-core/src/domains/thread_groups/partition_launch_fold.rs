//! Launch-fold adapter, cross-machine descendant/ancestor joins, PR #6838 `launch_pages/1` &
//! `launch_pages/2` count deduplication, rollup lifts, and external-job row elision.
//!
//! Reuses `composer_subagent::{classify_thread_child, fold_nested_thread_tree}` as the single
//! source of truth for cycle removal, bottom-up `stays_folded_under_launcher`, priority lifts,
//! and unfolded-child tracking. Pure Rust, zero I/O, zero clocks.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::partition_models::{PartitionThreadInput, PartitionThreadStatus};
use super::thread_ref::{canonical_scope_key, explicit_environment_id, raw_thread_id};
use crate::composer_subagent::{
    LaunchChildState, LaunchLift, LaunchUnfoldedSummary, OrganizedParentMode,
    ThreadChildClassificationInput, ThreadChildKind, ThreadFoldNodeInput, ThreadFoldOptions,
    classify_thread_child, fold_nested_thread_tree,
};

/// Result of folding listed threads under their launchers.
#[derive(Clone, Debug, Default)]
pub struct PartitionFoldResult {
    pub root_ids: Vec<String>,
    pub children_by_parent_id: BTreeMap<String, Vec<String>>,
    pub parent_by_child_id: BTreeMap<String, String>,
    pub lift_by_parent_id: BTreeMap<String, LaunchLift>,
    pub state_by_id: BTreeMap<String, LaunchChildState>,
    pub unseen_child_ids: BTreeSet<String>,
    pub unfolded_by_parent_id: BTreeMap<String, LaunchUnfoldedSummary>,
    pub unfolded_escaped_by_parent_id: BTreeMap<String, LaunchUnfoldedSummary>,
}

/// Returns the more urgent of two optional [`LaunchLift`] values (`Approval > Input > Working > Unseen`).
pub fn more_urgent_launch_lift(a: Option<LaunchLift>, b: Option<LaunchLift>) -> Option<LaunchLift> {
    fn rank(lift: LaunchLift) -> u8 {
        match lift {
            LaunchLift::Approval => 0,
            LaunchLift::Input => 1,
            LaunchLift::Working => 2,
            LaunchLift::Unseen => 3,
        }
    }
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(l), Some(r)) => Some(if rank(l) <= rank(r) { l } else { r }),
    }
}

/// Raw [`ThreadChildClassificationInput`] without the listed bot-coding `Root` exemption.
/// Used when building hidden subagent owner-chain bridges for unlisted threads (such as a running
/// bot-coding subagent moved into the Bots fold).
pub(crate) fn raw_classification_input_for(
    thread: &PartitionThreadInput,
) -> ThreadChildClassificationInput {
    let raw_id = raw_thread_id(&thread.id);
    let (
        launched_by_kind,
        launched_by_via,
        mut launched_by_thread_id,
        mut launched_by_environment_id,
    ) = if let Some(origin) = thread.launch_origin.as_ref() {
        (
            Some(origin.kind.clone()),
            origin.via.clone(),
            Some(raw_thread_id(&origin.thread_id)),
            origin
                .environment_id
                .clone()
                .filter(|e| !e.trim().is_empty())
                .or_else(|| explicit_environment_id(&origin.thread_id)),
        )
    } else if let Some(lb) = thread
        .launched_by
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let target_parent = thread
            .lineage_parent_thread_id
            .as_deref()
            .filter(|s| !s.trim().is_empty());
        (
            Some(lb.to_owned()),
            thread
                .launched_by_via
                .clone()
                .filter(|v| !v.trim().is_empty()),
            target_parent.map(raw_thread_id),
            thread
                .launched_by_environment_id
                .clone()
                .filter(|e| !e.trim().is_empty())
                .or_else(|| target_parent.and_then(explicit_environment_id)),
        )
    } else {
        (None, None, None, None)
    };

    let parent_thread_id = thread
        .parent_thread_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(raw_thread_id);

    // Bridge hidden lineage subagents that omit `parent_thread_id` and `launch_origin`
    // (`ThreadListPartition+LaunchFold.swift:31`).
    if parent_thread_id.is_none()
        && launched_by_thread_id.is_none()
        && thread
            .lineage_relationship
            .as_deref()
            .is_some_and(|r| r.trim().eq_ignore_ascii_case("subagent"))
        && let Some(lineage_parent) = thread
            .lineage_parent_thread_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
    {
        launched_by_thread_id = Some(raw_thread_id(lineage_parent));
        if launched_by_environment_id.is_none() {
            launched_by_environment_id = explicit_environment_id(lineage_parent);
        }
    }

    let organized_parent_thread_id = thread
        .organized_parent_thread_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(raw_thread_id);

    ThreadChildClassificationInput {
        thread_id: raw_id,
        parent_thread_id,
        lineage_relationship: thread.lineage_relationship.clone(),
        side_chat_of: thread.side_chat_of_thread_id.clone(),
        launched_by_kind,
        launched_by_via,
        launched_by_thread_id,
        launched_by_environment_id,
        is_provider_native: thread.is_provider_native,
        is_pinned: thread.is_pinned,
        organized_parent_mode: thread.organized_parent_mode,
        organized_parent_thread_id,
    }
}

/// Converts a listed [`PartitionThreadInput`] into [`ThreadChildClassificationInput`] for
/// `classify_thread_child`. Non-side-chat `bot_work_kind == "coding"` threads that would otherwise
/// classify as hidden subagents classify as `Root` so they keep a top-level row when bot threads
/// are shown (`GoatCoreThreadSummaryModels.swift:129-131`, `ThreadsListV2Partition.kt:99`).
pub fn classification_input_for(thread: &PartitionThreadInput) -> ThreadChildClassificationInput {
    let candidate = raw_classification_input_for(thread);
    if thread.side_chat_of_thread_id.is_none()
        && thread.bot_work_kind.as_deref() == Some("coding")
        && classify_thread_child(&candidate).hidden_from_top_level_list
    {
        return ThreadChildClassificationInput {
            thread_id: candidate.thread_id,
            parent_thread_id: None,
            lineage_relationship: None,
            side_chat_of: None,
            launched_by_kind: None,
            launched_by_via: None,
            launched_by_thread_id: None,
            launched_by_environment_id: None,
            is_provider_native: false,
            is_pinned: candidate.is_pinned,
            organized_parent_mode: candidate.organized_parent_mode,
            organized_parent_thread_id: candidate.organized_parent_thread_id,
        };
    }

    candidate
}

/// True when `thread` is a hidden lineage child (local/provider subagent or side chat)
/// excluded from top-level browse rows, unless it is a coding bot thread.
pub fn is_hidden_lineage_child(thread: &PartitionThreadInput) -> bool {
    let class = classify_thread_child(&classification_input_for(thread));
    if class.kind == ThreadChildKind::SideChat {
        return true;
    }
    if class.hidden_from_top_level_list {
        return thread.bot_work_kind.as_deref() != Some("coding");
    }
    false
}

/// True when `thread` is a remote `delegate_task` child (without a manual `organizedParent` override).
pub fn is_remote_delegated_thread(thread: &PartitionThreadInput) -> bool {
    if thread.organized_parent_mode != OrganizedParentMode::Unspecified {
        return false;
    }
    classify_thread_child(&classification_input_for(thread)).is_remote_delegated
}

/// Canonical prompt timestamp used for Priority, Launch Fold sibling, and Active ordering
/// (`threadSort.ts:35-49`): strictly prompt and creation timestamps so streaming `updated_at_ms`
/// churn never moves rows. Falls back to `updated_at_ms` only when both prompt and creation are absent.
pub(crate) fn prompt_sort_timestamp_ms(thread: &PartitionThreadInput) -> i64 {
    match (thread.last_prompt_at_ms, thread.created_at_ms) {
        (Some(prompt), Some(created)) => prompt.max(created),
        (Some(prompt), None) => prompt,
        (None, Some(created)) => created,
        (None, None) => thread.updated_at_ms.unwrap_or(0),
    }
}

/// Effective snoozed state (`effectiveSnoozed`, `threadSettled.ts`).
pub fn effective_snoozed(thread: &PartitionThreadInput, now_ms: i64) -> bool {
    thread.supports_snooze
        && !thread.raised_hand_while_snoozed
        && thread.snoozed_until_ms.is_some_and(|until| until > now_ms)
}

/// Effective settled state (`threadListV2Settled`).
pub fn effective_settled(thread: &PartitionThreadInput) -> bool {
    thread.supports_settlement && thread.settled && !thread.has_queued_send
}

/// True when `thread` is unread (`unread_count > 0 || is_marked_unread`).
pub fn is_thread_unread(thread: &PartitionThreadInput) -> bool {
    thread.unread_count > 0 || thread.is_marked_unread
}

/// Folds `listed` threads (bridging across hidden subagents in `all_threads`) by delegating
/// directly to [`fold_nested_thread_tree`], then re-orders siblings by canonical
/// `(state_rank ASC, prompt_timestamp DESC, scope_key ASC, input_index ASC)` (`launchFold.ts:288`).
pub fn fold_partition_children(
    listed: &[PartitionThreadInput],
    all_threads: &[PartitionThreadInput],
    now_ms: i64,
) -> PartitionFoldResult {
    if listed.is_empty() {
        return PartitionFoldResult::default();
    }

    let listed_ids: HashSet<&str> = listed.iter().map(|t| t.id.as_str()).collect();
    let mut nodes: Vec<ThreadFoldNodeInput> = Vec::with_capacity(listed.len() + 8);
    let mut index_by_id: HashMap<&str, usize> = HashMap::with_capacity(listed.len());
    let mut thread_by_id: HashMap<&str, &PartitionThreadInput> =
        HashMap::with_capacity(listed.len());

    let to_node = |thread: &PartitionThreadInput, use_raw_classification: bool| {
        let snoozed = effective_snoozed(thread, now_ms);
        let settled = effective_settled(thread);
        let has_pending_approval = thread.status == PartitionThreadStatus::Approval;
        let has_pending_input = thread.status == PartitionThreadStatus::Input || thread.needs_input;
        let is_running = matches!(
            thread.status,
            PartitionThreadStatus::Working | PartitionThreadStatus::Waiting
        ) || (thread.is_waiting && thread.status == PartitionThreadStatus::Ready)
            || thread.is_working;
        let is_unread_or_woke = is_thread_unread(thread) || thread.is_woke;
        let classification = if use_raw_classification {
            raw_classification_input_for(thread)
        } else {
            classification_input_for(thread)
        };
        ThreadFoldNodeInput {
            scoped_id: thread.id.clone(),
            raw_thread_id: raw_thread_id(&thread.id),
            machine_id: thread.machine_id.clone(),
            classification,
            is_archived: thread.is_archived,
            is_snoozed: snoozed,
            is_settled: settled,
            has_pending_approval,
            has_pending_input,
            has_child_attention: thread.has_child_attention,
            is_running,
            is_unread_or_woke,
            updated_at_ms: prompt_sort_timestamp_ms(thread),
            // Do not pass host child counts into `own_lift`: iOS & Android keep host child counts
            // out of folded-child lift propagation so a pinned/detached grandchild cannot falsely
            // lift a quiet parent into Priority.
            host_child_running: 0,
            host_child_needs_you: 0,
        }
    };

    for (pos, thread) in listed.iter().enumerate() {
        index_by_id.insert(thread.id.as_str(), pos);
        thread_by_id.insert(thread.id.as_str(), thread);
        nodes.push(to_node(thread, false));
    }

    // Include hidden non-archived subagents from `all_threads` (using raw classification so
    // unlisted coding subagents moved into the Bots fold still bridge descendants) so
    // `fold_nested_thread_tree` builds hidden owner-chain bridges.
    for thread in all_threads {
        if thread.is_archived
            || thread.side_chat_of_thread_id.is_some()
            || listed_ids.contains(thread.id.as_str())
        {
            continue;
        }
        let class = classify_thread_child(&raw_classification_input_for(thread));
        if class.kind == ThreadChildKind::Subagent && class.hidden_from_top_level_list {
            nodes.push(to_node(thread, true));
        }
    }

    let raw_fold = fold_nested_thread_tree(
        &nodes,
        ThreadFoldOptions {
            include_active_local_subagents: false,
            ..ThreadFoldOptions::default()
        },
    );

    let mut children_by_parent_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut parent_by_child_id: BTreeMap<String, String> = BTreeMap::new();
    for entry in &raw_fold.nested_children {
        if !listed_ids.contains(entry.scoped_id.as_str())
            || !listed_ids.contains(entry.parent_scoped_id.as_str())
        {
            continue;
        }
        parent_by_child_id.insert(entry.scoped_id.clone(), entry.parent_scoped_id.clone());
        children_by_parent_id
            .entry(entry.parent_scoped_id.clone())
            .or_default()
            .push(entry.scoped_id.clone());
    }

    let state_rank = |id: &str| match raw_fold
        .state_by_id
        .get(id)
        .copied()
        .unwrap_or(LaunchChildState::Finished)
    {
        LaunchChildState::Attention => 0u8,
        LaunchChildState::Working => 1u8,
        LaunchChildState::Finished => 2u8,
    };

    for siblings in children_by_parent_id.values_mut() {
        if siblings.len() < 2 {
            continue;
        }
        siblings.sort_by(|lhs, rhs| {
            let l_rank = state_rank(lhs);
            let r_rank = state_rank(rhs);
            let l_ts = thread_by_id
                .get(lhs.as_str())
                .map(|t| prompt_sort_timestamp_ms(t))
                .unwrap_or(0);
            let r_ts = thread_by_id
                .get(rhs.as_str())
                .map(|t| prompt_sort_timestamp_ms(t))
                .unwrap_or(0);
            let l_key = thread_by_id
                .get(lhs.as_str())
                .map(|t| canonical_scope_key(&t.machine_id, &t.id))
                .unwrap_or_else(|| lhs.clone());
            let r_key = thread_by_id
                .get(rhs.as_str())
                .map(|t| canonical_scope_key(&t.machine_id, &t.id))
                .unwrap_or_else(|| rhs.clone());
            let l_pos = index_by_id.get(lhs.as_str()).copied().unwrap_or(usize::MAX);
            let r_pos = index_by_id.get(rhs.as_str()).copied().unwrap_or(usize::MAX);
            l_rank
                .cmp(&r_rank)
                .then_with(|| r_ts.cmp(&l_ts))
                .then_with(|| l_key.cmp(&r_key))
                .then_with(|| l_pos.cmp(&r_pos))
        });
    }

    let root_ids = raw_fold
        .root_scoped_ids
        .into_iter()
        .filter(|id| listed_ids.contains(id.as_str()))
        .collect();

    let unseen_child_ids = raw_fold
        .folded_unseen_ids
        .into_iter()
        .filter(|id| parent_by_child_id.contains_key(id))
        .collect();

    let unfolded_by_parent_id = raw_fold
        .unfolded_by_parent
        .into_iter()
        .map(|u| (u.parent_scoped_id.clone(), u))
        .collect();
    let unfolded_escaped_by_parent_id = raw_fold
        .unfolded_escaped_by_parent
        .into_iter()
        .map(|u| (u.parent_scoped_id.clone(), u))
        .collect();

    PartitionFoldResult {
        root_ids,
        children_by_parent_id,
        parent_by_child_id,
        lift_by_parent_id: raw_fold.lift_by_parent_id,
        state_by_id: raw_fold.state_by_id,
        unseen_child_ids,
        unfolded_by_parent_id,
        unfolded_escaped_by_parent_id,
    }
}
