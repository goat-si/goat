use super::*;

pub(super) fn sample_project(env: &str, id: &str, title: &str, root: &str) -> ProjectRecord {
    ProjectRecord {
        environment_id: env.into(),
        project_id: id.into(),
        title: title.into(),
        workspace_root: root.into(),
        repository_key: Some("git:github.com/goat-si/goat".into()),
        repository_display_name: Some("goat".into()),
        repository_root_path: Some("/repo/goat".into()),
        has_custom_title: false,
        is_scratch: false,
        pinned_at_ms: None,
        archived_at_ms: None,
        created_at_ms: 100,
        updated_at_ms: 200,
    }
}

pub(super) fn sample_thread(env: &str, id: &str, project_id: &str, title: &str) -> ThreadSummary {
    ThreadSummary {
        environment_id: env.into(),
        thread_id: id.into(),
        project_id: project_id.into(),
        machine_id: None,
        folder_key: None,
        title: title.into(),
        status: ThreadStatus::Ready,
        pinned: false,
        pinned_at_ms: None,
        pin_order_key: None,
        archived: false,
        archived_at_ms: None,
        snoozed_until_ms: None,
        settled: false,
        unread: false,
        has_pending_approvals: false,
        has_pending_user_input: false,
        pending_approval_count: 0,
        pending_ask_count: 0,
        is_owned_agent: false,
        owner_agent_id: None,
        owner_account_id: None,
        parent_thread_id: None,
        created_at_ms: 1_000,
        updated_at_ms: 2_000,
        last_prompt_at_ms: Some(1_500),
    }
}

#[test]
fn project_grouping_supports_repository_folder_separate_and_scratch_modes() {
    let mut core = WorkspaceCore::new();
    let mut p_root = sample_project("env-a", "p1", "goat-a", "/repo/goat");
    p_root.pinned_at_ms = Some(500);
    let mut p_sub = sample_project("env-b", "p2", "mobile", "/repo/goat/apps/mobile");
    p_sub.updated_at_ms = 300;
    let mut p_scratch = sample_project("env-a", "p3", "scratch-1", "/tmp/scratch");
    p_scratch.repository_key = None;
    p_scratch.repository_display_name = None;
    p_scratch.repository_root_path = None;
    p_scratch.is_scratch = true;

    let mut t1 = sample_thread("env-a", "t1", "p1", "Core FFI");
    t1.updated_at_ms = 3_000;
    let mut t2 = sample_thread("env-b", "t2", "p2", "Mobile shell");
    t2.archived = true;
    t2.archived_at_ms = Some(4_000);

    core.reset_workspace(vec![p_root, p_sub, p_scratch], vec![t1, t2])
        .expect("reset");

    let repo_groups = core.project_groups(Some("env-a"), false);
    assert_eq!(repo_groups.len(), 2);
    assert_eq!(repo_groups[0].group_key, "git:github.com/goat-si/goat");
    assert_eq!(repo_groups[0].label, "goat");
    assert!(repo_groups[0].pinned);
    assert_eq!(repo_groups[0].member_keys.len(), 2);
    assert_eq!(repo_groups[0].thread_count, 2);
    assert_eq!(repo_groups[0].active_thread_count, 1);

    core.set_project_grouping_mode(ProjectGroupingMode::Folder);
    core.set_group_scratch_projects(true);
    let folder_groups = core.project_groups(Some("env-a"), false);
    assert_eq!(folder_groups.len(), 3);
    assert!(
        folder_groups
            .iter()
            .any(|g| g.group_key == "git:github.com/goat-si/goat::apps/mobile")
    );
    assert!(
        folder_groups
            .iter()
            .any(|g| g.group_key == "scratch:no-project" && g.label == "No project")
    );

    core.set_project_grouping_mode(ProjectGroupingMode::Separate);
    let sep_groups = core.project_groups(None, false);
    assert!(sep_groups.iter().any(|g| g.group_key == "env-a:/repo/goat"));
    assert!(
        sep_groups
            .iter()
            .any(|g| g.group_key == "env-b:/repo/goat/apps/mobile")
    );
}

#[test]
fn thread_list_filters_owned_agents_machine_status_folder_archived_and_search() {
    let mut core = WorkspaceCore::new();
    let p1 = sample_project("env-1", "proj-1", "Goat Core", "/repo/goat");
    let mut p2 = sample_project("env-2", "proj-2", "Infra", "/repo/infra");
    p2.repository_key = Some("git:github.com/goat-si/infra".into());
    p2.repository_display_name = Some("infra".into());
    p2.repository_root_path = Some("/repo/infra".into());

    let mut mine_working = sample_thread("env-1", "t-mine", "proj-1", "Fix workspace FFI");
    mine_working.machine_id = Some("mac-studio".into());
    mine_working.status = ThreadStatus::Working;
    mine_working.is_owned_agent = true;
    mine_working.owner_agent_id = Some("bot-alpha".into());
    mine_working.owner_account_id = Some("acct-me".into());

    let mut other_working = sample_thread("env-1", "t-other", "proj-1", "Teammate run");
    other_working.machine_id = Some("mac-studio".into());
    other_working.status = ThreadStatus::Working;
    other_working.is_owned_agent = false;

    let mut mine_archived = sample_thread("env-1", "t-arch", "proj-1", "Old FFI task");
    mine_archived.machine_id = Some("mac-studio".into());
    mine_archived.is_owned_agent = true;
    mine_archived.owner_account_id = Some("acct-me".into());
    mine_archived.archived = true;
    mine_archived.archived_at_ms = Some(9_000);

    let mut mine_snoozed = sample_thread("env-2", "t-snooze", "proj-2", "Infra check");
    mine_snoozed.is_owned_agent = true;
    mine_snoozed.owner_account_id = Some("acct-me".into());
    mine_snoozed.snoozed_until_ms = Some(50_000);

    core.reset_workspace(
        vec![p1, p2],
        vec![mine_working, other_working, mine_archived, mine_snoozed],
    )
    .expect("reset");

    let owned_filter = ThreadListFilter {
        ownership: OwnershipFilter::OwnedAgentsOnly,
        owner_account_id: Some("acct-me".into()),
        now_ms: Some(10_000),
        ..ThreadListFilter::default()
    };
    let snap = core.query_threads(&owned_filter);
    assert_eq!(snap.total_matching, 1);
    assert_eq!(snap.threads[0].thread_id, "t-mine");

    let woken = core.query_threads(&ThreadListFilter {
        ownership: OwnershipFilter::OwnedAgentsOnly,
        now_ms: Some(60_000),
        ..ThreadListFilter::default()
    });
    assert_eq!(woken.total_matching, 2);

    let narrow = core.query_threads(&ThreadListFilter {
        machine_id: Some("mac-studio".into()),
        folder_key: Some("git:github.com/goat-si/goat".into()),
        statuses: vec![ThreadStatus::Working],
        ownership: OwnershipFilter::OwnedAgentsOnly,
        search_query: Some("  bot-alpha ".into()),
        ..ThreadListFilter::default()
    });
    assert_eq!(narrow.threads.len(), 1);
    assert_eq!(narrow.threads[0].thread_id, "t-mine");

    let env_fallback = core.query_threads(&ThreadListFilter {
        machine_id: Some("env-2".into()),
        include_snoozed: true,
        ..ThreadListFilter::default()
    });
    assert_eq!(env_fallback.threads.len(), 1);
    assert_eq!(env_fallback.threads[0].thread_id, "t-snooze");

    let with_arch = core.query_threads(&ThreadListFilter {
        include_archived: true,
        ownership: OwnershipFilter::OwnedAgentsOnly,
        now_ms: Some(10_000),
        ..ThreadListFilter::default()
    });
    assert_eq!(with_arch.total_matching, 2);
}

#[test]
fn thread_list_deterministic_sorting_and_incremental_mutations() {
    let mut core = WorkspaceCore::new();
    let mut t_approval = sample_thread("env-1", "t-approval", "p1", "Approval needed");
    t_approval.has_pending_approvals = true;
    t_approval.pending_approval_count = 1;
    t_approval.last_prompt_at_ms = Some(100);

    let mut t_working = sample_thread("env-1", "t-working", "p1", "Running build");
    t_working.status = ThreadStatus::Working;
    t_working.last_prompt_at_ms = Some(500);

    let mut t_unread = sample_thread("env-1", "t-unread", "p1", "Done unread");
    t_unread.unread = true;
    t_unread.last_prompt_at_ms = Some(600);

    let mut t_pin_a = sample_thread("env-1", "t-pin-a", "p1", "Pinned A");
    t_pin_a.pinned = true;
    t_pin_a.pin_order_key = Some("a".into());

    let mut t_pin_b = sample_thread("env-1", "t-pin-b", "p1", "Pinned B");
    t_pin_b.pinned = true;
    t_pin_b.pin_order_key = Some("b".into());

    let mut t_active = sample_thread("env-1", "t-active", "p1", "Active thread");
    t_active.updated_at_ms = 9_000;

    let mut t_settled = sample_thread("env-1", "t-settled", "p1", "Settled thread");
    t_settled.settled = true;
    t_settled.pinned = true;

    core.reset_workspace(
        vec![sample_project("env-1", "p1", "Goat", "/repo/goat")],
        vec![
            t_settled, t_active, t_pin_b, t_pin_a, t_unread, t_working, t_approval,
        ],
    )
    .expect("reset");

    let ordered_ids: Vec<String> = core
        .query_threads(&ThreadListFilter::default())
        .threads
        .into_iter()
        .map(|t| t.thread_id)
        .collect();
    assert_eq!(
        ordered_ids,
        vec![
            "t-approval",
            "t-working",
            "t-unread",
            "t-pin-a",
            "t-pin-b",
            "t-active",
            "t-settled",
        ]
    );

    let first_batch = core.drain_changes(0);
    assert_eq!(first_batch.changes.len(), 1);
    let rev_before = core.revision();
    assert!(
        !core
            .set_thread_pinned(
                ThreadSessionKey::new("env-1", "t-pin-a"),
                true,
                None,
                Some("a".into()),
            )
            .expect("pin")
    );
    assert_eq!(core.revision(), rev_before);

    assert!(
        core.set_thread_folder(
            ThreadSessionKey::new("env-1", "t-active"),
            Some("custom-folder".into())
        )
        .expect("folder")
    );
    assert!(
        core.set_thread_archived(
            ThreadSessionKey::new("env-1", "t-settled"),
            true,
            Some(9_500)
        )
        .expect("archive")
    );
    assert!(
        core.remove_thread(ThreadSessionKey::new("env-1", "t-unread"))
            .expect("remove")
    );

    let delta_batch = core.drain_changes(0);
    assert_eq!(delta_batch.changes.len(), 3);
    assert!(delta_batch.changes[0].revision() < delta_batch.changes[1].revision());
    assert!(delta_batch.changes[1].revision() < delta_batch.changes[2].revision());
    assert!(matches!(
        delta_batch.changes[2],
        WorkspaceChange::ThreadRemoved { .. }
    ));
}
