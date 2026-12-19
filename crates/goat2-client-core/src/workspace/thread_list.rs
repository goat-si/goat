//! Pure deterministic workspace & thread-list projection store (`M1-D`).

use crate::workspace::filters::{compare_threads, effective_thread_status, matches_filter};
use crate::workspace::projects::ProjectRegistry;
use crate::workspace::session_types::ThreadSessionKey;
use crate::workspace::types::{
    ProjectGroupView, ProjectGroupingMode, ProjectKey, ProjectRecord, ThreadListFilter,
    ThreadListSnapshot, ThreadStatus, ThreadSummary, WorkspaceError,
};
use std::collections::BTreeMap;

/// Pure in-memory projection of workspace projects, folders, and thread summaries.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceProjection {
    projects: ProjectRegistry,
    threads: BTreeMap<ThreadSessionKey, ThreadSummary>,
}

impl WorkspaceProjection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn project_count(&self) -> usize {
        self.projects.len()
    }

    pub fn thread_count(&self) -> usize {
        self.threads.len()
    }

    pub fn set_grouping_mode(&mut self, mode: ProjectGroupingMode) {
        self.projects.set_grouping_mode(mode);
    }

    pub fn set_group_scratch_projects(&mut self, enabled: bool) {
        self.projects.set_group_scratch_projects(enabled);
    }

    pub fn set_grouping_override(
        &mut self,
        physical_key: String,
        mode: Option<ProjectGroupingMode>,
    ) {
        self.projects.set_grouping_override(physical_key, mode);
    }

    /// Replace all projects and threads atomically.
    pub fn reset(
        &mut self,
        projects: Vec<ProjectRecord>,
        threads: Vec<ThreadSummary>,
    ) -> Result<(usize, usize), WorkspaceError> {
        for project in &projects {
            validate_project(project)?;
        }
        for thread in &threads {
            validate_thread(thread)?;
        }
        self.projects.clear();
        self.threads.clear();
        for project in projects {
            self.projects.upsert(project);
        }
        for thread in threads {
            self.threads.insert(thread.key(), thread);
        }
        Ok((self.projects.len(), self.threads.len()))
    }

    /// Upsert one project; returns `Ok(true)` when state changed.
    pub fn upsert_project(&mut self, project: ProjectRecord) -> Result<bool, WorkspaceError> {
        validate_project(&project)?;
        Ok(self.projects.upsert(project))
    }

    /// Remove one project; returns `true` when it existed.
    pub fn remove_project(&mut self, key: &ProjectKey) -> Result<bool, WorkspaceError> {
        validate_non_empty("environment_id", &key.environment_id)?;
        validate_non_empty("project_id", &key.project_id)?;
        Ok(self.projects.remove(key).is_some())
    }

    /// Update pin/archive state on an existing project; returns cloned record when changed.
    pub fn set_project_pinned(
        &mut self,
        key: &ProjectKey,
        pinned_at_ms: Option<i64>,
    ) -> Result<Option<ProjectRecord>, WorkspaceError> {
        validate_non_empty("environment_id", &key.environment_id)?;
        validate_non_empty("project_id", &key.project_id)?;
        let Some(project) = self.projects.get_mut(key) else {
            return Err(WorkspaceError::NotFound {
                id: format!("{}:{}", key.environment_id, key.project_id),
            });
        };
        if project.pinned_at_ms == pinned_at_ms {
            return Ok(None);
        }
        project.pinned_at_ms = pinned_at_ms;
        Ok(Some(project.clone()))
    }

    /// Update archived state on an existing project; returns cloned record when changed.
    pub fn set_project_archived(
        &mut self,
        key: &ProjectKey,
        archived_at_ms: Option<i64>,
    ) -> Result<Option<ProjectRecord>, WorkspaceError> {
        validate_non_empty("environment_id", &key.environment_id)?;
        validate_non_empty("project_id", &key.project_id)?;
        let Some(project) = self.projects.get_mut(key) else {
            return Err(WorkspaceError::NotFound {
                id: format!("{}:{}", key.environment_id, key.project_id),
            });
        };
        if project.archived_at_ms == archived_at_ms {
            return Ok(None);
        }
        project.archived_at_ms = archived_at_ms;
        Ok(Some(project.clone()))
    }

    /// Upsert one thread summary; returns `Ok(true)` when stored state changed.
    pub fn upsert_thread(&mut self, thread: ThreadSummary) -> Result<bool, WorkspaceError> {
        validate_thread(&thread)?;
        let key = thread.key();
        if self.threads.get(&key) == Some(&thread) {
            return Ok(false);
        }
        self.threads.insert(key, thread);
        Ok(true)
    }

    /// Remove one thread summary; returns `true` when it existed.
    pub fn remove_thread(&mut self, key: &ThreadSessionKey) -> Result<bool, WorkspaceError> {
        validate_session_key(key)?;
        Ok(self.threads.remove(key).is_some())
    }

    /// Pin or unpin an existing thread; returns cloned record if changed.
    pub fn set_thread_pinned(
        &mut self,
        key: &ThreadSessionKey,
        pinned: bool,
        pinned_at_ms: Option<i64>,
        pin_order_key: Option<String>,
    ) -> Result<Option<ThreadSummary>, WorkspaceError> {
        validate_session_key(key)?;
        let Some(thread) = self.threads.get_mut(key) else {
            return Err(WorkspaceError::NotFound {
                id: format!("{}:{}", key.environment_id, key.thread_id),
            });
        };
        let next_pinned_at = if pinned { pinned_at_ms } else { None };
        let next_order_key = if pinned { pin_order_key } else { None };
        if thread.pinned == pinned
            && thread.pinned_at_ms == next_pinned_at
            && thread.pin_order_key == next_order_key
        {
            return Ok(None);
        }
        thread.pinned = pinned;
        thread.pinned_at_ms = next_pinned_at;
        thread.pin_order_key = next_order_key;
        Ok(Some(thread.clone()))
    }

    /// Archive or unarchive an existing thread; returns cloned record if changed.
    pub fn set_thread_archived(
        &mut self,
        key: &ThreadSessionKey,
        archived: bool,
        archived_at_ms: Option<i64>,
    ) -> Result<Option<ThreadSummary>, WorkspaceError> {
        validate_session_key(key)?;
        let Some(thread) = self.threads.get_mut(key) else {
            return Err(WorkspaceError::NotFound {
                id: format!("{}:{}", key.environment_id, key.thread_id),
            });
        };
        let next_archived_at = if archived { archived_at_ms } else { None };
        if thread.archived == archived && thread.archived_at_ms == next_archived_at {
            return Ok(None);
        }
        thread.archived = archived;
        thread.archived_at_ms = next_archived_at;
        Ok(Some(thread.clone()))
    }

    /// Move a thread into an explicit folder group (or clear override to inherit project group).
    pub fn set_thread_folder(
        &mut self,
        key: &ThreadSessionKey,
        folder_key: Option<String>,
    ) -> Result<Option<ThreadSummary>, WorkspaceError> {
        validate_session_key(key)?;
        let normalized = folder_key.and_then(|s| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        let Some(thread) = self.threads.get_mut(key) else {
            return Err(WorkspaceError::NotFound {
                id: format!("{}:{}", key.environment_id, key.thread_id),
            });
        };
        if thread.folder_key == normalized {
            return Ok(None);
        }
        thread.folder_key = normalized;
        Ok(Some(thread.clone()))
    }

    /// Synchronize authoritative pending approval/ask counts and turn lifecycle status from an
    /// open thread detail session onto its workspace summary row.
    pub fn sync_pending_requests(
        &mut self,
        key: &ThreadSessionKey,
        approval_count: u32,
        ask_count: u32,
        session_status: ThreadStatus,
    ) -> Option<ThreadSummary> {
        let thread = self.threads.get_mut(key)?;
        if !apply_session_overlay(thread, approval_count, ask_count, session_status) {
            return None;
        }
        Some(thread.clone())
    }

    pub fn get_thread(&self, key: &ThreadSessionKey) -> Option<&ThreadSummary> {
        self.threads.get(key)
    }

    pub fn get_project(&self, key: &ProjectKey) -> Option<&ProjectRecord> {
        self.projects.get(key)
    }

    /// Project a deterministically filtered and sorted workspace list snapshot.
    pub fn query_snapshot(&self, filter: &ThreadListFilter, revision: u64) -> ThreadListSnapshot {
        let mut matched: Vec<&ThreadSummary> = self
            .threads
            .values()
            .filter(|thread| {
                let project_key = ProjectKey::new(&thread.environment_id, &thread.project_id);
                let project = self.projects.get(&project_key);
                let resolved_folder = project.map(|p| self.projects.logical_group_key(p));
                let project_title = project.map(|p| p.title.as_str());
                matches_filter(thread, filter, resolved_folder.as_deref(), project_title)
            })
            .collect();

        matched
            .sort_by(|left, right| compare_threads(left, right, filter.sort_mode, filter.now_ms));

        let total_matching = matched.len() as u64;
        let project_groups = self.projects.build_groups(
            &matched,
            filter.environment_id.as_deref(),
            filter.include_archived,
        );

        let limit = filter.limit.map(|l| l as usize).unwrap_or(matched.len());
        let threads = matched
            .into_iter()
            .take(limit)
            .map(|thread| {
                let mut cloned = thread.clone();
                cloned.status = effective_thread_status(thread);
                if cloned.folder_key.is_none() {
                    cloned.folder_key = self
                        .projects
                        .resolve_group_key(&thread.environment_id, &thread.project_id);
                }
                cloned
            })
            .collect();

        ThreadListSnapshot {
            revision,
            total_matching,
            threads,
            project_groups,
        }
    }

    /// Project logical project/folder groups across all currently stored threads.
    pub fn project_groups(
        &self,
        preferred_environment_id: Option<&str>,
        include_archived: bool,
    ) -> Vec<ProjectGroupView> {
        let all_threads: Vec<&ThreadSummary> = self.threads.values().collect();
        self.projects
            .build_groups(&all_threads, preferred_environment_id, include_archived)
    }
}

fn validate_non_empty(field: &str, value: &str) -> Result<(), WorkspaceError> {
    if value.trim().is_empty() {
        return Err(WorkspaceError::InvalidQuery {
            field: field.to_owned(),
            reason: "must not be empty".to_owned(),
        });
    }
    Ok(())
}

fn validate_project(project: &ProjectRecord) -> Result<(), WorkspaceError> {
    validate_non_empty("environment_id", &project.environment_id)?;
    validate_non_empty("project_id", &project.project_id)?;
    validate_non_empty("workspace_root", &project.workspace_root)?;
    Ok(())
}

fn validate_thread(thread: &ThreadSummary) -> Result<(), WorkspaceError> {
    validate_non_empty("environment_id", &thread.environment_id)?;
    validate_non_empty("thread_id", &thread.thread_id)?;
    validate_non_empty("project_id", &thread.project_id)?;
    Ok(())
}

fn validate_session_key(key: &ThreadSessionKey) -> Result<(), WorkspaceError> {
    key.validate()
        .map_err(|(field, reason)| WorkspaceError::InvalidQuery {
            field: field.to_owned(),
            reason: reason.to_owned(),
        })
}

/// Overlay authoritative open-session pending counts and turn status onto a `ThreadSummary`.
/// Returns `true` when any field on `thread` changed.
pub fn apply_session_overlay(
    thread: &mut ThreadSummary,
    approval_count: u32,
    ask_count: u32,
    session_status: ThreadStatus,
) -> bool {
    let has_approvals = approval_count > 0;
    let has_asks = ask_count > 0;
    let next_status = if has_approvals {
        ThreadStatus::Approval
    } else if has_asks {
        ThreadStatus::Input
    } else if session_status == ThreadStatus::Ready
        && matches!(thread.status, ThreadStatus::Limited | ThreadStatus::Request)
    {
        thread.status
    } else {
        session_status
    };
    if thread.pending_approval_count == approval_count
        && thread.pending_ask_count == ask_count
        && thread.has_pending_approvals == has_approvals
        && thread.has_pending_user_input == has_asks
        && thread.status == next_status
    {
        return false;
    }
    thread.pending_approval_count = approval_count;
    thread.pending_ask_count = ask_count;
    thread.has_pending_approvals = has_approvals;
    thread.has_pending_user_input = has_asks;
    thread.status = next_status;
    true
}
