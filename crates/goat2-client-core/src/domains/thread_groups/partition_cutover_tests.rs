// discipline-allow: test-no-duplicate-sibling-file partition_tests.rs is near the 1,000 line cap and cannot take these cases
// discipline-allow: test-bloat-ratio the partitioner itself landed in #7870, these cases cover its use by both apps
//! What the iOS and Android lists need from the shared partitioner beyond the first version: whole Priority plans and
//! holds, groups of folded coordinators, project counts by group, and lookups that name a machine.

use super::bot_visibility::BotLaunchOrigin;
use super::bots_fold::{BotsFoldHoldEntry, bots_fold_hold_note};
use super::partition::partition_thread_list_v2;
use super::partition_launch_joins::resolve_parent_links;
use super::partition_models::{
    LaunchPageMetadata, PartitionFillGroupKind, PartitionFillState, PartitionInput,
    PartitionLayout, PartitionListItem, PartitionProjectFillGroup, PartitionProjectFilterKey,
    PartitionProjectHeader, PartitionProjectViewInput, PartitionSectionKind, PartitionThreadInput,
    PartitionThreadStatus,
};
use super::summary::GroupCounts;
use crate::domains::project_sections::SectionProject;

fn thread(id: &str) -> PartitionThreadInput {
    PartitionThreadInput {
        id: format!("m1::{id}"),
        machine_id: "m1".to_owned(),
        machine_name: "Mac".to_owned(),
        title: id.to_owned(),
        supports_snooze: true,
        supports_settlement: true,
        can_operate: true,
        is_kept_active: true,
        ..PartitionThreadInput::default()
    }
}

fn unread(id: &str) -> PartitionThreadInput {
    PartitionThreadInput {
        unread_count: 1,
        ..thread(id)
    }
}

fn started_by(launcher: &str, child: PartitionThreadInput) -> PartitionThreadInput {
    started_on(Some("m1"), launcher, child)
}

fn started_on(
    machine: Option<&str>,
    launcher: &str,
    child: PartitionThreadInput,
) -> PartitionThreadInput {
    PartitionThreadInput {
        launch_origin: Some(BotLaunchOrigin {
            kind: "launch".to_owned(),
            thread_id: launcher.to_owned(),
            environment_id: machine.map(str::to_owned),
            via: None,
            work_kind: None,
        }),
        ..child
    }
}

fn counted(unread: u64) -> Option<GroupCounts> {
    Some(GroupCounts {
        total: 5,
        running: 0,
        needs_you: 0,
        unread,
    })
}

fn build(threads: Vec<PartitionThreadInput>) -> PartitionLayout {
    partition_thread_list_v2(&PartitionInput {
        threads,
        ..PartitionInput::default()
    })
}

fn row_ids(layout: &PartitionLayout) -> Vec<&str> {
    layout
        .items
        .iter()
        .filter_map(|item| match item {
            PartitionListItem::Row(row) => Some(row.thread_id.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn plans_and_holds_cover_the_priority_rows_behind_show_more() {
    // A machine that cannot settle threads has a window of ordinary rows, so some of Priority is not drawn.
    let threads: Vec<_> = (0..25)
        .map(|n| PartitionThreadInput {
            supports_settlement: false,
            ..unread(&format!("t{n:02}"))
        })
        .collect();
    let layout = build(threads);
    assert_eq!(layout.priority_thread_ids.len(), 10);
    assert_eq!(layout.mark_all_read_plan.mark_read_thread_ids.len(), 25);
    assert_eq!(layout.clear_read_plan.release_keys.len(), 25);
    let every = layout.every_priority.expect("the list shows Priority");
    assert_eq!(every.len(), 25);
    assert_eq!(
        (every[0].thread_id.as_str(), every[0].scope_key.as_str()),
        ("m1::t00", "m1:t00")
    );
}

#[test]
fn a_search_and_the_project_view_leave_the_holds_alone() {
    let search = partition_thread_list_v2(&PartitionInput {
        threads: vec![unread("a")],
        search_query: "a".to_owned(),
        ..PartitionInput::default()
    });
    assert!(search.every_priority.is_none());
    let by_project = partition_thread_list_v2(&PartitionInput {
        threads: vec![unread("a")],
        project_view: Some(project_view(vec![], vec!["p"])),
        ..PartitionInput::default()
    });
    assert!(by_project.projects_state.is_some());
    assert!(by_project.every_priority.is_none());
}

#[test]
fn rows_carry_their_priority_rank() {
    let working = PartitionThreadInput {
        status: PartitionThreadStatus::Working,
        ..thread("working")
    };
    let layout = build(vec![unread("news"), working, thread("idle")]);
    let ranks: Vec<_> = layout
        .items
        .iter()
        .filter_map(|item| match item {
            PartitionListItem::Row(row) => Some((row.thread_id.as_str(), row.priority_rank)),
            _ => None,
        })
        .collect();
    assert_eq!(
        ranks,
        vec![
            ("m1::working", Some(1)),
            ("m1::news", Some(2)),
            ("m1::idle", None)
        ]
    );
}

#[test]
fn a_folded_coordinator_has_its_own_group() {
    let layout = build(vec![
        thread("root"),
        started_by("root", thread("middle")),
        started_by("middle", thread("leaf")),
    ]);
    assert_eq!(row_ids(&layout), vec!["m1::root"]);
    let groups: Vec<_> = layout
        .launch_groups
        .iter()
        .map(|g| (g.parent_id.as_str(), g.counts.total, g.child_ids.clone()))
        .collect();
    assert_eq!(
        groups,
        vec![
            ("m1::root", 1, vec!["m1::middle".to_owned()]),
            ("m1::middle", 1, vec!["m1::leaf".to_owned()]),
        ]
    );
}

#[test]
fn a_group_read_takes_the_children_out_of_the_single_reads() {
    let lead = PartitionThreadInput {
        host_group_counts: counted(2),
        ..thread("lead")
    };
    let layout = build(vec![lead, started_by("lead", unread("child"))]);
    for plan in [&layout.mark_all_read_plan, &layout.clear_read_plan] {
        assert!(plan.mark_read_thread_ids.is_empty());
        assert_eq!(plan.groups.len(), 1);
        assert_eq!(plan.groups[0].coordinator_id, "m1::lead");
        assert_eq!(plan.groups[0].unseen_child_ids, vec!["m1::child"]);
        assert_eq!(plan.release_keys, vec!["m1:lead"]);
        assert_eq!(plan.row_key_by_thread_id["m1::child"], "m1:lead");
    }
}

#[test]
fn a_woken_child_is_read_and_a_nested_group_releases_its_row() {
    let woke = PartitionThreadInput {
        is_woke: true,
        ..thread("woke")
    };
    let layout = build(vec![thread("root"), started_by("root", woke)]);
    assert_eq!(layout.priority_thread_ids, vec!["m1::root"]);
    assert_eq!(
        layout.mark_all_read_plan.mark_read_thread_ids,
        vec!["m1::woke"]
    );

    let middle = PartitionThreadInput {
        host_group_counts: counted(1),
        ..unread("middle")
    };
    let nested = build(vec![thread("root"), started_by("root", middle)]);
    assert_eq!(nested.mark_all_read_plan.release_keys, vec!["m1:root"]);
}

#[test]
fn a_thread_that_only_keeps_reads_is_read_alone_and_never_as_a_group() {
    let away = PartitionThreadInput {
        can_operate: false,
        keeps_reads: true,
        host_group_counts: counted(3),
        ..unread("away")
    };
    let refused = PartitionThreadInput {
        can_operate: false,
        ..unread("refused")
    };
    let plan = build(vec![away, refused]).mark_all_read_plan;
    assert_eq!(plan.mark_read_thread_ids, vec!["m1::away"]);
    assert!(plan.groups.is_empty());
    assert_eq!(plan.release_keys, vec!["m1:away"]);
}

#[test]
fn clear_read_keeps_a_running_row_and_reads_what_it_started() {
    let running = PartitionThreadInput {
        status: PartitionThreadStatus::Working,
        ..unread("running")
    };
    let layout = build(vec![running, started_by("running", unread("child"))]);
    assert_eq!(
        layout.clear_read_plan.mark_read_thread_ids,
        vec!["m1::child"]
    );
    assert!(layout.clear_read_plan.release_keys.is_empty());
}

#[test]
fn the_divider_stays_above_active_rows_while_settled_threads_exist() {
    let settled = PartitionThreadInput {
        settled: true,
        ..thread("settled")
    };
    let layout = build(vec![unread("news"), thread("active"), settled]);
    assert!(layout.items.contains(&PartitionListItem::ThreadsDivider));
}

#[test]
fn an_open_request_stays_active_and_counts_as_needs_you_in_a_group() {
    let request = PartitionThreadInput {
        status: PartitionThreadStatus::Request,
        is_kept_active: false,
        ..thread("request")
    };
    let layout = build(vec![request.clone()]);
    assert!(layout.items.iter().any(|item| matches!(
        item,
        PartitionListItem::Row(row) if row.section == PartitionSectionKind::Active
    )));
    let grouped = build(vec![thread("root"), started_by("root", request)]);
    assert_eq!(grouped.launch_groups[0].counts.needs_you, 1);
}

#[test]
fn a_named_launcher_machine_is_the_only_one_searched() {
    let elsewhere = PartitionThreadInput {
        id: "m2::boss".to_owned(),
        machine_id: "m2".to_owned(),
        ..thread("boss")
    };
    let named = build(vec![
        elsewhere.clone(),
        started_on(Some("m9"), "boss", thread("child")),
    ]);
    assert!(named.parent_by_child_id.is_empty());
    let unnamed = build(vec![elsewhere, started_on(None, "boss", thread("child"))]);
    assert_eq!(unnamed.parent_by_child_id["m1::child"], "m2::boss");
}

#[test]
fn parent_links_match_the_fold_for_loaded_threads() {
    let archived = PartitionThreadInput {
        is_archived: true,
        ..thread("gone")
    };
    let threads = vec![
        thread("root"),
        started_by("root", thread("child")),
        archived,
        started_by("gone", thread("orphan")),
    ];
    assert_eq!(
        resolve_parent_links(&threads),
        vec![("m1::child".to_owned(), "m1::root".to_owned())]
    );
}

#[test]
fn a_launch_page_keeps_the_hosts_running_and_needs_you_counts() {
    let lead = PartitionThreadInput {
        host_children_total: 6,
        host_children_running: 2,
        host_children_needs_you: 1,
        ..thread("lead")
    };
    let page = LaunchPageMetadata {
        parent_id: lead.id.clone(),
        unsent: 6,
        host_total: Some(6),
        ..LaunchPageMetadata::default()
    };
    let layout = partition_thread_list_v2(&PartitionInput {
        launch_pages: [(lead.id.clone(), page)].into(),
        threads: vec![lead],
        ..PartitionInput::default()
    });
    let counts = layout.launch_groups[0].counts;
    assert_eq!((counts.total, counts.running, counts.needs_you), (6, 2, 1));
}

#[test]
fn a_row_without_a_prompt_or_creation_time_comes_last() {
    let undated = PartitionThreadInput {
        updated_at_ms: Some(9_000),
        ..unread("undated")
    };
    let dated = PartitionThreadInput {
        created_at_ms: Some(1),
        ..unread("dated")
    };
    let layout = build(vec![undated, dated]);
    assert_eq!(layout.priority_thread_ids, vec!["m1::dated", "m1::undated"]);
}

#[test]
fn a_clock_that_was_set_back_ends_a_bots_hold() {
    let held = vec![BotsFoldHoldEntry {
        thread_id: "b".to_owned(),
        hold_until_ms: Some(100_000),
    }];
    assert_eq!(bots_fold_hold_note(&held, &[], 98_000, 2_500).len(), 1);
    assert!(bots_fold_hold_note(&held, &[], 1_000, 2_500).is_empty());
}

#[test]
fn search_rows_without_a_match_stay_only_on_request() {
    let search = |keeps_unmatched_search_rows| {
        let layout = partition_thread_list_v2(&PartitionInput {
            threads: vec![thread("other"), thread("deploy")],
            search_query: "deploy".to_owned(),
            keeps_unmatched_search_rows,
            ..PartitionInput::default()
        });
        row_ids(&layout).len()
    };
    assert_eq!((search(true), search(false)), (2, 1));
}

fn project_view(
    fill_groups: Vec<PartitionProjectFillGroup>,
    project_ids: Vec<&str>,
) -> PartitionProjectViewInput {
    PartitionProjectViewInput {
        home_id: Some("m1".to_owned()),
        projects: project_ids
            .into_iter()
            .map(|id| SectionProject {
                id: id.to_owned(),
                title: id.to_owned(),
                workspace_root: format!("/{id}"),
                ..SectionProject::default()
            })
            .collect(),
        fill_groups,
        ..PartitionProjectViewInput::default()
    }
}

fn fill(
    kind: PartitionFillGroupKind,
    key: &str,
    project_id: Option<&str>,
    total: u64,
    state: PartitionFillState,
) -> PartitionProjectFillGroup {
    PartitionProjectFillGroup {
        host_id: "m1".to_owned(),
        node_id: None,
        group_key: key.to_owned(),
        machine_id: "m1".to_owned(),
        kind,
        project_id: project_id.map(str::to_owned),
        total,
        state,
        is_stale: false,
    }
}

fn headers(input: PartitionInput) -> Vec<PartitionProjectHeader> {
    partition_thread_list_v2(&input)
        .items
        .into_iter()
        .filter_map(|item| match item {
            PartitionListItem::ProjectHeader(header) => Some(header),
            _ => None,
        })
        .collect()
}

#[test]
fn a_project_counts_its_group_and_the_rows_beside_it() {
    let in_project = |id: &str, group: &str| PartitionThreadInput {
        project_id: "p".to_owned(),
        group_key: Some(group.to_owned()),
        ..thread(id)
    };
    let found = headers(PartitionInput {
        threads: vec![in_project("own", "g:p"), in_project("left", "g:gone")],
        project_view: Some(project_view(
            vec![
                fill(
                    PartitionFillGroupKind::Project,
                    "g:p",
                    Some("p"),
                    7,
                    PartitionFillState::Open,
                ),
                fill(
                    PartitionFillGroupKind::OwnerMissing,
                    "g:gone",
                    None,
                    40,
                    PartitionFillState::Open,
                ),
            ],
            vec!["p"],
        )),
        ..PartitionInput::default()
    });
    // Seven in the project's group and the one of a deleted coordinator. The 40 of that coordinator span projects.
    assert_eq!((found[0].count, found[0].is_at_least), (8, true));
    assert_eq!(found[0].group_ids.len(), 2);
}

#[test]
fn threads_without_a_project_never_raise_a_count_and_leave_projects_open() {
    let in_project = PartitionThreadInput {
        project_id: "p".to_owned(),
        ..thread("a")
    };
    let view = |state| {
        headers(PartitionInput {
            threads: vec![in_project.clone(), thread("loose")],
            project_view: Some(project_view(
                vec![
                    fill(
                        PartitionFillGroupKind::Project,
                        "g:p",
                        Some("p"),
                        1,
                        PartitionFillState::Done,
                    ),
                    fill(PartitionFillGroupKind::Other, "g:other", None, 30, state),
                ],
                vec!["p"],
            )),
            ..PartitionInput::default()
        })
    };
    let open = view(PartitionFillState::Open);
    let counts: Vec<_> = open.iter().map(|h| (h.count, h.is_at_least)).collect();
    assert_eq!(counts, vec![(1, true), (1, true)]);
    assert!(
        view(PartitionFillState::Done)
            .iter()
            .all(|h| !h.is_at_least)
    );
}

#[test]
fn a_card_that_names_its_folder_does_not_join_a_project_of_the_same_name() {
    let elsewhere = PartitionThreadInput {
        project_name: "p".to_owned(),
        workspace_root: Some("/tmp/p".to_owned()),
        cwd: "/tmp/p".to_owned(),
        has_checkout_report: true,
        ..thread("elsewhere")
    };
    let saved = PartitionThreadInput {
        project_name: "p".to_owned(),
        ..thread("saved")
    };
    let found = headers(PartitionInput {
        threads: vec![elsewhere, saved],
        project_view: Some(project_view(vec![], vec!["p"])),
        ..PartitionInput::default()
    });
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|header| header.count == 1));
}

#[test]
fn a_filtered_project_without_a_listed_thread_stays() {
    let pinned = PartitionThreadInput {
        is_pinned: true,
        project_id: "p".to_owned(),
        project_filter_key: Some("project-path:m1:/p".to_owned()),
        ..thread("pinned")
    };
    let filtered = |project_filter_keys| {
        headers(PartitionInput {
            threads: vec![pinned.clone()],
            project_key: Some("project-path:m1:/p".to_owned()),
            project_view: Some(PartitionProjectViewInput {
                project_filter_keys,
                ..project_view(vec![], vec!["p", "q"])
            }),
            ..PartitionInput::default()
        })
        .len()
    };
    let key = PartitionProjectFilterKey {
        machine_id: "m1".to_owned(),
        project_id: "p".to_owned(),
        key: "project-path:m1:/p".to_owned(),
    };
    assert_eq!((filtered(vec![]), filtered(vec![key])), (0, 1));
}

#[test]
fn a_filter_key_decides_before_the_name() {
    let other = PartitionThreadInput {
        project_filter_key: Some("org/app".to_owned()),
        project_name: "app".to_owned(),
        ..thread("other")
    };
    let layout = partition_thread_list_v2(&PartitionInput {
        threads: vec![other],
        project_key: Some("app".to_owned()),
        ..PartitionInput::default()
    });
    assert!(row_ids(&layout).is_empty());
}

#[test]
fn a_hosts_own_counts_lift_a_coordinator_without_naming_an_approval() {
    let lead = |needs_you, unread| PartitionThreadInput {
        host_group_counts: Some(GroupCounts {
            total: 5,
            running: 0,
            needs_you,
            unread,
        }),
        ..thread("lead")
    };
    let first_row = |threads| {
        build(threads)
            .items
            .into_iter()
            .find_map(|item| match item {
                PartitionListItem::Row(row) => Some((row.section, row.effective_status)),
                _ => None,
            })
    };
    // None of the threads it started is loaded.
    assert_eq!(
        first_row(vec![lead(1, 0)]),
        Some((PartitionSectionKind::Priority, PartitionThreadStatus::Input))
    );
    assert_eq!(
        first_row(vec![lead(0, 2)]),
        Some((PartitionSectionKind::Priority, PartitionThreadStatus::Ready))
    );
    // A loaded child that waits for an approval still says so.
    let child = PartitionThreadInput {
        status: PartitionThreadStatus::Approval,
        ..thread("child")
    };
    assert_eq!(
        first_row(vec![lead(1, 0), started_by("lead", child)]),
        Some((
            PartitionSectionKind::Priority,
            PartitionThreadStatus::Approval
        ))
    );
}
