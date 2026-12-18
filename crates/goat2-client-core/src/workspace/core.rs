//! Unified deterministic [`WorkspaceCore`] combining workspace list projection, thread detail
//! sessions, active-scope focus / hidden-tab freeze, and bounded byte-budgeted change draining.

use crate::workspace::queue::{SessionBaseLookup, WorkspaceChangeQueue};
use crate::workspace::session_types::{
    ConversationItem, FocusState, PendingApprovalCard, PendingAskCard, StreamApplyOutcome,
    StreamingDelta, ThreadSessionKey, ThreadSessionSnapshot, TurnLifecycleStatus, WorkspaceStats,
};
use crate::workspace::thread_list::{WorkspaceProjection, apply_session_overlay};
use crate::workspace::thread_session::ThreadSessionStore;
use crate::workspace::types::{
    ProjectGroupView, ProjectGroupingMode, ProjectKey, ProjectRecord, ThreadListFilter,
    ThreadListSnapshot, ThreadStatus, ThreadSummary, WorkspaceChange, WorkspaceChangeBatch,
    WorkspaceError, WorkspaceTab,
};
use std::collections::BTreeSet;

/// Unified deterministic workspace + thread detail session core with active-scope focus and
/// hidden-tab freeze support.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceCore {
    projection: WorkspaceProjection,
    sessions: ThreadSessionStore,
    focus: FocusState,
    queue: WorkspaceChangeQueue,
    deferred_list_dirty: bool,
    deferred_dirty_sessions: BTreeSet<ThreadSessionKey>,
    suppressed_frozen_events: u64,
}

impl WorkspaceCore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.queue.revision()
    }

    pub fn pending_changes(&self) -> u64 {
        self.queue.len() as u64
    }

    pub fn focus_state(&self) -> &FocusState {
        &self.focus
    }

    pub fn stats(&self) -> WorkspaceStats {
        let deferred_dirty_scopes =
            u64::from(self.deferred_list_dirty) + self.deferred_dirty_sessions.len() as u64;
        WorkspaceStats {
            revision: self.queue.revision(),
            project_count: self.projection.project_count() as u64,
            thread_count: self.projection.thread_count() as u64,
            open_sessions: self.sessions.open_count() as u64,
            pending_changes: self.queue.len() as u64,
            deferred_dirty_scopes,
            suppressed_frozen_events: self.suppressed_frozen_events,
        }
    }

    pub fn drain_changes(&mut self, byte_budget: u64) -> WorkspaceChangeBatch {
        let sessions = &self.sessions;
        self.queue
            .drain_with_session_lookup(byte_budget, |key| match sessions.base_revision(key) {
                Some(base) => SessionBaseLookup::Open(base),
                None => SessionBaseLookup::Closed,
            })
    }

    pub fn set_active_tab(&mut self, tab: WorkspaceTab) {
        self.focus.active_tab = tab;
        self.focus.hidden_tabs.remove(&tab);
        self.flush_newly_visible();
    }

    pub fn set_tab_frozen(&mut self, tab: WorkspaceTab, frozen: bool) {
        if frozen {
            self.focus.hidden_tabs.insert(tab);
        } else {
            self.focus.hidden_tabs.remove(&tab);
            self.flush_newly_visible();
        }
    }

    pub fn set_foreground(&mut self, foreground: bool) {
        self.focus.is_foreground = foreground;
        if foreground {
            self.flush_newly_visible();
        }
    }

    pub fn set_active_thread(
        &mut self,
        key: Option<ThreadSessionKey>,
    ) -> Result<(), WorkspaceError> {
        if let Some(ref k) = key {
            k.validate()
                .map_err(|(field, reason)| WorkspaceError::InvalidQuery {
                    field: field.to_owned(),
                    reason: reason.to_owned(),
                })?;
        }
        if let Some(prev) = self.focus.active_thread.as_ref()
            && self.focus.active_thread != key
            && !self.sessions.contains(prev)
        {
            self.deferred_dirty_sessions.remove(prev);
        }
        self.focus.active_thread = key;
        self.flush_newly_visible();
        Ok(())
    }

    fn flush_newly_visible(&mut self) {
        if self.deferred_list_dirty && self.focus.is_list_visible() {
            self.deferred_list_dirty = false;
            let revision = self.queue.bump_revision();
            self.push_queue(WorkspaceChange::ListInvalidated { revision });
        }
        if let Some(active_key) = self.focus.active_thread.clone()
            && self.focus.is_session_visible(&active_key)
            && self.deferred_dirty_sessions.remove(&active_key)
        {
            let revision = self.queue.bump_revision();
            let change = match self.sessions.base_revision(&active_key) {
                Some(base_revision) => WorkspaceChange::SessionInvalidated {
                    revision,
                    key: active_key,
                    base_revision,
                },
                None => WorkspaceChange::SessionRemoved {
                    revision,
                    key: active_key,
                },
            };
            self.push_queue(change);
        }
    }

    fn push_queue(&mut self, change: WorkspaceChange) {
        let sessions = &self.sessions;
        self.queue
            .push_with_session_lookup(change, |key| match sessions.base_revision(key) {
                Some(base) => SessionBaseLookup::Open(base),
                None => SessionBaseLookup::Closed,
            });
    }

    fn emit_list_change(&mut self, build: impl FnOnce(u64) -> WorkspaceChange) -> u64 {
        let revision = self.queue.bump_revision();
        if self.focus.is_list_visible() {
            self.push_queue(build(revision));
        } else {
            self.deferred_list_dirty = true;
            self.suppressed_frozen_events = self.suppressed_frozen_events.saturating_add(1);
        }
        revision
    }

    fn emit_session_change(
        &mut self,
        key: &ThreadSessionKey,
        build: impl FnOnce(u64) -> WorkspaceChange,
    ) -> u64 {
        let revision = self.queue.bump_revision();
        if self.focus.is_session_visible(key) {
            self.push_queue(build(revision));
        } else {
            self.deferred_dirty_sessions.insert(key.clone());
            self.suppressed_frozen_events = self.suppressed_frozen_events.saturating_add(1);
        }
        revision
    }

    fn emit_turn_if_changed(&mut self, key: &ThreadSessionKey, status: TurnLifecycleStatus) {
        let (turn_id, error_message) = self.sessions.turn_meta(key);
        self.emit_session_change(key, |revision| WorkspaceChange::SessionTurnUpdated {
            revision,
            key: key.clone(),
            turn_id,
            status,
            error_message,
        });
    }

    pub fn set_project_grouping_mode(&mut self, mode: ProjectGroupingMode) {
        self.projection.set_grouping_mode(mode);
        self.emit_list_change(|revision| WorkspaceChange::ListInvalidated { revision });
    }

    pub fn set_group_scratch_projects(&mut self, enabled: bool) {
        self.projection.set_group_scratch_projects(enabled);
        self.emit_list_change(|revision| WorkspaceChange::ListInvalidated { revision });
    }

    pub fn reset_workspace(
        &mut self,
        projects: Vec<ProjectRecord>,
        mut threads: Vec<ThreadSummary>,
    ) -> Result<u64, WorkspaceError> {
        for thread in &mut threads {
            self.reconcile_incoming_thread(thread);
        }
        let (project_count, thread_count) = self.projection.reset(projects, threads)?;
        let rev = self.emit_list_change(|revision| WorkspaceChange::WorkspaceReset {
            revision,
            project_count: project_count as u64,
            thread_count: thread_count as u64,
        });
        Ok(rev)
    }

    pub fn upsert_project(&mut self, project: ProjectRecord) -> Result<bool, WorkspaceError> {
        let changed = self.projection.upsert_project(project.clone())?;
        if changed {
            self.emit_list_change(|revision| WorkspaceChange::ProjectUpserted {
                revision,
                project,
            });
        }
        Ok(changed)
    }

    pub fn remove_project(&mut self, key: ProjectKey) -> Result<bool, WorkspaceError> {
        let existed = self.projection.remove_project(&key)?;
        if existed {
            self.emit_list_change(|revision| WorkspaceChange::ProjectRemoved { revision, key });
        }
        Ok(existed)
    }

    pub fn set_project_pinned(
        &mut self,
        key: ProjectKey,
        pinned_at_ms: Option<i64>,
    ) -> Result<bool, WorkspaceError> {
        if let Some(project) = self.projection.set_project_pinned(&key, pinned_at_ms)? {
            self.emit_list_change(|revision| WorkspaceChange::ProjectUpserted {
                revision,
                project,
            });
            return Ok(true);
        }
        Ok(false)
    }

    pub fn set_project_archived(
        &mut self,
        key: ProjectKey,
        archived_at_ms: Option<i64>,
    ) -> Result<bool, WorkspaceError> {
        if let Some(project) = self.projection.set_project_archived(&key, archived_at_ms)? {
            self.emit_list_change(|revision| WorkspaceChange::ProjectUpserted {
                revision,
                project,
            });
            return Ok(true);
        }
        Ok(false)
    }

    pub fn get_thread(&self, key: &ThreadSessionKey) -> Option<&ThreadSummary> {
        self.projection.get_thread(key)
    }

    pub fn upsert_thread(&mut self, mut thread: ThreadSummary) -> Result<bool, WorkspaceError> {
        self.reconcile_incoming_thread(&mut thread);
        let changed = self.projection.upsert_thread(thread.clone())?;
        if changed {
            self.emit_list_change(|revision| WorkspaceChange::ThreadUpserted { revision, thread });
        }
        Ok(changed)
    }

    pub fn remove_thread(&mut self, key: ThreadSessionKey) -> Result<bool, WorkspaceError> {
        let existed = self.projection.remove_thread(&key)?;
        if existed {
            self.emit_list_change(|revision| WorkspaceChange::ThreadRemoved { revision, key });
        }
        Ok(existed)
    }

    pub fn set_thread_pinned(
        &mut self,
        key: ThreadSessionKey,
        pinned: bool,
        pinned_at_ms: Option<i64>,
        pin_order_key: Option<String>,
    ) -> Result<bool, WorkspaceError> {
        if let Some(thread) =
            self.projection
                .set_thread_pinned(&key, pinned, pinned_at_ms, pin_order_key)?
        {
            self.emit_list_change(|revision| WorkspaceChange::ThreadUpserted { revision, thread });
            return Ok(true);
        }
        Ok(false)
    }

    pub fn set_thread_archived(
        &mut self,
        key: ThreadSessionKey,
        archived: bool,
        archived_at_ms: Option<i64>,
    ) -> Result<bool, WorkspaceError> {
        if let Some(thread) = self
            .projection
            .set_thread_archived(&key, archived, archived_at_ms)?
        {
            self.emit_list_change(|revision| WorkspaceChange::ThreadUpserted { revision, thread });
            return Ok(true);
        }
        Ok(false)
    }

    pub fn set_thread_folder(
        &mut self,
        key: ThreadSessionKey,
        folder_key: Option<String>,
    ) -> Result<bool, WorkspaceError> {
        if let Some(thread) = self.projection.set_thread_folder(&key, folder_key)? {
            self.emit_list_change(|revision| WorkspaceChange::ThreadUpserted { revision, thread });
            return Ok(true);
        }
        Ok(false)
    }

    pub fn query_threads(&self, filter: &ThreadListFilter) -> ThreadListSnapshot {
        self.projection
            .query_snapshot(filter, self.queue.revision())
    }

    pub fn project_groups(
        &self,
        preferred_environment_id: Option<&str>,
        include_archived: bool,
    ) -> Vec<ProjectGroupView> {
        self.projection
            .project_groups(preferred_environment_id, include_archived)
    }

    pub fn reset_session(
        &mut self,
        snapshot: ThreadSessionSnapshot,
        force: bool,
    ) -> Result<u64, WorkspaceError> {
        let key = snapshot.key.clone();
        let Some(base_revision) = self.sessions.reset_session(snapshot, force)? else {
            return Ok(self.queue.revision());
        };
        let rev = self.emit_session_change(&key, |revision| WorkspaceChange::SessionReset {
            revision,
            key: key.clone(),
            base_revision,
        });
        self.sync_thread_summary_from_session(&key);
        Ok(rev)
    }

    pub fn close_session(&mut self, key: ThreadSessionKey) -> Result<bool, WorkspaceError> {
        let existed = self.sessions.remove_session(&key)?;
        if existed {
            self.deferred_dirty_sessions.remove(&key);
            let revision = self.queue.bump_revision();
            if self.focus.is_session_visible(&key) {
                self.push_queue(WorkspaceChange::SessionRemoved { revision, key });
            } else if self.focus.active_thread.as_ref() == Some(&key) {
                // Keep a pending removal notice only while this closed session remains active.
                self.deferred_dirty_sessions.insert(key);
                self.suppressed_frozen_events = self.suppressed_frozen_events.saturating_add(1);
            } else {
                // Unfocused closed session needs no deferred invalidation and must not leak keys.
                self.suppressed_frozen_events = self.suppressed_frozen_events.saturating_add(1);
            }
        }
        Ok(existed)
    }

    pub fn get_session_snapshot(&self, key: &ThreadSessionKey) -> Option<ThreadSessionSnapshot> {
        self.sessions.snapshot(key)
    }

    pub fn upsert_session_item(
        &mut self,
        key: ThreadSessionKey,
        item: ConversationItem,
    ) -> Result<bool, WorkspaceError> {
        if let Some((normalized, evicted)) = self.sessions.upsert_item(&key, item)? {
            for evicted_id in evicted {
                self.emit_session_change(&key, |revision| WorkspaceChange::SessionItemRemoved {
                    revision,
                    key: key.clone(),
                    item_id: evicted_id,
                });
            }
            self.emit_session_change(&key, |revision| WorkspaceChange::SessionItemUpserted {
                revision,
                key: key.clone(),
                item: normalized,
            });
            return Ok(true);
        }
        Ok(false)
    }

    pub fn remove_session_item(
        &mut self,
        key: ThreadSessionKey,
        item_id: String,
    ) -> Result<bool, WorkspaceError> {
        let existed = self.sessions.remove_item(&key, &item_id)?;
        if existed {
            self.emit_session_change(&key, |revision| WorkspaceChange::SessionItemRemoved {
                revision,
                key: key.clone(),
                item_id,
            });
        }
        Ok(existed)
    }

    pub fn apply_streaming_delta(
        &mut self,
        key: ThreadSessionKey,
        delta: StreamingDelta,
    ) -> Result<StreamApplyOutcome, WorkspaceError> {
        let (mut outcome, applied) = self.sessions.apply_streaming_delta(&key, &delta)?;
        if let Some(applied_delta) = applied {
            let rev =
                self.emit_session_change(&key, |revision| WorkspaceChange::SessionTextDelta {
                    revision,
                    key: key.clone(),
                    item_id: applied_delta.item_id,
                    base: applied_delta.base,
                    offset_utf16: applied_delta.offset_utf16,
                    text: applied_delta.text,
                    is_final: applied_delta.is_final,
                });
            outcome.revision = rev;
        } else {
            outcome.revision = self.queue.revision();
        }
        Ok(outcome)
    }

    pub fn set_turn_status(
        &mut self,
        key: ThreadSessionKey,
        turn_id: Option<String>,
        status: TurnLifecycleStatus,
        error_message: Option<String>,
    ) -> Result<bool, WorkspaceError> {
        let (changed, effective) =
            self.sessions
                .set_turn_status(&key, turn_id.clone(), status, error_message.clone())?;
        if changed {
            self.emit_session_change(&key, |revision| WorkspaceChange::SessionTurnUpdated {
                revision,
                key: key.clone(),
                turn_id,
                status: effective,
                error_message,
            });
            self.sync_thread_summary_from_session(&key);
        }
        Ok(changed)
    }

    pub fn upsert_pending_approval(
        &mut self,
        key: ThreadSessionKey,
        approval: PendingApprovalCard,
    ) -> Result<bool, WorkspaceError> {
        let (card_changed, turn_changed, effective) = self
            .sessions
            .upsert_pending_approval(&key, approval.clone())?;
        if card_changed {
            self.emit_session_change(&key, |revision| WorkspaceChange::SessionApprovalUpserted {
                revision,
                key: key.clone(),
                approval,
            });
        }
        if turn_changed {
            self.emit_turn_if_changed(&key, effective);
        }
        if card_changed || turn_changed {
            self.sync_thread_summary_from_session(&key);
        }
        Ok(card_changed)
    }

    pub fn resolve_pending_approval(
        &mut self,
        key: ThreadSessionKey,
        request_id: String,
    ) -> Result<bool, WorkspaceError> {
        let (existed, turn_changed, effective) =
            self.sessions.resolve_pending_approval(&key, &request_id)?;
        if existed {
            self.emit_session_change(&key, |revision| WorkspaceChange::SessionApprovalResolved {
                revision,
                key: key.clone(),
                request_id,
            });
        }
        if turn_changed {
            self.emit_turn_if_changed(&key, effective);
        }
        if existed || turn_changed {
            self.sync_thread_summary_from_session(&key);
        }
        Ok(existed)
    }

    pub fn upsert_pending_ask(
        &mut self,
        key: ThreadSessionKey,
        ask: PendingAskCard,
    ) -> Result<bool, WorkspaceError> {
        let (card_changed, turn_changed, effective) =
            self.sessions.upsert_pending_ask(&key, ask.clone())?;
        if card_changed {
            self.emit_session_change(&key, |revision| WorkspaceChange::SessionAskUpserted {
                revision,
                key: key.clone(),
                ask,
            });
        }
        if turn_changed {
            self.emit_turn_if_changed(&key, effective);
        }
        if card_changed || turn_changed {
            self.sync_thread_summary_from_session(&key);
        }
        Ok(card_changed)
    }

    pub fn resolve_pending_ask(
        &mut self,
        key: ThreadSessionKey,
        request_id: String,
    ) -> Result<bool, WorkspaceError> {
        let (existed, turn_changed, effective) =
            self.sessions.resolve_pending_ask(&key, &request_id)?;
        if existed {
            self.emit_session_change(&key, |revision| WorkspaceChange::SessionAskResolved {
                revision,
                key: key.clone(),
                request_id,
            });
        }
        if turn_changed {
            self.emit_turn_if_changed(&key, effective);
        }
        if existed || turn_changed {
            self.sync_thread_summary_from_session(&key);
        }
        Ok(existed)
    }

    fn reconcile_incoming_thread(&self, thread: &mut ThreadSummary) {
        let key = thread.key();
        if let Some((approvals, asks, turn_status)) = self.sessions.pending_counts(&key) {
            let session_status = turn_status_to_thread_status(turn_status);
            let _ = apply_session_overlay(thread, approvals, asks, session_status);
        }
    }

    fn sync_thread_summary_from_session(&mut self, key: &ThreadSessionKey) {
        let Some((approvals, asks, turn_status)) = self.sessions.pending_counts(key) else {
            return;
        };
        let session_status = turn_status_to_thread_status(turn_status);
        if let Some(updated_thread) =
            self.projection
                .sync_pending_requests(key, approvals, asks, session_status)
        {
            self.emit_list_change(|revision| WorkspaceChange::ThreadUpserted {
                revision,
                thread: updated_thread,
            });
        }
    }
}

fn turn_status_to_thread_status(status: TurnLifecycleStatus) -> ThreadStatus {
    match status {
        TurnLifecycleStatus::Running => ThreadStatus::Working,
        TurnLifecycleStatus::Waiting => ThreadStatus::Waiting,
        TurnLifecycleStatus::NeedsInput => ThreadStatus::Input,
        TurnLifecycleStatus::Failed => ThreadStatus::Failed,
        TurnLifecycleStatus::Idle | TurnLifecycleStatus::Completed => ThreadStatus::Ready,
    }
}
