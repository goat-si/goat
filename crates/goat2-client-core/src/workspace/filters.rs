// Parity-Pair: packages/goat2-client/src/shared/threadSort.ts
//! Deterministic thread-list filtering (`OwnedAgentsOnly`, machine, folder, status, search)
//! and sorting (`threadListPriority.ts` + `threadSort.ts` parity).

use crate::workspace::types::{
    OwnershipFilter, ThreadListFilter, ThreadSection, ThreadSortMode, ThreadStatus, ThreadSummary,
};
use std::cmp::Ordering;

/// Priority rank matching `resolveThreadPriorityRank`:
/// - `Some(0)`: requires human action (`Approval` / `Input`)
/// - `Some(1)`: active execution (`Working` / `Waiting`)
/// - `Some(2)`: unread completion
/// - `None`: not elevated into Priority
pub fn priority_rank(thread: &ThreadSummary) -> Option<u8> {
    if thread.has_pending_approvals
        || thread.pending_approval_count > 0
        || thread.status == ThreadStatus::Approval
    {
        return Some(0);
    }
    if thread.has_pending_user_input
        || thread.pending_ask_count > 0
        || thread.status == ThreadStatus::Input
    {
        return Some(0);
    }
    if matches!(thread.status, ThreadStatus::Working | ThreadStatus::Waiting) {
        return Some(1);
    }
    if thread.unread {
        return Some(2);
    }
    None
}

/// Effective row status factoring in pending approval/ask counters alongside explicit status.
pub fn effective_thread_status(thread: &ThreadSummary) -> ThreadStatus {
    if thread.has_pending_approvals || thread.pending_approval_count > 0 {
        return ThreadStatus::Approval;
    }
    if thread.has_pending_user_input || thread.pending_ask_count > 0 {
        return ThreadStatus::Input;
    }
    thread.status
}

/// Derive the logical list section for a thread (`resolveThreadListSection` parity).
/// Precedence: Archived > Snoozed > Priority > Settled > Pinned > Active.
pub fn derive_thread_section(thread: &ThreadSummary, now_ms: Option<i64>) -> ThreadSection {
    if thread.archived {
        return ThreadSection::Archived;
    }
    if thread.is_snoozed(now_ms) {
        return ThreadSection::Snoozed;
    }
    if priority_rank(thread).is_some() {
        return ThreadSection::Priority;
    }
    if thread.settled {
        return ThreadSection::Settled;
    }
    if thread.pinned {
        return ThreadSection::Pinned;
    }
    ThreadSection::Active
}

/// Returns `true` when `thread` matches every active predicate in `filter`.
pub fn matches_filter(
    thread: &ThreadSummary,
    filter: &ThreadListFilter,
    resolved_folder_key: Option<&str>,
    project_title: Option<&str>,
) -> bool {
    if thread.archived && !filter.include_archived {
        return false;
    }
    if thread.is_snoozed(filter.now_ms) && !filter.include_snoozed {
        return false;
    }
    if filter.pinned_only && !thread.pinned {
        return false;
    }
    if let Some(env_id) = filter.environment_id.as_deref()
        && thread.environment_id != env_id
    {
        return false;
    }
    if let Some(machine_id) = filter.machine_id.as_deref() {
        let effective_machine = thread
            .machine_id
            .as_deref()
            .unwrap_or(thread.environment_id.as_str());
        if effective_machine != machine_id {
            return false;
        }
    }
    if let Some(project_id) = filter.project_id.as_deref()
        && thread.project_id != project_id
    {
        return false;
    }
    if let Some(folder_key) = filter.folder_key.as_deref() {
        let effective_folder = thread.folder_key.as_deref().or(resolved_folder_key);
        if effective_folder != Some(folder_key) {
            return false;
        }
    }
    if filter.ownership == OwnershipFilter::OwnedAgentsOnly {
        if !thread.is_owned_agent {
            return false;
        }
        if let Some(owner_account) = filter.owner_account_id.as_deref()
            && thread.owner_account_id.as_deref() != Some(owner_account)
        {
            return false;
        }
    } else if let Some(owner_account) = filter.owner_account_id.as_deref()
        && thread.owner_account_id.as_deref() != Some(owner_account)
    {
        return false;
    }
    if !filter.statuses.is_empty() {
        let status = effective_thread_status(thread);
        if !filter.statuses.contains(&status) {
            return false;
        }
    }
    if let Some(raw_query) = filter.search_query.as_deref() {
        let query = raw_query.trim().to_lowercase();
        if !query.is_empty() && !matches_search(thread, &query, resolved_folder_key, project_title)
        {
            return false;
        }
    }
    true
}

fn matches_search(
    thread: &ThreadSummary,
    query_lower: &str,
    resolved_folder_key: Option<&str>,
    project_title: Option<&str>,
) -> bool {
    let haystack = [
        Some(thread.title.as_str()),
        Some(thread.thread_id.as_str()),
        Some(thread.project_id.as_str()),
        thread.folder_key.as_deref(),
        resolved_folder_key,
        thread.machine_id.as_deref(),
        thread.owner_agent_id.as_deref(),
        project_title,
    ];
    haystack
        .into_iter()
        .flatten()
        .any(|field| field.to_lowercase().contains(query_lower))
}

fn last_prompt_ms(thread: &ThreadSummary) -> i64 {
    thread
        .last_prompt_at_ms
        .unwrap_or(thread.created_at_ms)
        .max(thread.created_at_ms)
}

fn compare_pin_order(left: &ThreadSummary, right: &ThreadSummary) -> Ordering {
    match (&left.pin_order_key, &right.pin_order_key) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => right.pinned_at_ms.cmp(&left.pinned_at_ms),
    }
}

fn compare_tie_break(left: &ThreadSummary, right: &ThreadSummary) -> Ordering {
    left.environment_id
        .cmp(&right.environment_id)
        .then_with(|| left.thread_id.cmp(&right.thread_id))
}

/// Deterministic total ordering over workspace threads for a given sort mode.
pub fn compare_threads(
    left: &ThreadSummary,
    right: &ThreadSummary,
    sort_mode: ThreadSortMode,
    now_ms: Option<i64>,
) -> Ordering {
    match sort_mode {
        ThreadSortMode::PriorityThenRecent => {
            let left_sec = derive_thread_section(left, now_ms);
            let right_sec = derive_thread_section(right, now_ms);
            left_sec
                .cmp(&right_sec)
                .then_with(|| match left_sec {
                    ThreadSection::Priority => {
                        let lr = priority_rank(left).unwrap_or(u8::MAX);
                        let rr = priority_rank(right).unwrap_or(u8::MAX);
                        lr.cmp(&rr)
                            .then_with(|| last_prompt_ms(right).cmp(&last_prompt_ms(left)))
                            .then_with(|| right.updated_at_ms.cmp(&left.updated_at_ms))
                    }
                    ThreadSection::Pinned => compare_pin_order(left, right)
                        .then_with(|| right.updated_at_ms.cmp(&left.updated_at_ms)),
                    ThreadSection::Active
                    | ThreadSection::Settled
                    | ThreadSection::Snoozed
                    | ThreadSection::Archived => right
                        .updated_at_ms
                        .cmp(&left.updated_at_ms)
                        .then_with(|| right.created_at_ms.cmp(&left.created_at_ms)),
                })
                .then_with(|| compare_tie_break(left, right))
        }
        ThreadSortMode::UpdatedDesc => right
            .pinned
            .cmp(&left.pinned)
            .then_with(|| {
                if left.pinned && right.pinned {
                    compare_pin_order(left, right)
                } else {
                    Ordering::Equal
                }
            })
            .then_with(|| right.updated_at_ms.cmp(&left.updated_at_ms))
            .then_with(|| compare_tie_break(left, right)),
        ThreadSortMode::CreatedDesc => right
            .pinned
            .cmp(&left.pinned)
            .then_with(|| {
                if left.pinned && right.pinned {
                    compare_pin_order(left, right)
                } else {
                    Ordering::Equal
                }
            })
            .then_with(|| right.created_at_ms.cmp(&left.created_at_ms))
            .then_with(|| compare_tie_break(left, right)),
    }
}
