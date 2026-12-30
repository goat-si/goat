use super::*;
use crate::composer_subagent_ffi::FfiOrganizedParentMode;
use crate::thread_groups_ffi::bot_visibility_ffi::{
    FfiBotLaunchOrigin, FfiBotRosterEntry, FfiBotVisibilityThread,
    bot_visibility_hidden_thread_ids, bot_visibility_is_goat_bot_thread_id, bots_fold_hold_expire,
    bots_fold_hold_note, bots_fold_resolve_dispatching_bot,
};
use crate::thread_groups_ffi::partition_types_ffi::{
    FfiThreadListJobPlacement, FfiThreadListShelfPreferences,
};
use crate::thread_list_ffi::FfiThreadOrder;

fn sample_thread(id: &str) -> FfiThreadListThreadInput {
    FfiThreadListThreadInput {
        id: id.to_owned(),
        machine_id: "m1".to_owned(),
        machine_name: "Mac".to_owned(),
        title: id.to_owned(),
        project_id: String::new(),
        project_name: String::new(),
        project_filter_key: None,
        group_key: None,
        last_message_preview: String::new(),
        is_archived: false,
        is_pinned: false,
        pin_order_key: None,
        active_order_key: None,
        side_chat_of_thread_id: None,
        parent_thread_id: None,
        lineage_parent_thread_id: None,
        lineage_relationship: None,
        is_provider_native: false,
        organized_parent_mode: FfiOrganizedParentMode::Unspecified,
        organized_parent_thread_id: None,
        launch_origin: None,
        launched_by: None,
        launched_by_via: None,
        launched_by_environment_id: None,
        bot_session: false,
        bot_work_kind: None,
        bot_id: None,
        is_hidden_bot_observation: false,
        status: FfiThreadListStatus::Ready,
        needs_input: false,
        has_child_attention: false,
        is_working: false,
        is_waiting: false,
        has_queued_send: false,
        unread_count: 0,
        is_marked_unread: false,
        is_woke: false,
        is_kept_active: true,
        settled: false,
        snoozed_until_ms: None,
        raised_hand_while_snoozed: false,
        supports_snooze: true,
        supports_settlement: true,
        can_operate: true,
        keeps_reads: false,
        host_children_total: 0,
        host_children_running: 0,
        host_children_needs_you: 0,
        host_group_counts: None,
        job_placement: FfiThreadListJobPlacement::OwnRow,
        created_at_ms: Some(1_000),
        updated_at_ms: Some(1_000),
        card_updated_at_ms: None,
        last_prompt_at_ms: Some(1_000),
        unsettled_at_ms: None,
        active_run_started_at_ms: None,
        workspace_root: None,
        cwd: String::new(),
        worktree_path: None,
        has_checkout_report: false,
        checkout_main_root: None,
        repository_key: None,
        root_commit_sha: None,
        latest_user_message_ms: None,
        has_message_search_match: false,
    }
}

#[test]
fn ffi_partition_and_bot_visibility_round_trip() {
    assert!(bot_visibility_is_goat_bot_thread_id(
        "m1::remote-channel-worker:1".into()
    ));

    let mut parent = sample_thread("m1::p1");
    parent.status = FfiThreadListStatus::Ready;
    let mut child = sample_thread("m1::c1");
    child.status = FfiThreadListStatus::Approval;
    child.launch_origin = Some(FfiBotLaunchOrigin {
        kind: "launch".into(),
        thread_id: "p1".into(),
        environment_id: Some("m1".into()),
        via: None,
        work_kind: None,
    });

    let layout = thread_list_v2_partition(FfiThreadListPartitionInput {
        threads: vec![parent, child],
        bots: vec![],
        now_ms: 10_000,
        search_query: String::new(),
        keeps_unmatched_search_rows: true,
        machine_id: None,
        project_key: None,
        is_disjoint_scope: false,
        keep_cross_project_active_work: true,
        preferences: FfiThreadListShelfPreferences {
            working_shelf_enabled: true,
            working_shelf_expanded: false,
            snoozed_shelf_expanded: false,
            settled_shelf_expanded: false,
            sort: FfiThreadOrder::LastActivity,
        },
        selected_thread_id: None,
        on_screen_thread_ids: vec![],
        kept_job_row_ids: vec![],
        priority_holds: vec![],
        priority_releases: vec![],
        hides_goat_bot_threads: true,
        known_bot_session_thread_ids: vec![],
        held_bot_thread_ids: vec![],
        bots_fold_expanded: false,
        page_limit: 10,
        page_one_limit: Some(u32::MAX),
        launch_pages: vec![],
        launcher_rollups: vec![],
        project_view: None,
        shows_jobs: true,
    });
    assert!(!layout.panic_recovered);
    assert_eq!(layout.priority_thread_ids, vec!["m1::p1"]);
    assert_eq!(layout.lift_by_parent_id.len(), 1);
    assert_eq!(layout.lift_by_parent_id[0].lift, FfiLaunchLift::Approval);

    let counts = thread_list_v2_resolve_launcher_child_counts(2, 2, 3, Some(6), true, 1, 2);
    assert_eq!(counts.total_count, 5);

    let held = bots_fold_hold_note(vec![], vec!["b1".into()], 1_000, 2_500);
    let held = bots_fold_hold_note(held, vec![], 2_000, 2_500);
    assert_eq!(bots_fold_hold_expire(held, 4_500).len(), 0);

    let bot_thread = FfiBotVisibilityThread {
        id: "m1::goat-bot-session:1".into(),
        machine_id: "m1".into(),
        is_archived: false,
        is_pinned: false,
        is_snoozed: false,
        side_chat_of_thread_id: None,
        parent_thread_id: None,
        lineage_parent_thread_id: None,
        lineage_relationship: None,
        launch_origin: None,
        launched_by: None,
        bot_session: true,
        bot_work_kind: None,
        bot_id: None,
        is_hidden_bot_observation: false,
        status: FfiThreadListStatus::Ready,
        is_working: false,
        is_waiting: false,
        active_run_started_at_ms: None,
        updated_at_ms: None,
        last_prompt_at_ms: None,
    };
    let hidden = bot_visibility_hidden_thread_ids(vec![bot_thread.clone()], vec![], true, vec![]);
    assert_eq!(hidden, vec!["m1::goat-bot-session:1"]);

    let resolved = bots_fold_resolve_dispatching_bot(
        "m1::goat-bot-session:1".into(),
        vec![bot_thread],
        vec![FfiBotRosterEntry {
            id: "bot-main".into(),
            name: "GOAT".into(),
            machine_id: "m1".into(),
            active_thread_id: Some("m1::goat-bot-session:1".into()),
            is_main: true,
        }],
    );
    assert_eq!(resolved.exact_bot_id.as_deref(), Some("bot-main"));
}
