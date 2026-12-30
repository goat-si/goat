//! Canonical Thread List V2 partitioning entry point (`partition_thread_list_v2`) and search layout.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::bot_visibility::{
    hidden_bot_thread_ids, known_bot_session_keys, running_bot_coding_threads,
};
use super::bots_fold::resolve_dispatching_bot;
use super::partition_launch_counts::{
    ancestor_ids, collect_folded_unseen_ids, rollup_lift, summarize_launcher_group_counts,
    without_job_threads,
};
use super::partition_launch_fold::{
    effective_settled, effective_snoozed, fold_partition_children, is_hidden_lineage_child,
    is_thread_unread, more_urgent_launch_lift,
};
use super::partition_launch_joins::join_foldable_descendants;
use super::partition_models::{
    BOTS_FOLD_MAX_DOTS, PartitionBotsFoldHeader, PartitionBotsFoldRow, PartitionInput,
    PartitionLaunchGroup, PartitionLaunchGroupRow, PartitionLayout, PartitionListItem,
    PartitionPriorityRoot, PartitionRowModel, PartitionRowVariant, PartitionSectionKind,
    PartitionShelfKind, PartitionThreadInput, PartitionThreadStatus,
};
use super::partition_projects::{
    build_project_blocks, matches_project_filter, project_view_thread,
};
use super::partition_rank::{
    build_priority_read_plans, is_active_thread_work, is_priority_released, lift_thread_status,
    lifted_priority_rank, lookup_priority_hold, order_settled, rank_search_threads,
    resolve_priority_rank, retain_page_one_needs_you_and_running, sort_active_threads,
    sort_pinned_threads, sort_priority_threads,
};
use super::thread_ref::canonical_scope_key;
use crate::composer_subagent::LaunchLift;

/// Single authoritative entry point for Thread List V2 partitioning across iOS and Android.
pub fn partition_thread_list_v2(input: &PartitionInput) -> PartitionLayout {
    let query = input.search_query.trim();
    let searching = !query.is_empty();

    let bot_views: Vec<_> = input
        .threads
        .iter()
        .map(|t| t.to_bot_visibility(input.now_ms))
        .collect();

    let mut known_bot_sessions = known_bot_session_keys(&input.bots);
    known_bot_sessions.extend(input.known_bot_session_thread_ids.iter().cloned());

    let show_bot_threads = !input.hides_goat_bot_threads;
    let running_bot_thread_ids = if searching || input.is_disjoint_scope {
        Vec::new()
    } else {
        running_bot_coding_threads(
            &bot_views,
            input.machine_id.as_deref(),
            show_bot_threads,
            &input.held_bot_thread_ids,
        )
    };
    let folded_bot_set: BTreeSet<String> = running_bot_thread_ids.iter().cloned().collect();
    let hidden_bot_ids = if searching {
        BTreeSet::new()
    } else {
        hidden_bot_thread_ids(
            &bot_views,
            &known_bot_sessions,
            input.hides_goat_bot_threads,
            &folded_bot_set,
        )
    };

    let live: Vec<PartitionThreadInput> = input
        .threads
        .iter()
        .filter(|t| {
            !t.is_archived
                && t.side_chat_of_thread_id.is_none()
                && !is_hidden_lineage_child(t)
                && !hidden_bot_ids.contains(&t.id)
        })
        .cloned()
        .collect();

    let has_any_threads = !live.is_empty() || !running_bot_thread_ids.is_empty();

    if input.is_disjoint_scope {
        return PartitionLayout {
            has_any_threads,
            every_priority: Some(Vec::new()),
            ..PartitionLayout::default()
        };
    }

    let scoped_all: Vec<PartitionThreadInput> = live
        .iter()
        .filter(|thread| {
            if let Some(machine) = input.machine_id.as_deref()
                && thread.machine_id != machine
            {
                return false;
            }
            if let Some(project) = input.project_key.as_deref()
                && !matches_project_filter(thread, project)
            {
                return !searching
                    && input.keep_cross_project_active_work
                    && is_active_thread_work(thread);
            }
            true
        })
        .cloned()
        .collect();

    let scoped = if !searching && let Some(page_one_limit) = input.page_one_limit {
        retain_page_one_needs_you_and_running(&scoped_all, page_one_limit, false)
    } else {
        scoped_all
    };

    if searching {
        return build_search_layout(&scoped, query, input, has_any_threads);
    }

    // Cross-machine / cross-project launch join so parent counts and lifts stay complete.
    let (listed, joined_ids) = join_foldable_descendants(
        &scoped,
        &live,
        &input.threads,
        input.machine_id.is_some() || input.project_key.is_some(),
    );

    let mut fold = fold_partition_children(&listed, &input.threads, input.now_ms);
    let listed_by_id: HashMap<&str, &PartitionThreadInput> =
        listed.iter().map(|t| (t.id.as_str(), t)).collect();

    // Elide job-backed roots FIRST (only `kept_job_row_ids` keep an existing row — opening a
    // hidden job thread from its job sheet must not create one) and clear parent links for
    // promoted children BEFORE filtering out cross-machine joined children and resolving
    // on-screen roots (`ThreadListPartition.swift:159-170`, `ExternalJobPlaces.swift:58-61`).
    let after_jobs = without_job_threads(
        &fold.root_ids,
        &mut fold.children_by_parent_id,
        &mut fold.parent_by_child_id,
        &listed_by_id,
        input.shows_jobs && input.project_key.is_none(),
        &input.kept_job_row_ids,
    );

    // Filter out joined descendants (including any promoted from a hidden job root) that
    // escaped to top-level (they belong to another scope) and any hidden lineage child.
    let root_ids: Vec<String> = after_jobs
        .into_iter()
        .filter(|id| {
            if !joined_ids.is_empty() && joined_ids.contains(id.as_str()) {
                return false;
            }
            listed_by_id
                .get(id.as_str())
                .is_some_and(|t| !is_hidden_lineage_child(t))
        })
        .collect();

    let mut on_screen_roots = input.on_screen_thread_ids.clone();
    if let Some(sel) = input.selected_thread_id.as_deref() {
        on_screen_roots.insert(sel.to_owned());
    }
    let resolved_on_screen_roots: BTreeSet<String> = on_screen_roots
        .iter()
        .map(|id| {
            let ancestors = ancestor_ids(Some(id.as_str()), &fold.parent_by_child_id);
            ancestors.last().cloned().unwrap_or_else(|| id.clone())
        })
        .collect();

    let roots: Vec<&PartitionThreadInput> = root_ids
        .iter()
        .filter_map(|id| listed_by_id.get(id.as_str()).copied())
        .collect();

    // Effective lift combines loaded fold lift, host group lift, and rollup lift.
    let mut effective_lift_by_id: HashMap<String, LaunchLift> = HashMap::new();
    for &root in &roots {
        let host_group_lift = root.host_group_counts.and_then(|g| {
            if g.needs_you > 0 {
                // The host counts who waits, not for what. "Approval" would claim more than it said (iOS `LaunchedGroupCounts.lift`).
                Some(LaunchLift::Input)
            } else if g.running > 0 {
                Some(LaunchLift::Working)
            } else if g.unread > 0 {
                Some(LaunchLift::Unseen)
            } else {
                None
            }
        });
        let loaded_lift = more_urgent_launch_lift(
            fold.lift_by_parent_id.get(&root.id).copied(),
            host_group_lift,
        );
        let rollup_l = input.launcher_rollups.get(&root.id).and_then(|r| {
            let unfolded = if r.includes_pinned_or_detached {
                fold.unfolded_by_parent_id.get(&root.id)
            } else {
                fold.unfolded_escaped_by_parent_id.get(&root.id)
            };
            rollup_lift(Some(r), unfolded)
        });
        if let Some(lift) = more_urgent_launch_lift(loaded_lift, rollup_l) {
            effective_lift_by_id.insert(root.id.clone(), lift);
        }
    }

    let mut priority_raw: Vec<(u8, usize, &PartitionThreadInput)> = Vec::new();
    let mut pinned_raw: Vec<&PartitionThreadInput> = Vec::new();
    let mut active_raw: Vec<&PartitionThreadInput> = Vec::new();
    let mut working_raw: Vec<&PartitionThreadInput> = Vec::new();
    let mut snoozed_raw: Vec<(usize, &PartitionThreadInput)> = Vec::new();
    let mut settled_raw: Vec<&PartitionThreadInput> = Vec::new();

    for (offset, &thread) in roots.iter().enumerate() {
        let snoozed = effective_snoozed(thread, input.now_ms);
        if snoozed {
            snoozed_raw.push((offset, thread));
            continue;
        }
        // Web `ThreadSidebarProjectsView.tsx`: every non-snoozed pinned root shows once in Pinned
        // at the top, keeping its own status/badges.
        if thread.is_pinned {
            pinned_raw.push(thread);
            continue;
        }
        let settled = effective_settled(thread);
        let scope_key = canonical_scope_key(&thread.machine_id, &thread.id);
        let held_settled = lookup_priority_hold(&input.priority_holds, thread, &scope_key);
        let released = is_priority_released(&input.priority_releases, thread, &scope_key);
        let own_rank = resolve_priority_rank(thread, settled, held_settled, released);
        let lift = effective_lift_by_id.get(&thread.id).copied();
        if let Some(rank) = lifted_priority_rank(own_rank, lift) {
            priority_raw.push((rank, offset, thread));
            continue;
        }
        if settled {
            settled_raw.push(thread);
            continue;
        }
        if input.preferences.working_shelf_enabled && thread.is_working {
            working_raw.push(thread);
            continue;
        }
        let is_idle = !matches!(
            thread.status,
            PartitionThreadStatus::Working
                | PartitionThreadStatus::Waiting
                | PartitionThreadStatus::Request
        ) && !thread.is_working
            && !thread.is_waiting
            && !thread.has_queued_send;
        if thread.supports_settlement && is_idle && !thread.is_kept_active {
            settled_raw.push(thread);
        } else {
            active_raw.push(thread);
        }
    }

    let ordered_priority_ranked = sort_priority_threads(priority_raw);
    let ordered_priority: Vec<&PartitionThreadInput> =
        ordered_priority_ranked.iter().map(|(_, t)| *t).collect();
    let ordered_pinned = sort_pinned_threads(pinned_raw);
    let ordered_active = sort_active_threads(active_raw);
    let ordered_working = working_raw;
    snoozed_raw.sort_by(|(loff, lt), (roff, rt)| {
        lt.snoozed_until_ms
            .unwrap_or(i64::MAX)
            .cmp(&rt.snoozed_until_ms.unwrap_or(i64::MAX))
            .then_with(|| loff.cmp(roff))
    });
    let ordered_snoozed: Vec<&PartitionThreadInput> =
        snoozed_raw.into_iter().map(|(_, t)| t).collect();
    let ordered_settled = order_settled(settled_raw, input.preferences.sort);

    // Compute paging window (Settled limit + legacy non-settlement idle window).
    let root_position: HashMap<&str, usize> = roots
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i))
        .collect();
    let is_ordinary = |t: &PartitionThreadInput| -> bool {
        let lift = effective_lift_by_id.get(&t.id).copied();
        let active_work = is_active_thread_work(t)
            || matches!(
                lift,
                Some(LaunchLift::Approval | LaunchLift::Input | LaunchLift::Working)
            );
        !t.is_pinned && !active_work && !t.has_queued_send
    };

    let limit = input.page_limit as usize;
    let mut idle_candidates: Vec<&PartitionThreadInput> = ordered_priority_ranked
        .iter()
        .filter(|(rank, _)| *rank == 2)
        .map(|(_, t)| *t)
        .chain(ordered_active.iter().copied())
        .filter(|t| is_ordinary(t))
        .collect();
    let idle_count = u32::try_from(idle_candidates.len()).unwrap_or(u32::MAX);

    let mut non_settle_idle: Vec<&PartitionThreadInput> = idle_candidates
        .drain(..)
        .filter(|t| !t.supports_settlement)
        .collect();
    non_settle_idle.sort_by_key(|t| {
        root_position
            .get(t.id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
    let hidden_idle_ids: HashSet<&str> = non_settle_idle
        .iter()
        .skip(limit)
        .filter(|t| !resolved_on_screen_roots.contains(&t.id))
        .map(|t| t.id.as_str())
        .collect();
    let hidden_idle_count = u32::try_from(hidden_idle_ids.len()).unwrap_or(u32::MAX);

    let settled_ordinary: Vec<&PartitionThreadInput> = ordered_settled
        .iter()
        .copied()
        .filter(|t| is_ordinary(t))
        .collect();
    let hidden_settled_if_expanded: HashSet<&str> = settled_ordinary
        .iter()
        .skip(limit)
        .filter(|t| !resolved_on_screen_roots.contains(&t.id))
        .map(|t| t.id.as_str())
        .collect();
    let hidden_settled_count = if input.preferences.settled_shelf_expanded {
        u32::try_from(hidden_settled_if_expanded.len()).unwrap_or(u32::MAX)
    } else {
        u32::try_from(ordered_settled.len().saturating_sub(limit)).unwrap_or(u32::MAX)
    };

    let paged_settled: Vec<&PartitionThreadInput> = if input.preferences.settled_shelf_expanded {
        ordered_settled
            .iter()
            .copied()
            .filter(|t| !hidden_settled_if_expanded.contains(t.id.as_str()))
            .collect()
    } else {
        ordered_settled
            .iter()
            .copied()
            .filter(|t| resolved_on_screen_roots.contains(&t.id))
            .collect()
    };

    let visible_working: Vec<&PartitionThreadInput> = if input.preferences.working_shelf_expanded {
        ordered_working.clone()
    } else {
        ordered_working
            .iter()
            .copied()
            .filter(|t| resolved_on_screen_roots.contains(&t.id))
            .collect()
    };
    let visible_snoozed: Vec<&PartitionThreadInput> = if input.preferences.snoozed_shelf_expanded {
        ordered_snoozed.clone()
    } else {
        ordered_snoozed
            .iter()
            .copied()
            .filter(|t| resolved_on_screen_roots.contains(&t.id))
            .collect()
    };
    let window_active: Vec<&PartitionThreadInput> = ordered_active
        .iter()
        .copied()
        .filter(|t| !hidden_idle_ids.contains(t.id.as_str()))
        .collect();
    let window_priority: Vec<&PartitionThreadInput> = ordered_priority
        .iter()
        .copied()
        .filter(|t| !hidden_idle_ids.contains(t.id.as_str()))
        .collect();

    // Project view blocks (when `project_view` is active and has project metadata).
    let quiet_ids: HashSet<&str> = ordered_settled.iter().map(|t| t.id.as_str()).collect();
    let projects_built = input.project_view.as_ref().and_then(|pv| {
        let project_threads: Vec<_> = ordered_priority
            .iter()
            .chain(ordered_active.iter())
            .chain(ordered_working.iter())
            .chain(ordered_settled.iter())
            .copied()
            .map(|t| {
                let lift = effective_lift_by_id.get(&t.id).copied();
                let own_rank = resolve_priority_rank(t, effective_settled(t), None, true);
                let lifted = lifted_priority_rank(own_rank, lift);
                project_view_thread(t, lifted, lift, quiet_ids.contains(t.id.as_str()))
            })
            .collect();
        build_project_blocks(
            input,
            pv,
            &project_threads,
            &ordered_pinned,
            &ordered_snoozed,
            &resolved_on_screen_roots,
        )
    });

    let rank_by_id: HashMap<&str, u8> = ordered_priority_ranked
        .iter()
        .map(|(rank, t)| (t.id.as_str(), *rank))
        .collect();
    let launch_groups: Vec<PartitionLaunchGroup> = listed
        .iter()
        .filter_map(|thread| {
            let child_ids = fold
                .children_by_parent_id
                .get(&thread.id)
                .cloned()
                .unwrap_or_default();
            let children: Vec<&PartitionThreadInput> = child_ids
                .iter()
                .filter_map(|id| listed_by_id.get(id.as_str()).copied())
                .collect();
            let counts = summarize_launcher_group_counts(
                thread,
                &children,
                &fold.state_by_id,
                input.launcher_rollups.get(&thread.id),
                fold.unfolded_by_parent_id.get(&thread.id),
                fold.unfolded_escaped_by_parent_id.get(&thread.id),
                input.launch_pages.get(&thread.id),
            );
            (counts.total > 0).then(|| PartitionLaunchGroup {
                parent_id: thread.id.clone(),
                machine_id: thread.machine_id.clone(),
                counts,
                child_ids,
            })
        })
        .collect();
    let group_by_id: HashMap<&str, &PartitionLaunchGroup> = launch_groups
        .iter()
        .map(|group| (group.parent_id.as_str(), group))
        .collect();

    let append_row = |thread: &PartitionThreadInput,
                      section: PartitionSectionKind,
                      variant: PartitionRowVariant,
                      snoozed: bool,
                      pinned: bool,
                      move_index: Option<(usize, usize)>,
                      items: &mut Vec<PartitionListItem>| {
        let group = group_by_id.get(thread.id.as_str()).copied();
        let lift = effective_lift_by_id.get(&thread.id).copied();
        let effective_status = lift_thread_status(thread.status, lift);
        let (can_move_up, can_move_down) =
            move_index.map_or((false, false), |(idx, len)| (idx > 0, idx + 1 < len));
        items.push(PartitionListItem::Row(PartitionRowModel {
            thread_id: thread.id.clone(),
            section,
            variant,
            effective_status,
            snoozed,
            pinned,
            settled: effective_settled(thread),
            is_unread: is_thread_unread(thread) || lift == Some(LaunchLift::Unseen),
            can_move_up,
            can_move_down,
            depth: 0,
            lift,
            has_launch_group: group.is_some(),
            priority_rank: rank_by_id.get(thread.id.as_str()).copied(),
        }));
        if let Some(group) = group {
            items.push(PartitionListItem::LaunchGroup(PartitionLaunchGroupRow {
                parent_id: thread.id.clone(),
                machine_id: thread.machine_id.clone(),
                counts: group.counts,
            }));
        }
    };

    let (mark_all_read_plan, clear_read_plan) = build_priority_read_plans(
        &ordered_priority,
        &fold.children_by_parent_id,
        &effective_lift_by_id,
        &listed_by_id,
    );

    let mut items: Vec<PartitionListItem> = Vec::with_capacity(roots.len() + 12);

    // 1. Pinned section at top.
    if !ordered_pinned.is_empty() {
        items.push(PartitionListItem::PinnedHeader {
            count: u32::try_from(ordered_pinned.len()).unwrap_or(u32::MAX),
        });
        for (idx, &thread) in ordered_pinned.iter().enumerate() {
            append_row(
                thread,
                PartitionSectionKind::Pinned,
                PartitionRowVariant::Card,
                false,
                true,
                Some((idx, ordered_pinned.len())),
                &mut items,
            );
        }
    }

    // 2. Collapsible `> Bots · N running` fold above Priority.
    if !running_bot_thread_ids.is_empty() {
        items.push(PartitionListItem::BotsFoldHeader(PartitionBotsFoldHeader {
            count: u32::try_from(running_bot_thread_ids.len()).unwrap_or(u32::MAX),
            running_thread_ids: running_bot_thread_ids
                .iter()
                .take(BOTS_FOLD_MAX_DOTS)
                .cloned()
                .collect(),
            expanded: input.bots_fold_expanded,
        }));
        if input.bots_fold_expanded {
            for bot_thread_id in &running_bot_thread_ids {
                let resolved = resolve_dispatching_bot(bot_thread_id, &bot_views, &input.bots);
                items.push(PartitionListItem::BotsFoldRow(PartitionBotsFoldRow {
                    thread_id: bot_thread_id.clone(),
                    exact_bot_id: resolved.exact_bot_id,
                    resolved_bot_id: resolved.resolved_bot_id,
                    resolved_bot_machine_id: resolved.resolved_bot_machine_id,
                    bot_name: resolved.bot_name,
                }));
            }
        }
    }

    // 3. Project blocks OR standard Priority + Active + Working + Settled shelves.
    let projects_state = if let Some((blocks, state)) = projects_built {
        for block in blocks {
            items.push(PartitionListItem::ProjectHeader(block.header));
            for row in block.rows {
                let variant = if row.is_busy || row.counts.unread > 0 {
                    PartitionRowVariant::Card
                } else {
                    PartitionRowVariant::Slim
                };
                let section = if row.is_busy {
                    PartitionSectionKind::Active
                } else {
                    PartitionSectionKind::Settled
                };
                append_row(row.thread, section, variant, false, false, None, &mut items);
            }
            if let Some(more) = block.more {
                items.push(PartitionListItem::ProjectMore(more));
            }
        }
        Some(state)
    } else {
        if !window_priority.is_empty() {
            items.push(PartitionListItem::PriorityHeader {
                count: u32::try_from(window_priority.len()).unwrap_or(u32::MAX),
                can_mark_all_read: mark_all_read_plan.has_reads(),
                can_clear_read: clear_read_plan.has_reads()
                    || !clear_read_plan.release_keys.is_empty(),
            });
            for &thread in &window_priority {
                append_row(
                    thread,
                    PartitionSectionKind::Priority,
                    PartitionRowVariant::Card,
                    false,
                    false,
                    None,
                    &mut items,
                );
            }
        }
        if (!ordered_pinned.is_empty() || !window_priority.is_empty()) && !window_active.is_empty()
        {
            items.push(PartitionListItem::ThreadsDivider);
        }
        for (idx, &thread) in window_active.iter().enumerate() {
            append_row(
                thread,
                PartitionSectionKind::Active,
                PartitionRowVariant::Card,
                false,
                false,
                Some((idx, window_active.len())),
                &mut items,
            );
        }
        if !ordered_working.is_empty() {
            items.push(PartitionListItem::ShelfHeader {
                shelf: PartitionShelfKind::Working,
                count: u32::try_from(ordered_working.len()).unwrap_or(u32::MAX),
                expanded: input.preferences.working_shelf_expanded,
            });
            for &thread in &visible_working {
                append_row(
                    thread,
                    PartitionSectionKind::Working,
                    PartitionRowVariant::Card,
                    false,
                    false,
                    None,
                    &mut items,
                );
            }
        }
        if !ordered_settled.is_empty() {
            items.push(PartitionListItem::ShelfHeader {
                shelf: PartitionShelfKind::Settled,
                count: u32::try_from(ordered_settled.len()).unwrap_or(u32::MAX),
                expanded: input.preferences.settled_shelf_expanded,
            });
            for &thread in &paged_settled {
                append_row(
                    thread,
                    PartitionSectionKind::Settled,
                    PartitionRowVariant::Slim,
                    false,
                    false,
                    None,
                    &mut items,
                );
            }
        }
        None
    };

    // 4. Snoozed shelf always last (both standard and project views).
    if !ordered_snoozed.is_empty() {
        items.push(PartitionListItem::ShelfHeader {
            shelf: PartitionShelfKind::Snoozed,
            count: u32::try_from(ordered_snoozed.len()).unwrap_or(u32::MAX),
            expanded: input.preferences.snoozed_shelf_expanded,
        });
        for &thread in &visible_snoozed {
            append_row(
                thread,
                PartitionSectionKind::Snoozed,
                PartitionRowVariant::Slim,
                true,
                false,
                None,
                &mut items,
            );
        }
    }

    let mut folded_unseen_by_parent_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if !fold.unseen_child_ids.is_empty() {
        for &thread in &ordered_priority {
            let unseen = collect_folded_unseen_ids(
                &thread.id,
                &fold.children_by_parent_id,
                &fold.unseen_child_ids,
            );
            if !unseen.is_empty() {
                folded_unseen_by_parent_id.insert(thread.id.clone(), unseen);
            }
        }
    }

    let priority_thread_ids: Vec<String> = if projects_state.is_none() {
        window_priority.iter().map(|t| t.id.clone()).collect()
    } else {
        Vec::new()
    };
    let every_priority = projects_state.is_none().then(|| {
        ordered_priority
            .iter()
            .map(|t| PartitionPriorityRoot {
                thread_id: t.id.clone(),
                scope_key: canonical_scope_key(&t.machine_id, &t.id),
                settled: effective_settled(t),
            })
            .collect()
    });

    PartitionLayout {
        items,
        priority_thread_ids,
        every_priority,
        launch_groups,
        working_count: u32::try_from(ordered_working.len()).unwrap_or(u32::MAX),
        snoozed_count: u32::try_from(ordered_snoozed.len()).unwrap_or(u32::MAX),
        settled_count: u32::try_from(ordered_settled.len()).unwrap_or(u32::MAX),
        hidden_settled_count,
        hidden_idle_count,
        idle_count,
        has_any_threads,
        running_bot_thread_ids,
        folded_unseen_by_parent_id,
        children_by_parent_id: fold.children_by_parent_id,
        parent_by_child_id: fold.parent_by_child_id,
        lift_by_parent_id: effective_lift_by_id.into_iter().collect(),
        mark_all_read_plan,
        clear_read_plan,
        projects_state,
    }
}

fn build_search_layout(
    scoped: &[PartitionThreadInput],
    query: &str,
    input: &PartitionInput,
    has_any_threads: bool,
) -> PartitionLayout {
    let ranked = rank_search_threads(scoped, query, input.keeps_unmatched_search_rows);
    let items: Vec<PartitionListItem> = ranked
        .into_iter()
        .map(|thread| {
            let snoozed = effective_snoozed(thread, input.now_ms);
            let settled = effective_settled(thread);
            let slim = snoozed || settled;
            let pinned = thread.is_pinned && !slim;
            let section = if snoozed {
                PartitionSectionKind::Snoozed
            } else if settled {
                PartitionSectionKind::Settled
            } else if pinned {
                PartitionSectionKind::Pinned
            } else {
                PartitionSectionKind::Active
            };
            PartitionListItem::Row(PartitionRowModel {
                thread_id: thread.id.clone(),
                section,
                variant: if slim {
                    PartitionRowVariant::Slim
                } else {
                    PartitionRowVariant::Card
                },
                effective_status: thread.status,
                snoozed,
                pinned,
                settled,
                is_unread: is_thread_unread(thread),
                can_move_up: false,
                can_move_down: false,
                depth: 0,
                lift: None,
                has_launch_group: false,
                priority_rank: None,
            })
        })
        .collect();

    PartitionLayout {
        items,
        has_any_threads,
        ..PartitionLayout::default()
    }
}
