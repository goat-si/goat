use std::collections::{BTreeMap, BTreeSet};

use super::bot_visibility::{BotLaunchOrigin, BotRosterEntry};
use super::partition::partition_thread_list_v2;
use super::partition_launch_counts::resolve_launcher_child_counts;
use super::partition_launch_joins::{
    collect_foldable_ancestor_ids, collect_foldable_descendant_ids,
};
use super::partition_models::{
    LaunchPageMetadata, LauncherCountRollup, PartitionFillGroupKind, PartitionFillState,
    PartitionInput, PartitionJobPlacement, PartitionListItem, PartitionProjectFillGroup,
    PartitionProjectViewInput, PartitionRowVariant, PartitionSectionKind, PartitionShelfKind,
    PartitionThreadInput, PartitionThreadStatus,
};
use super::partition_rank::{
    lifted_priority_rank, rank_search_threads, resolve_priority_rank,
    retain_page_one_needs_you_and_running, sort_active_threads, sort_pinned_threads,
};
use super::summary::GroupCounts;
use super::thread_order::ThreadOrder;
use crate::composer_subagent::{LaunchLift, OrganizedParentMode};
use crate::domains::project_sections::SectionProject;

fn base_thread(id: &str, machine: &str) -> PartitionThreadInput {
    PartitionThreadInput {
        id: id.to_owned(),
        machine_id: machine.to_owned(),
        machine_name: machine.to_owned(),
        title: id.to_owned(),
        supports_snooze: true,
        supports_settlement: true,
        can_operate: true,
        ..PartitionThreadInput::default()
    }
}

fn row_ids(items: &[PartitionListItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|i| match i {
            PartitionListItem::Row(r) => Some(r.thread_id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn priority_rank_respects_holds_releases_and_remote_delegated_exemption() {
    let mut remote = base_thread("m2::task1", "m2");
    remote.status = PartitionThreadStatus::Working;
    remote.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "coord".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: Some("delegate_task".to_owned()),
        work_kind: None,
    });
    // Remote delegate_task child is NOT ranked for working, only for approval/input.
    assert_eq!(resolve_priority_rank(&remote, false, None, false), None);
    remote.status = PartitionThreadStatus::Approval;
    assert_eq!(resolve_priority_rank(&remote, false, None, false), Some(0));

    // Held settled state keeps rank 2 unless released or settled changed.
    let plain = base_thread("m1::t1", "m1");
    assert_eq!(
        resolve_priority_rank(&plain, false, Some(false), false),
        Some(2)
    );
    assert_eq!(
        resolve_priority_rank(&plain, true, Some(false), false),
        None
    );
    assert_eq!(
        resolve_priority_rank(&plain, false, Some(false), true),
        None
    );

    // Lifted priority rank precedence.
    assert_eq!(
        lifted_priority_rank(Some(2), Some(LaunchLift::Working)),
        Some(1)
    );
    assert_eq!(
        lifted_priority_rank(Some(1), Some(LaunchLift::Approval)),
        Some(0)
    );
    assert_eq!(
        lifted_priority_rank(None, Some(LaunchLift::Unseen)),
        Some(2)
    );
}

#[test]
fn section_precedence_pins_above_priority_snoozed_beats_pinned_and_idle_settles() {
    let mut snoozed_pin = base_thread("m1::snoozed_pin", "m1");
    snoozed_pin.is_pinned = true;
    snoozed_pin.snoozed_until_ms = Some(20_000);

    let mut pinned_approval = base_thread("m1::pinned_approval", "m1");
    pinned_approval.is_pinned = true;
    pinned_approval.status = PartitionThreadStatus::Approval;

    let mut prio_work = base_thread("m1::prio_work", "m1");
    prio_work.status = PartitionThreadStatus::Working;
    prio_work.last_prompt_at_ms = Some(1_000);

    let mut active_kept = base_thread("m1::active_kept", "m1");
    active_kept.is_kept_active = true;

    let idle_unset = base_thread("m1::idle_unset", "m1");

    let mut input = PartitionInput {
        threads: vec![
            snoozed_pin,
            pinned_approval,
            prio_work,
            active_kept,
            idle_unset,
        ],
        now_ms: 10_000,
        ..PartitionInput::default()
    };
    input.preferences.settled_shelf_expanded = true;
    input.preferences.snoozed_shelf_expanded = true;

    let layout = partition_thread_list_v2(&input);
    assert_eq!(layout.priority_thread_ids, vec!["m1::prio_work"]);
    assert_eq!(layout.snoozed_count, 1);
    assert_eq!(layout.settled_count, 1);
    assert_eq!(
        row_ids(&layout.items),
        vec![
            "m1::pinned_approval",
            "m1::prio_work",
            "m1::active_kept",
            "m1::idle_unset",
            "m1::snoozed_pin",
        ]
    );

    // Pinned row keeps its approval status badge.
    let pin_row = layout
        .items
        .iter()
        .find_map(|i| match i {
            PartitionListItem::Row(r) if r.thread_id == "m1::pinned_approval" => Some(r),
            _ => None,
        })
        .expect("pinned row");
    assert_eq!(pin_row.section, PartitionSectionKind::Pinned);
    assert_eq!(pin_row.effective_status, PartitionThreadStatus::Approval);
}

#[test]
fn launch_fold_handles_cycles_snoozed_escape_rollup_lift_and_cross_machine_join() {
    // 1. Cycle A <-> B keeps both as top-level roots.
    let mut cyc_a = base_thread("m1::cyc_a", "m1");
    cyc_a.is_kept_active = true;
    cyc_a.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "cyc_b".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });
    let mut cyc_b = base_thread("m1::cyc_b", "m1");
    cyc_b.is_kept_active = true;
    cyc_b.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "cyc_a".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });

    // 2. Snoozed launcher: running child escapes to top-level Priority.
    let mut snoozed_parent = base_thread("m1::snoozed_p", "m1");
    snoozed_parent.snoozed_until_ms = Some(50_000);
    let mut live_child = base_thread("m1::live_c", "m1");
    live_child.status = PartitionThreadStatus::Working;
    live_child.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "snoozed_p".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });

    // 3. Coordinator on m1 with a folded child on m2 joined across machine filter!
    let mut coord = base_thread("m1::coord", "m1");
    coord.is_kept_active = true;
    let mut remote_kid = base_thread("m2::kid", "m2");
    remote_kid.unread_count = 1;
    remote_kid.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "coord".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });

    // 4. Rollup lift promotes quiet parent into Priority when unloaded child needs attention.
    let mut quiet_rollup = base_thread("m1::rollup_p", "m1");
    quiet_rollup.settled = true;

    let mut rollups = BTreeMap::new();
    rollups.insert(
        "m1::rollup_p".to_owned(),
        LauncherCountRollup::clamped(3, 1, 1, true),
    );

    let input = PartitionInput {
        threads: vec![
            cyc_a,
            cyc_b,
            snoozed_parent,
            live_child,
            coord,
            remote_kid,
            quiet_rollup,
        ],
        now_ms: 10_000,
        machine_id: Some("m1".to_owned()),
        launcher_rollups: rollups,
        ..PartitionInput::default()
    };

    let layout = partition_thread_list_v2(&input);
    // Both cycle nodes remain roots.
    assert!(!layout.parent_by_child_id.contains_key("m1::cyc_a"));
    assert!(!layout.parent_by_child_id.contains_key("m1::cyc_b"));
    // Live child escaped snoozed parent into Priority.
    assert!(!layout.parent_by_child_id.contains_key("m1::live_c"));
    assert!(
        layout
            .priority_thread_ids
            .contains(&"m1::live_c".to_owned())
    );
    // Cross-machine child folded under m1::coord and lifted it via Unseen!
    assert_eq!(
        layout.parent_by_child_id.get("m2::kid").map(String::as_str),
        Some("m1::coord")
    );
    assert_eq!(
        layout.lift_by_parent_id.get("m1::coord"),
        Some(&LaunchLift::Unseen)
    );
    assert!(layout.priority_thread_ids.contains(&"m1::coord".to_owned()));
    assert_eq!(
        layout.folded_unseen_by_parent_id.get("m1::coord"),
        Some(&vec!["m2::kid".to_owned()])
    );
    // Rollup lifted quiet_rollup into Priority with Approval.
    assert_eq!(
        layout.lift_by_parent_id.get("m1::rollup_p"),
        Some(&LaunchLift::Approval)
    );
    assert!(
        layout
            .priority_thread_ids
            .contains(&"m1::rollup_p".to_owned())
    );
}

#[test]
fn launch_pages_count_deduplication_matches_v1_and_v2_semantics() {
    // launch_pages/2 (cross-machine): host_total=10, unfolded=2 => effective=8; local=5 => unsent=min(4, 8-5)=3.
    let v2 = resolve_launcher_child_counts(5, 5, 4, Some(10), true, 2, 3);
    assert_eq!(v2.local_total, 5);
    assert_eq!(v2.host_unsent, 3);
    assert_eq!(v2.total_count, 8);

    // launch_pages/1 (same-machine): host_total=10, unfolded=0, unsent=4, same_machine_loaded=3, local=5 (2 remote).
    // same_machine_cached = min(5, max(3, 10-4=6)) = 5 -> host_unsent = min(4, 10-5=5) = 4 -> total = 9.
    let v1 = resolve_launcher_child_counts(5, 5, 4, Some(10), false, 0, 3);
    assert_eq!(v1.host_unsent, 4);
    assert_eq!(v1.total_count, 9);

    // Legacy host without host_total: local + unsent.
    let legacy = resolve_launcher_child_counts(2, 3, 4, None, false, 0, 2);
    assert_eq!(legacy.local_total, 3);
    assert_eq!(legacy.host_unsent, 4);
    assert_eq!(legacy.total_count, 7);
}

#[test]
fn external_job_hides_job_root_and_promotes_non_job_child_unless_on_screen() {
    let mut job_root = base_thread("m1::job_t", "m1");
    job_root.is_kept_active = true;
    job_root.job_placement = PartitionJobPlacement::HiddenBehindJob;

    let mut non_job_child = base_thread("m1::child_t", "m1");
    non_job_child.is_kept_active = true;
    non_job_child.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "job_t".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });

    let input = PartitionInput {
        threads: vec![job_root.clone(), non_job_child.clone()],
        shows_jobs: true,
        ..PartitionInput::default()
    };
    let layout = partition_thread_list_v2(&input);
    assert_eq!(row_ids(&layout.items), vec!["m1::child_t"]);

    // When job_t is on screen, it keeps its row and child_t stays folded beneath it.
    let input_open = PartitionInput {
        threads: vec![job_root, non_job_child],
        shows_jobs: true,
        on_screen_thread_ids: BTreeSet::from(["m1::job_t".to_owned()]),
        ..PartitionInput::default()
    };
    let layout_open = partition_thread_list_v2(&input_open);
    assert_eq!(row_ids(&layout_open.items), vec!["m1::job_t"]);
}

#[test]
fn selected_folded_child_keeps_outermost_root_visible_on_closed_shelves() {
    let mut settled_parent = base_thread("m1::p", "m1");
    settled_parent.settled = true;

    let mut settled_child = base_thread("m1::c", "m1");
    settled_child.settled = true;
    settled_child.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "p".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });

    let input = PartitionInput {
        threads: vec![settled_parent, settled_child],
        selected_thread_id: Some("m1::c".to_owned()),
        ..PartitionInput::default()
    };
    // Settled shelf is collapsed by default, yet m1::p stays visible because m1::c is selected!
    let layout = partition_thread_list_v2(&input);
    assert!(layout.items.iter().any(|i| matches!(
        i,
        PartitionListItem::ShelfHeader {
            shelf: PartitionShelfKind::Settled,
            expanded: false,
            ..
        }
    )));
    assert_eq!(row_ids(&layout.items), vec!["m1::p"]);
}

#[test]
fn project_view_blocks_auto_collapse_past_3_projects_and_30_threads_and_preserve_busy() {
    let mut projects = Vec::new();
    let mut threads = Vec::new();
    for p in 0..4 {
        let pid = format!("proj_{p}");
        projects.push(SectionProject {
            node_id: None,
            id: pid.clone(),
            title: format!("Project {p}"),
            workspace_root: format!("/repo/{pid}"),
            updated_ms: Some(10_000 - p as i64 * 100),
            ..SectionProject::default()
        });
        for t in 0..8 {
            let mut th = base_thread(&format!("m1::t_{p}_{t}"), "m1");
            th.project_id = pid.clone();
            th.project_name = format!("Project {p}");
            th.settled = true;
            th.updated_at_ms = Some(5_000 - (p * 10 + t) as i64);
            if p == 3 && t == 0 {
                // Busy thread in auto-collapsed 4th project still stays visible!
                th.settled = false;
                th.status = PartitionThreadStatus::Working;
            }
            threads.push(th);
        }
    }

    let fill_groups = vec![PartitionProjectFillGroup {
        host_id: "m1".to_owned(),
        node_id: None,
        group_key: "project:proj_0".to_owned(),
        machine_id: "m1".to_owned(),
        kind: PartitionFillGroupKind::Project,
        project_id: Some("proj_0".to_owned()),
        total: 25,
        state: PartitionFillState::Open,
        is_stale: false,
    }];

    let input = PartitionInput {
        threads,
        project_view: Some(PartitionProjectViewInput {
            home_id: Some("m1".to_owned()),
            projects,
            fill_groups,
            ..PartitionProjectViewInput::default()
        }),
        ..PartitionInput::default()
    };

    let layout = partition_thread_list_v2(&input);
    let state = layout.projects_state.as_ref().expect("project view active");
    assert_eq!(state.closed_keys.len(), 1);
    let headers: Vec<_> = layout
        .items
        .iter()
        .filter_map(|i| match i {
            PartitionListItem::ProjectHeader(h) => Some(h),
            _ => None,
        })
        .collect();
    assert_eq!(headers.len(), 4);
    assert!(headers[0].is_expanded);
    assert!(headers[0].is_at_least);
    assert_eq!(headers[0].count, 25);
    assert!(!headers[3].is_expanded);
    // Busy thread in collapsed 4th project is visible!
    assert!(row_ids(&layout.items).contains(&"m1::t_3_0".to_owned()));
    // Quiet threads in collapsed 4th project are hidden.
    assert!(!row_ids(&layout.items).contains(&"m1::t_3_1".to_owned()));
}

#[test]
fn search_ranking_tiers_pinned_active_sorting_and_r5_07_disjoint_scope() {
    let mut exact = base_thread("m1::exact", "m1");
    exact.title = "deploy".to_owned();
    exact.updated_at_ms = Some(100);

    let mut prefix = base_thread("m1::prefix", "m1");
    prefix.title = "deploy-prod".to_owned();
    prefix.updated_at_ms = Some(500);

    let mut sub = base_thread("m1::sub", "m1");
    sub.title = "fix deploy bug".to_owned();
    sub.updated_at_ms = Some(900);

    let mut msg = base_thread("m1::msg", "m1");
    msg.title = "unrelated".to_owned();
    msg.has_message_search_match = true;
    msg.settled = true;

    let search_pool = [msg.clone(), sub.clone(), prefix.clone(), exact.clone()];
    let ranked = rank_search_threads(&search_pool, "Deploy");
    let ids: Vec<&str> = ranked.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["m1::exact", "m1::prefix", "m1::sub", "m1::msg"]);

    // Full search partition returns flat list with slim variant for settled hits.
    let layout = partition_thread_list_v2(&PartitionInput {
        threads: vec![msg, sub, prefix, exact],
        search_query: "deploy".to_owned(),
        ..PartitionInput::default()
    });
    assert_eq!(
        row_ids(&layout.items),
        vec!["m1::exact", "m1::prefix", "m1::sub", "m1::msg"]
    );
    let last_row = match layout.items.last() {
        Some(PartitionListItem::Row(r)) => r,
        other => panic!("expected row, got {other:?}"),
    };
    assert_eq!(last_row.variant, PartitionRowVariant::Slim);

    // Disjoint scope returns strictly empty layout (R5-07).
    let disjoint = partition_thread_list_v2(&PartitionInput {
        threads: vec![base_thread("m1::a", "m1")],
        is_disjoint_scope: true,
        ..PartitionInput::default()
    });
    assert!(disjoint.items.is_empty());
    assert!(disjoint.has_any_threads);

    // Page-1 retention keeps older running & pinned threads.
    let mut old_run = base_thread("m1::old_run", "m1");
    old_run.status = PartitionThreadStatus::Working;
    old_run.updated_at_ms = Some(10);
    let mut recent = base_thread("m1::recent", "m1");
    recent.updated_at_ms = Some(1000);
    let kept = retain_page_one_needs_you_and_running(&[old_run, recent], 1, false);
    assert_eq!(kept.len(), 2);
}

#[test]
fn pinned_active_sort_and_priority_read_plans_and_fold_helpers() {
    let mut p_key_b = base_thread("m1::pb", "m1");
    p_key_b.pin_order_key = Some("m".to_owned());
    let mut p_key_a = base_thread("m1::pa", "m1");
    p_key_a.pin_order_key = Some("b".to_owned());
    let mut p_unkeyed_old = base_thread("m1::po", "m1");
    p_unkeyed_old.created_at_ms = Some(100);
    let mut p_unkeyed_new = base_thread("m1::pn", "m1");
    p_unkeyed_new.created_at_ms = Some(500);
    let sorted_pins = sort_pinned_threads(vec![&p_unkeyed_old, &p_key_b, &p_unkeyed_new, &p_key_a]);
    assert_eq!(
        sorted_pins
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["m1::pa", "m1::pb", "m1::pn", "m1::po"]
    );

    let mut a_arranged = base_thread("m1::aa", "m1");
    a_arranged.active_order_key = Some("mm".to_owned());
    let mut a_recent = base_thread("m1::ar", "m1");
    a_recent.last_prompt_at_ms = Some(9_000);
    let sorted_active = sort_active_threads(vec![&a_arranged, &a_recent]);
    // Implied key ("0...") sorts ahead of plain arranged key ("mm").
    assert_eq!(sorted_active[0].id, "m1::ar");

    // Priority read plans cover unread root, folded unread child, and host-counted group coordinator.
    let mut root = base_thread("m1::r1", "m1");
    root.unread_count = 1;
    root.host_group_counts = Some(GroupCounts {
        total: 4,
        running: 0,
        needs_you: 0,
        unread: 2,
    });
    let mut child = base_thread("m1::c1", "m1");
    child.unread_count = 1;
    child.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "r1".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });

    // Descendant & ancestor helper smoke tests.
    assert_eq!(
        collect_foldable_descendant_ids(&[root.clone()], &[child.clone()]),
        vec!["m1::c1"]
    );
    assert_eq!(
        collect_foldable_ancestor_ids(&[child.clone()], &[root.clone()], Some("m1")),
        vec!["m1::r1"]
    );

    let layout = partition_thread_list_v2(&PartitionInput {
        threads: vec![root, child],
        bots: vec![BotRosterEntry::default()],
        preferences: super::partition_models::PartitionShelfPreferences {
            sort: ThreadOrder::Created,
            ..Default::default()
        },
        launch_pages: BTreeMap::from([(
            "m1::r1".to_owned(),
            LaunchPageMetadata {
                parent_id: "m1::r1".to_owned(),
                machine_id: Some("m1".to_owned()),
                unsent: 2,
                host_total: Some(3),
                cross_machine_launch_children: true,
            },
        )]),
        ..PartitionInput::default()
    });
    assert_eq!(
        layout.mark_all_read_plan.mark_read_thread_ids,
        vec!["m1::r1", "m1::c1"]
    );
    assert_eq!(
        layout.mark_all_read_plan.group_coordinator_ids,
        vec!["m1::r1"]
    );
    assert_eq!(
        layout.clear_read_plan.mark_read_thread_ids,
        vec!["m1::r1", "m1::c1"]
    );

    // Ensure OrganizedParentMode::Detached stays top-level.
    let mut detached = base_thread("m1::det", "m1");
    detached.is_kept_active = true;
    detached.organized_parent_mode = OrganizedParentMode::Detached;
    detached.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "r1".to_owned(),
        environment_id: Some("m1".to_owned()),
        via: None,
        work_kind: None,
    });
    let det_layout = partition_thread_list_v2(&PartitionInput {
        threads: vec![base_thread("m1::r1", "m1"), detached],
        ..PartitionInput::default()
    });
    assert!(!det_layout.parent_by_child_id.contains_key("m1::det"));
}
