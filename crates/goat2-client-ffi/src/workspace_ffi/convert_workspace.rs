//! Lossless bidirectional conversions for workspace projects, threads, filters, and focus state.

use crate::workspace_ffi::records::*;
use goat2_client_core::workspace::*;

impl From<FfiWorkspaceTab> for WorkspaceTab {
    fn from(v: FfiWorkspaceTab) -> Self {
        match v {
            FfiWorkspaceTab::Bots => Self::Bots,
            FfiWorkspaceTab::Threads => Self::Threads,
            FfiWorkspaceTab::Inbox => Self::Inbox,
            FfiWorkspaceTab::Library => Self::Library,
        }
    }
}

impl From<WorkspaceTab> for FfiWorkspaceTab {
    fn from(v: WorkspaceTab) -> Self {
        match v {
            WorkspaceTab::Bots => Self::Bots,
            WorkspaceTab::Threads => Self::Threads,
            WorkspaceTab::Inbox => Self::Inbox,
            WorkspaceTab::Library => Self::Library,
        }
    }
}

impl From<FfiOwnershipFilter> for OwnershipFilter {
    fn from(v: FfiOwnershipFilter) -> Self {
        match v {
            FfiOwnershipFilter::All => Self::All,
            FfiOwnershipFilter::OwnedAgentsOnly => Self::OwnedAgentsOnly,
        }
    }
}

impl From<FfiThreadStatus> for ThreadStatus {
    fn from(v: FfiThreadStatus) -> Self {
        match v {
            FfiThreadStatus::Approval => Self::Approval,
            FfiThreadStatus::Input => Self::Input,
            FfiThreadStatus::Request => Self::Request,
            FfiThreadStatus::Working => Self::Working,
            FfiThreadStatus::Waiting => Self::Waiting,
            FfiThreadStatus::Failed => Self::Failed,
            FfiThreadStatus::Limited => Self::Limited,
            FfiThreadStatus::Ready => Self::Ready,
        }
    }
}

impl From<ThreadStatus> for FfiThreadStatus {
    fn from(v: ThreadStatus) -> Self {
        match v {
            ThreadStatus::Approval => Self::Approval,
            ThreadStatus::Input => Self::Input,
            ThreadStatus::Request => Self::Request,
            ThreadStatus::Working => Self::Working,
            ThreadStatus::Waiting => Self::Waiting,
            ThreadStatus::Failed => Self::Failed,
            ThreadStatus::Limited => Self::Limited,
            ThreadStatus::Ready => Self::Ready,
        }
    }
}

impl From<FfiThreadSortMode> for ThreadSortMode {
    fn from(v: FfiThreadSortMode) -> Self {
        match v {
            FfiThreadSortMode::PriorityThenRecent => Self::PriorityThenRecent,
            FfiThreadSortMode::UpdatedDesc => Self::UpdatedDesc,
            FfiThreadSortMode::CreatedDesc => Self::CreatedDesc,
        }
    }
}

impl From<FfiProjectGroupingMode> for ProjectGroupingMode {
    fn from(v: FfiProjectGroupingMode) -> Self {
        match v {
            FfiProjectGroupingMode::Repository => Self::Repository,
            FfiProjectGroupingMode::Folder => Self::Folder,
            FfiProjectGroupingMode::Separate => Self::Separate,
        }
    }
}

impl From<FfiProjectKey> for ProjectKey {
    fn from(v: FfiProjectKey) -> Self {
        Self {
            environment_id: v.environment_id,
            project_id: v.project_id,
        }
    }
}

impl From<ProjectKey> for FfiProjectKey {
    fn from(v: ProjectKey) -> Self {
        Self {
            environment_id: v.environment_id,
            project_id: v.project_id,
        }
    }
}

impl From<FfiProjectRecord> for ProjectRecord {
    fn from(v: FfiProjectRecord) -> Self {
        Self {
            environment_id: v.environment_id,
            project_id: v.project_id,
            title: v.title,
            workspace_root: v.workspace_root,
            repository_key: v.repository_key,
            repository_display_name: v.repository_display_name,
            repository_root_path: v.repository_root_path,
            has_custom_title: v.has_custom_title,
            is_scratch: v.is_scratch,
            pinned_at_ms: v.pinned_at_ms,
            archived_at_ms: v.archived_at_ms,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

impl From<ProjectRecord> for FfiProjectRecord {
    fn from(v: ProjectRecord) -> Self {
        Self {
            environment_id: v.environment_id,
            project_id: v.project_id,
            title: v.title,
            workspace_root: v.workspace_root,
            repository_key: v.repository_key,
            repository_display_name: v.repository_display_name,
            repository_root_path: v.repository_root_path,
            has_custom_title: v.has_custom_title,
            is_scratch: v.is_scratch,
            pinned_at_ms: v.pinned_at_ms,
            archived_at_ms: v.archived_at_ms,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

impl From<ProjectGroupView> for FfiProjectGroupView {
    fn from(v: ProjectGroupView) -> Self {
        Self {
            group_key: v.group_key,
            label: v.label,
            representative_environment_id: v.representative_environment_id,
            representative_project_id: v.representative_project_id,
            member_keys: v.member_keys.into_iter().map(Into::into).collect(),
            pinned: v.pinned,
            archived: v.archived,
            thread_count: v.thread_count,
            active_thread_count: v.active_thread_count,
            latest_updated_at_ms: v.latest_updated_at_ms,
        }
    }
}

impl From<FfiThreadSummary> for ThreadSummary {
    fn from(v: FfiThreadSummary) -> Self {
        Self {
            environment_id: v.environment_id,
            thread_id: v.thread_id,
            project_id: v.project_id,
            machine_id: v.machine_id,
            folder_key: v.folder_key,
            title: v.title,
            status: v.status.into(),
            pinned: v.pinned,
            pinned_at_ms: v.pinned_at_ms,
            pin_order_key: v.pin_order_key,
            archived: v.archived,
            archived_at_ms: v.archived_at_ms,
            snoozed_until_ms: v.snoozed_until_ms,
            settled: v.settled,
            unread: v.unread,
            has_pending_approvals: v.has_pending_approvals,
            has_pending_user_input: v.has_pending_user_input,
            pending_approval_count: v.pending_approval_count,
            pending_ask_count: v.pending_ask_count,
            is_owned_agent: v.is_owned_agent,
            owner_agent_id: v.owner_agent_id,
            owner_account_id: v.owner_account_id,
            parent_thread_id: v.parent_thread_id,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
            last_prompt_at_ms: v.last_prompt_at_ms,
        }
    }
}

impl From<ThreadSummary> for FfiThreadSummary {
    fn from(v: ThreadSummary) -> Self {
        Self {
            environment_id: v.environment_id,
            thread_id: v.thread_id,
            project_id: v.project_id,
            machine_id: v.machine_id,
            folder_key: v.folder_key,
            title: v.title,
            status: v.status.into(),
            pinned: v.pinned,
            pinned_at_ms: v.pinned_at_ms,
            pin_order_key: v.pin_order_key,
            archived: v.archived,
            archived_at_ms: v.archived_at_ms,
            snoozed_until_ms: v.snoozed_until_ms,
            settled: v.settled,
            unread: v.unread,
            has_pending_approvals: v.has_pending_approvals,
            has_pending_user_input: v.has_pending_user_input,
            pending_approval_count: v.pending_approval_count,
            pending_ask_count: v.pending_ask_count,
            is_owned_agent: v.is_owned_agent,
            owner_agent_id: v.owner_agent_id,
            owner_account_id: v.owner_account_id,
            parent_thread_id: v.parent_thread_id,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
            last_prompt_at_ms: v.last_prompt_at_ms,
        }
    }
}

impl From<FfiThreadListFilter> for ThreadListFilter {
    fn from(v: FfiThreadListFilter) -> Self {
        Self {
            environment_id: v.environment_id,
            project_id: v.project_id,
            search_query: v.search_query,
            include_archived: v.include_archived,
            include_snoozed: v.include_snoozed,
            limit: v.limit,
            machine_id: v.machine_id,
            folder_key: v.folder_key,
            ownership: v.ownership.into(),
            owner_account_id: v.owner_account_id,
            statuses: v.statuses.into_iter().map(Into::into).collect(),
            pinned_only: v.pinned_only,
            sort_mode: v.sort_mode.into(),
            now_ms: v.now_ms,
        }
    }
}

impl From<ThreadListSnapshot> for FfiThreadListSnapshot {
    fn from(v: ThreadListSnapshot) -> Self {
        Self {
            revision: v.revision,
            total_matching: v.total_matching,
            threads: v.threads.into_iter().map(Into::into).collect(),
            project_groups: v.project_groups.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<&FocusState> for FfiFocusState {
    fn from(v: &FocusState) -> Self {
        Self {
            active_tab: v.active_tab.into(),
            active_thread: v.active_thread.clone().map(Into::into),
            hidden_tabs: v.hidden_tabs.iter().copied().map(Into::into).collect(),
            is_foreground: v.is_foreground,
        }
    }
}
