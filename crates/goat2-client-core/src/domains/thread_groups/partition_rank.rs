//! Priority ranking, holds & releases, section sorting, R5-07 page-1 retention,
//! search tier ranking, and Priority read plans (`Mark all as read` / `Clear read`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::partition_launch_counts::collect_all_folded_descendant_ids;
use super::partition_launch_fold::{
    effective_settled, is_remote_delegated_thread, is_thread_unread, prompt_sort_timestamp_ms,
};
use super::partition_models::{
    PartitionPriorityReadPlan, PartitionThreadInput, PartitionThreadStatus,
};
use super::thread_order::{OrderedThread, ThreadOrder, order_threads};
use super::thread_ref::{canonical_scope_key, raw_thread_id};
use crate::composer_subagent::LaunchLift;
use crate::indexes::{
    PRIORITY_FLAG_NEEDS_YOU, PRIORITY_FLAG_PROVIDER_WAIT, PRIORITY_FLAG_RUNNING,
    PRIORITY_FLAG_UNREAD, PRIORITY_FLAG_WOKE, card_is_priority, effective_priority_flags,
};

/// Lifts a thread's displayed status with the most urgent folded-child [`LaunchLift`].
pub fn lift_thread_status(
    status: PartitionThreadStatus,
    lift: Option<LaunchLift>,
) -> PartitionThreadStatus {
    if status == PartitionThreadStatus::Approval || lift == Some(LaunchLift::Approval) {
        return PartitionThreadStatus::Approval;
    }
    if status == PartitionThreadStatus::Input || lift == Some(LaunchLift::Input) {
        return PartitionThreadStatus::Input;
    }
    if status == PartitionThreadStatus::Request {
        return PartitionThreadStatus::Request;
    }
    if status == PartitionThreadStatus::Working || lift == Some(LaunchLift::Working) {
        return PartitionThreadStatus::Working;
    }
    status
}

/// Applies folded-child [`LaunchLift`] onto a thread's own Priority rank (`liftedPriorityRank`).
pub fn lifted_priority_rank(own_rank: Option<u8>, lift: Option<LaunchLift>) -> Option<u8> {
    match lift {
        Some(LaunchLift::Approval | LaunchLift::Input) => Some(0),
        Some(LaunchLift::Working) => match own_rank {
            None | Some(2) => Some(1),
            other => other,
        },
        Some(LaunchLift::Unseen) => own_rank.or(Some(2)),
        None => own_rank,
    }
}

/// Resolves a thread's own Priority rank (`resolveThreadPriorityRank` + `holdThreadPriorityRank`):
/// - `Some(0)`: approval, input, `needs_input`, `has_child_attention`, or `host_children_needs_you > 0`
/// - `None`: remote `delegate_task` child (when not rank 0)
/// - `Some(1)`: working, waiting, or `(ready && is_waiting)`
/// - `Some(2)`: unread, woke, marked unread, or held row whose settled state is unchanged (and not released)
pub fn resolve_priority_rank(
    thread: &PartitionThreadInput,
    settled: bool,
    held_settled: Option<bool>,
    released: bool,
) -> Option<u8> {
    if matches!(
        thread.status,
        PartitionThreadStatus::Approval | PartitionThreadStatus::Input
    ) || thread.needs_input
        || thread.has_child_attention
        || thread.host_children_needs_you > 0
    {
        return Some(0);
    }
    if is_remote_delegated_thread(thread) {
        return None;
    }
    let is_running = matches!(
        thread.status,
        PartitionThreadStatus::Working | PartitionThreadStatus::Waiting
    ) || (thread.is_waiting && thread.status == PartitionThreadStatus::Ready);
    if is_running {
        return Some(1);
    }
    let flags = effective_priority_flags(
        (if is_thread_unread(thread) {
            PRIORITY_FLAG_UNREAD
        } else {
            0
        }) | (if thread.is_woke {
            PRIORITY_FLAG_WOKE
        } else {
            0
        }) | (if thread.is_waiting && thread.status == PartitionThreadStatus::Ready {
            PRIORITY_FLAG_PROVIDER_WAIT
        } else {
            0
        }),
        false,
        false,
    );
    if card_is_priority(thread.is_archived, flags) {
        return Some(2);
    }
    if !released
        && let Some(prev_settled) = held_settled
        && prev_settled == settled
    {
        return Some(2);
    }
    None
}

/// True when `thread` represents active work (kept on page 1 by R5-07 and cross-project browse scope).
pub fn is_active_thread_work(thread: &PartitionThreadInput) -> bool {
    let needs_you = matches!(
        thread.status,
        PartitionThreadStatus::Approval | PartitionThreadStatus::Input
    ) || thread.needs_input
        || thread.has_child_attention
        || thread.host_children_needs_you > 0;
    let running = matches!(
        thread.status,
        PartitionThreadStatus::Working | PartitionThreadStatus::Waiting
    ) || (thread.is_waiting && thread.status == PartitionThreadStatus::Ready);
    let flags = effective_priority_flags(
        if thread.has_queued_send {
            PRIORITY_FLAG_NEEDS_YOU | PRIORITY_FLAG_RUNNING
        } else {
            0
        },
        needs_you,
        running,
    );
    card_is_priority(thread.is_archived, flags)
}

/// R5-07: On page 1 of a non-disjoint browse view, retain the chronological `page_one_limit`
/// slice PLUS any older pinned, needs-you, or running threads in scope.
pub fn retain_page_one_needs_you_and_running(
    scoped: &[PartitionThreadInput],
    page_one_limit: u32,
    is_disjoint_scope: bool,
) -> Vec<PartitionThreadInput> {
    if is_disjoint_scope {
        return Vec::new();
    }
    let mut indices: Vec<usize> = (0..scoped.len()).collect();
    indices.sort_by(|&a, &b| {
        let ta = &scoped[a];
        let tb = &scoped[b];
        tb.updated_at_ms
            .unwrap_or(i64::MIN)
            .cmp(&ta.updated_at_ms.unwrap_or(i64::MIN))
            .then_with(|| ta.id.cmp(&tb.id))
    });
    let cap = page_one_limit as usize;
    let mut out = Vec::with_capacity(scoped.len().min(cap + 8));
    let mut seen: HashSet<&str> = HashSet::with_capacity(cap + 8);
    for &idx in indices.iter().take(cap) {
        let t = &scoped[idx];
        if seen.insert(t.id.as_str()) {
            out.push(t.clone());
        }
    }
    for &idx in indices.iter().skip(cap) {
        let t = &scoped[idx];
        if (t.is_pinned || is_active_thread_work(t) || t.status == PartitionThreadStatus::Request)
            && seen.insert(t.id.as_str())
        {
            out.push(t.clone());
        }
    }
    out
}

/// Canonical `sortByRankThenPrompt` (`threadSort.ts:49-61`):
/// lowest rank first, then newest prompt timestamp DESC, then canonical scope key ASC, then input offset.
pub(crate) fn sort_priority_threads(
    ranked: Vec<(u8, usize, &PartitionThreadInput)>,
) -> Vec<(u8, &PartitionThreadInput)> {
    let mut items = ranked;
    items.sort_by(|(lr, loff, lt), (rr, roff, rt)| {
        lr.cmp(rr)
            .then_with(|| {
                let l_has_ts = lt.last_prompt_at_ms.is_some()
                    || lt.created_at_ms.is_some()
                    || lt.updated_at_ms.is_some();
                let r_has_ts = rt.last_prompt_at_ms.is_some()
                    || rt.created_at_ms.is_some()
                    || rt.updated_at_ms.is_some();
                if l_has_ts || r_has_ts {
                    let l_ts = prompt_sort_timestamp_ms(lt);
                    let r_ts = prompt_sort_timestamp_ms(rt);
                    r_ts.cmp(&l_ts).then_with(|| {
                        canonical_scope_key(&lt.machine_id, &lt.id)
                            .cmp(&canonical_scope_key(&rt.machine_id, &rt.id))
                    })
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| loff.cmp(roff))
    });
    items.into_iter().map(|(rank, _, t)| (rank, t)).collect()
}

/// Canonical `sortPinnedThreadsByOrderKey` (`threadSort.ts:367-395`):
/// keyed pins by `pin_order_key` ASC, then keyless pins by `created_at_ms` DESC,
/// tie-breaking by `(raw_id, machine_id)` ASC then input offset.
pub fn sort_pinned_threads<'a>(
    pinned: Vec<&'a PartitionThreadInput>,
) -> Vec<&'a PartitionThreadInput> {
    if pinned.len() < 2 {
        return pinned;
    }
    let mut indexed: Vec<(usize, &'a PartitionThreadInput)> =
        pinned.into_iter().enumerate().collect();
    indexed.sort_by(|(loff, lt), (roff, rt)| {
        let l_key = lt.pin_order_key.as_deref().filter(|k| !k.is_empty());
        let r_key = rt.pin_order_key.as_deref().filter(|k| !k.is_empty());
        match (l_key, r_key) {
            (Some(lk), Some(rk)) => lk.cmp(rk),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => {
                let l_created = lt.created_at_ms.or(lt.updated_at_ms);
                let r_created = rt.created_at_ms.or(rt.updated_at_ms);
                match (l_created, r_created) {
                    (None, None) => std::cmp::Ordering::Equal,
                    _ => r_created.unwrap_or(0).cmp(&l_created.unwrap_or(0)),
                }
            }
        }
        .then_with(|| {
            if l_key.is_some()
                || r_key.is_some()
                || lt.created_at_ms.is_some()
                || rt.created_at_ms.is_some()
            {
                raw_thread_id(&lt.id)
                    .cmp(&raw_thread_id(&rt.id))
                    .then_with(|| lt.machine_id.cmp(&rt.machine_id))
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .then_with(|| loff.cmp(roff))
    });
    indexed.into_iter().map(|(_, t)| t).collect()
}

/// Canonical `sortActiveThreadsByOrderKey` (`threadSort.ts:403-438`):
/// explicit `active_order_key` ASC (when present) ahead of unkeyed rows? Actually in TS
/// `activeThreadSortKey` places unkeyed rows in the `"0..."` leading tier (newest anchor first)
/// ahead of plain arranged keys `"aa".."zz"`! Matches `threadSort.ts:403-424` verbatim.
fn active_sort_key(thread: &PartitionThreadInput) -> String {
    if let Some(key) = thread.active_order_key.as_deref().filter(|k| !k.is_empty()) {
        return key.to_owned();
    }
    const WIDTH: usize = 10;
    const MAX_MS: i64 = 141_167_095_653_375; // 26^10 - 1
    let anchor = prompt_sort_timestamp_ms(thread)
        .max(thread.unsettled_at_ms.unwrap_or(0))
        .clamp(0, MAX_MS);
    let mut value = (MAX_MS - anchor) as u64;
    let mut digits = [b'a'; WIDTH];
    for idx in (0..WIDTH).rev() {
        digits[idx] = b'a' + (value % 26) as u8;
        value /= 26;
    }
    let mut out = String::with_capacity(WIDTH + 2);
    out.push('0');
    for b in digits {
        out.push(char::from(b));
    }
    out.push('n');
    out
}

/// Orders Active section threads by `active_sort_key` ASC, then `(raw_id, machine_id)` ASC.
pub fn sort_active_threads<'a>(
    active: Vec<&'a PartitionThreadInput>,
) -> Vec<&'a PartitionThreadInput> {
    if active.len() < 2 {
        return active;
    }
    let has_any_order_signal = active.iter().any(|t| {
        t.active_order_key.as_deref().is_some_and(|k| !k.is_empty())
            || t.last_prompt_at_ms.is_some()
            || t.unsettled_at_ms.is_some()
            || t.created_at_ms.is_some()
            || t.updated_at_ms.is_some()
    });
    if !has_any_order_signal {
        return active;
    }
    let mut keyed: Vec<(String, usize, &'a PartitionThreadInput)> = active
        .into_iter()
        .enumerate()
        .map(|(off, t)| (active_sort_key(t), off, t))
        .collect();
    keyed.sort_by(|(lk, loff, lt), (rk, roff, rt)| {
        lk.cmp(rk)
            .then_with(|| raw_thread_id(&lt.id).cmp(&raw_thread_id(&rt.id)))
            .then_with(|| lt.machine_id.cmp(&rt.machine_id))
            .then_with(|| loff.cmp(roff))
    });
    keyed.into_iter().map(|(_, _, t)| t).collect()
}

/// Orders Settled threads by delegating directly to `thread_order::order_threads`.
pub(crate) fn order_settled(
    settled: Vec<&PartitionThreadInput>,
    sort: ThreadOrder,
) -> Vec<&PartitionThreadInput> {
    if settled.len() < 2 {
        return settled;
    }
    let ordered_inputs: Vec<OrderedThread> = settled
        .iter()
        .map(|t| OrderedThread {
            id: raw_thread_id(&t.id),
            created_ms: t.created_at_ms,
            updated_ms: t.card_updated_at_ms.or(t.updated_at_ms),
        })
        .collect();
    order_threads(&ordered_inputs, sort)
        .into_iter()
        .filter_map(|place| settled.get(place).copied())
        .collect()
}

/// Canonical 4-tier search ranking (`rankThreadsForSearch`, R5-06):
/// 0 exact title -> 1 title prefix -> 2 title substring -> 3 project/machine/preview -> 4 content-only/host tail.
pub fn rank_search_threads<'a>(
    scoped: &'a [PartitionThreadInput],
    raw_query: &str,
) -> Vec<&'a PartitionThreadInput> {
    let needle = raw_query.trim().to_lowercase();
    if needle.is_empty() {
        return scoped.iter().collect();
    }
    let mut matched: Vec<(u8, usize, &'a PartitionThreadInput)> = Vec::new();
    let mut content_or_tail: Vec<(usize, &'a PartitionThreadInput)> = Vec::new();
    for (idx, thread) in scoped.iter().enumerate() {
        let title_lower = thread.title.trim().to_lowercase();
        let tier = if title_lower == needle {
            Some(0u8)
        } else if title_lower.starts_with(&needle) {
            Some(1u8)
        } else if title_lower.contains(&needle) {
            Some(2u8)
        } else if thread.project_name.to_lowercase().contains(&needle)
            || thread.machine_name.to_lowercase().contains(&needle)
            || thread.last_message_preview.to_lowercase().contains(&needle)
        {
            Some(3u8)
        } else {
            None
        };
        if let Some(t) = tier {
            matched.push((t, idx, thread));
        } else {
            content_or_tail.push((idx, thread));
        }
    }
    matched.sort_by(|(lt, loff, a), (rt, roff, b)| {
        lt.cmp(rt)
            .then_with(|| {
                b.updated_at_ms
                    .unwrap_or(i64::MIN)
                    .cmp(&a.updated_at_ms.unwrap_or(i64::MIN))
            })
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| loff.cmp(roff))
    });
    // Message-matched hits precede non-matched host-page tail rows (preserving host order in each).
    let mut out: Vec<&'a PartitionThreadInput> = matched.into_iter().map(|(_, _, t)| t).collect();
    for &(_, t) in content_or_tail
        .iter()
        .filter(|(_, t)| t.has_message_search_match)
    {
        out.push(t);
    }
    for &(_, t) in content_or_tail
        .iter()
        .filter(|(_, t)| !t.has_message_search_match)
    {
        out.push(t);
    }
    out
}

pub(crate) fn lookup_priority_hold(
    holds: &BTreeMap<String, bool>,
    thread: &PartitionThreadInput,
    scope_key: &str,
) -> Option<bool> {
    holds
        .get(&thread.id)
        .or_else(|| holds.get(scope_key))
        .copied()
}

pub(crate) fn is_priority_released(
    releases: &BTreeSet<String>,
    thread: &PartitionThreadInput,
    scope_key: &str,
) -> bool {
    releases.contains(&thread.id) || releases.contains(scope_key)
}

/// Computes `Mark all as read` and `Clear read` plans over visible Priority roots and their
/// folded descendants (`threadListPriority.ts:212-325`).
pub(crate) fn build_priority_read_plans(
    priority_roots: &[&PartitionThreadInput],
    children_by_parent_id: &BTreeMap<String, Vec<String>>,
    effective_lift_by_id: &HashMap<String, LaunchLift>,
    threads_by_id: &HashMap<&str, &PartitionThreadInput>,
) -> (PartitionPriorityReadPlan, PartitionPriorityReadPlan) {
    let mut mark_all_ids: Vec<String> = Vec::new();
    let mut mark_all_seen: HashSet<String> = HashSet::new();
    let mut mark_all_groups: Vec<String> = Vec::new();
    let mut mark_all_groups_seen: HashSet<String> = HashSet::new();
    let mut mark_all_releases: Vec<String> = Vec::new();
    let mut mark_all_releases_seen: HashSet<String> = HashSet::new();
    let mut mark_all_rows: BTreeMap<String, String> = BTreeMap::new();

    let mut clear_ids: Vec<String> = Vec::new();
    let mut clear_seen: HashSet<String> = HashSet::new();
    let mut clear_groups: Vec<String> = Vec::new();
    let mut clear_groups_seen: HashSet<String> = HashSet::new();
    let mut clear_releases: Vec<String> = Vec::new();
    let mut clear_releases_seen: HashSet<String> = HashSet::new();
    let mut clear_rows: BTreeMap<String, String> = BTreeMap::new();

    for &root in priority_roots {
        let root_key = canonical_scope_key(&root.machine_id, &root.id);
        let descendants = collect_all_folded_descendant_ids(&root.id, children_by_parent_id);

        // Record row ownership + coordinators with host-counted unread groups.
        for member_id in
            std::iter::once(root.id.as_str()).chain(descendants.iter().map(String::as_str))
        {
            mark_all_rows.insert(member_id.to_owned(), root_key.clone());
            clear_rows.insert(member_id.to_owned(), root_key.clone());
            if let Some(&member) = threads_by_id.get(member_id)
                && member.can_operate
                && member.host_group_counts.is_some_and(|g| g.unread > 0)
            {
                if mark_all_groups_seen.insert(member.id.clone()) {
                    mark_all_groups.push(member.id.clone());
                }
                if clear_groups_seen.insert(member.id.clone()) {
                    clear_groups.push(member.id.clone());
                }
            }
        }

        if mark_all_groups_seen.contains(&root.id)
            && mark_all_releases_seen.insert(root_key.clone())
        {
            mark_all_releases.push(root_key.clone());
        }

        let root_unread_or_woke = is_thread_unread(root) || root.is_woke;
        if root.can_operate && root_unread_or_woke {
            if mark_all_seen.insert(root.id.clone()) {
                mark_all_ids.push(root.id.clone());
            }
            if mark_all_releases_seen.insert(root_key.clone()) {
                mark_all_releases.push(root_key.clone());
            }
        }

        // Clear read checks the un-held lifted rank of the root.
        let own_unheld = resolve_priority_rank(root, effective_settled(root), None, true);
        let lifted = lifted_priority_rank(own_unheld, effective_lift_by_id.get(&root.id).copied());
        match lifted {
            None if clear_releases_seen.insert(root_key.clone()) => {
                clear_releases.push(root_key.clone());
            }
            Some(2) if root.can_operate => {
                if root_unread_or_woke && clear_seen.insert(root.id.clone()) {
                    clear_ids.push(root.id.clone());
                }
                if clear_releases_seen.insert(root_key.clone()) {
                    clear_releases.push(root_key.clone());
                }
            }
            _ => {}
        }

        for desc_id in &descendants {
            let Some(&child) = threads_by_id.get(desc_id.as_str()) else {
                continue;
            };
            if child.can_operate && is_thread_unread(child) {
                if mark_all_seen.insert(child.id.clone()) {
                    mark_all_ids.push(child.id.clone());
                }
                if mark_all_releases_seen.insert(root_key.clone()) {
                    mark_all_releases.push(root_key.clone());
                }
                if clear_seen.insert(child.id.clone()) {
                    clear_ids.push(child.id.clone());
                }
            }
        }
    }

    (
        PartitionPriorityReadPlan {
            mark_read_thread_ids: mark_all_ids,
            group_coordinator_ids: mark_all_groups,
            release_keys: mark_all_releases,
            row_key_by_thread_id: mark_all_rows,
        },
        PartitionPriorityReadPlan {
            mark_read_thread_ids: clear_ids,
            group_coordinator_ids: clear_groups,
            release_keys: clear_releases,
            row_key_by_thread_id: clear_rows,
        },
    )
}
