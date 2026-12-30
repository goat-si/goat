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
