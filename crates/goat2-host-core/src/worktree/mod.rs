//! Moved to goat2-host-worktree (PART_HOT Wave 1b) and goat2-host-worktree-runtime (P16-1 Wave C2.2).
//!
//! Pure helpers live in L2 `goat2-host-worktree`; runtime operations (`cleanup_run`, `handoff_person`,
//! `remove_host`, `restore`, orphan fork cleanup) live in L6 `goat2-host-worktree-runtime` behind
//! [WorktreeRuntimePort] installed on `HostOptions::worktree_runtime` by `goat2-host`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::storage_cleanup::{
    CleanupPreviewResponse, ThreadWorkspaceRestoreResult, ThreadWorkspaceStatus,
    WorkspaceRestoreMode,
};
use goat2_contracts::{
    CommandError, ThreadCard, ThreadId, ThreadWorkspace, WorktreeMcpHandoffResult, WorktreeRemoval,
};

pub use goat2_host_worktree::*;

pub mod inventory;
pub mod wiring;

use crate::core::{Host, HostOptions};

/// Runtime worktree operations hosted in L6 `goat2-host-worktree-runtime`.
#[async_trait]
pub trait WorktreeRuntimePort: Send + Sync + 'static {
    async fn cleanup_respond_and_publish(
        &self,
        host: &Host,
        preview_id: String,
        response: CleanupPreviewResponse,
        background: bool,
    ) -> Result<cleanup_core::CommandAnswer, String>;

    async fn cleanup_run_command(
        &self,
        host: &Host,
        background: bool,
    ) -> Result<cleanup_core::CommandAnswer, String>;

    async fn cleanup_plan_facts(
        &self,
        host: &Host,
        git: &git::Git,
        ctx: &inventory::InventoryContext,
        facts: &[inventory::WorktreeFacts],
        rules: &goat2_contracts::storage_cleanup::WorktreeCleanupRules,
        now: i64,
    ) -> Vec<cleanup_core::Decision>;

    fn cleanup_start_schedule(&self, host: &Host);

    async fn clean_build_outputs(
        &self,
        host: &Host,
        dry_run: bool,
    ) -> Result<goat2_contracts::BuildOutputCleanup, String>;

    fn handoff_check_interrupt(
        &self,
        data_dir: &Path,
        point: &str,
    ) -> Result<(), Box<CommandError>>;

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors worktree::handoff_person::finish signature verbatim across the L6 port seam"
    )]
    async fn handoff_finish(
        &self,
        host: &Host,
        card: &ThreadCard,
        workspace: &ThreadWorkspace,
        started_from_origin: bool,
        options: handoff_person::HandoffOptions,
        receipt: &mut handoff_receipt::Receipt,
        marker: &str,
    ) -> Result<WorktreeMcpHandoffResult, CommandError>;

    async fn remove_worktree_keyed(
        &self,
        host: &Host,
        key: &str,
        args: &str,
        request: &remove_host::RemoveRequest,
    ) -> Result<WorktreeRemoval, remove_core::RemoveRefusal>;

    async fn remove_worktree_peer_keyed(
        &self,
        host: &Host,
        key: &str,
        args: &str,
        request: &remove_host::RemoveRequest,
    ) -> Result<WorktreeRemoval, remove_core::RemoveRefusal>;

    async fn get_thread_workspace_status(
        &self,
        host: &Host,
        thread_id: &ThreadId,
    ) -> ThreadWorkspaceStatus;

    async fn validate_peer_restore_workspace(
        &self,
        host: &Host,
        card: &ThreadCard,
    ) -> Result<PathBuf, CommandError>;

    async fn restore_thread_workspace(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        mode: WorkspaceRestoreMode,
    ) -> Result<ThreadWorkspaceRestoreResult, restore_core::RestoreError>;

    async fn restore_missing_for_start(
        &self,
        host: &Host,
        thread_id: &ThreadId,
    ) -> Result<ThreadWorkspaceRestoreResult, restore_core::RestoreError>;

    async fn cleanup_orphan_forks(&self, host: &Host);
}

impl HostOptions {
    /// Install the L6 worktree runtime (`goat2-host-worktree-runtime`, P16-1 C2.2).
    pub fn with_worktree_runtime(mut self, runtime: Arc<dyn WorktreeRuntimePort>) -> Self {
        self.worktree_runtime = Some(runtime);
        self
    }
}

pub mod cleanup_run {
    use goat2_contracts::storage_cleanup::CleanupPreviewResponse;

    pub use super::cleanup_core::*;

    pub async fn respond_and_publish(
        host: &crate::core::Host,
        preview_id: String,
        response: CleanupPreviewResponse,
        background: bool,
    ) -> Result<CommandAnswer, String> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => {
                rt.cleanup_respond_and_publish(host, preview_id, response, background)
                    .await
            }
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err("worktree runtime is not installed on this host".to_owned())
            }
        }
    }

    pub async fn run_command(
        host: &crate::core::Host,
        background: bool,
    ) -> Result<CommandAnswer, String> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => rt.cleanup_run_command(host, background).await,
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err("worktree runtime is not installed on this host".to_owned())
            }
        }
    }

    pub(crate) fn start_schedule(host: &crate::core::Host) {
        if let Some(rt) = &host.inner.opts.worktree_runtime {
            rt.cleanup_start_schedule(host);
        }
    }

    pub(crate) async fn plan_facts(
        host: &crate::core::Host,
        git: &super::git::Git,
        ctx: &super::inventory::InventoryContext,
        facts: &[super::inventory::WorktreeFacts],
        rules: &goat2_contracts::storage_cleanup::WorktreeCleanupRules,
        now: i64,
    ) -> Vec<Decision> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => {
                rt.cleanup_plan_facts(host, git, ctx, facts, rules, now)
                    .await
            }
            None => Vec::new(),
        }
    }
}

pub mod handoff_person {
    use std::path::Path;

    use goat2_contracts::{
        CommandError, ContinuationPrompt, ThreadCard, ThreadWorkspace, WorktreeMcpHandoffResult,
    };

    use crate::api::{Reason, command_error};
    use crate::core::Host;

    pub struct HandoffOptions {
        pub run_setup_script: Option<bool>,
        pub continuation_prompt: Option<ContinuationPrompt>,
    }

    pub(crate) fn check_interrupt(
        host: &Host,
        data_dir: &Path,
        point: &str,
    ) -> Result<(), Box<CommandError>> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => rt.handoff_check_interrupt(data_dir, point),
            None => Ok(()),
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors worktree::handoff_person::finish signature verbatim"
    )]
    pub(crate) async fn finish(
        host: &Host,
        card: &ThreadCard,
        workspace: &ThreadWorkspace,
        started_from_origin: bool,
        options: HandoffOptions,
        receipt: &mut super::handoff_receipt::Receipt,
        marker: &str,
    ) -> Result<WorktreeMcpHandoffResult, CommandError> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => {
                rt.handoff_finish(
                    host,
                    card,
                    workspace,
                    started_from_origin,
                    options,
                    receipt,
                    marker,
                )
                .await
            }
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err(command_error(
                    Reason::NotAvailable,
                    "worktree runtime is not installed on this host",
                ))
            }
        }
    }
}

pub mod remove_host {
    use std::path::PathBuf;

    use goat2_contracts::WorktreeRemoval;

    pub use super::remove_core::*;

    #[derive(Debug, Clone, Default)]
    pub struct RemoveRequest {
        pub path: Option<PathBuf>,
        pub thread_id: Option<String>,
        pub force: bool,
        pub delete_branch: bool,
        pub delete_unsaved_branch: bool,
        /// Apply cleanup's stricter managed/finished checks again under the removal lease.
        pub cleanup: bool,
        /// Set by `host_remove_worktree_keyed`: written right before the folder moves.
        pub pending: Option<PendingReceipt>,
    }

    #[derive(Debug, Clone)]
    pub struct PendingReceipt {
        pub data_dir: PathBuf,
        pub key: String,
        pub args: String,
        pub key_guard: std::sync::Arc<tokio::sync::OwnedMutexGuard<()>>,
    }

    pub async fn host_remove_worktree_keyed(
        host: &crate::core::Host,
        key: &str,
        args: &str,
        request: &RemoveRequest,
    ) -> Result<WorktreeRemoval, RemoveRefusal> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => rt.remove_worktree_keyed(host, key, args, request).await,
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err(RemoveRefusal::Unavailable(
                    "worktree runtime is not installed on this host".to_owned(),
                ))
            }
        }
    }

    pub async fn host_remove_worktree_peer_keyed(
        host: &crate::core::Host,
        key: &str,
        args: &str,
        request: &RemoveRequest,
    ) -> Result<WorktreeRemoval, RemoveRefusal> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => {
                rt.remove_worktree_peer_keyed(host, key, args, request)
                    .await
            }
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err(RemoveRefusal::Unavailable(
                    "worktree runtime is not installed on this host".to_owned(),
                ))
            }
        }
    }
}

pub mod restore {
    use std::path::PathBuf;

    use goat2_contracts::storage_cleanup::{
        ThreadWorkspaceRestoreResult, ThreadWorkspaceStatus, WorkspaceRestoreMode,
    };
    use goat2_contracts::{CommandError, ThreadCard, ThreadId, ThreadStatus, WorktreePreparation};

    pub use super::restore_core::{
        RestoreError, RestoreErrorKind, restore_notice, verify_restore_setup_script,
    };

    pub fn card_is_busy(host: &crate::core::Host, card: &ThreadCard) -> bool {
        let preparing = card.workspace.as_ref().is_some_and(|w| {
            matches!(
                w.preparation,
                Some(WorktreePreparation::Preparing | WorktreePreparation::Unknown(_))
            )
        });
        if card.active_run_id.is_some()
            || card.open_asks > 0
            || card.open_resends.unwrap_or(0) > 0
            || preparing
            || matches!(
                card.status,
                ThreadStatus::Queued
                    | ThreadStatus::Running
                    | ThreadStatus::NeedsYou
                    | ThreadStatus::Unknown(_)
            )
        {
            return true;
        }
        if host
            .inner
            .store
            .fold(&card.id)
            .is_some_and(|fold| fold.active_run_id.is_some())
        {
            return true;
        }
        host.inner
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&card.id)
            .is_some_and(|rt| {
                rt.busy
                    || rt.active_run.is_some()
                    || rt.start_gate.is_some()
                    || rt.live_subagents > 0
            })
    }

    pub async fn get_thread_workspace_status(
        host: &crate::core::Host,
        thread_id: &ThreadId,
    ) -> ThreadWorkspaceStatus {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => rt.get_thread_workspace_status(host, thread_id).await,
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                ThreadWorkspaceStatus {
                    thread_id: thread_id.clone(),
                    state: goat2_contracts::storage_cleanup::ThreadWorkspaceState::None,
                    worktree_path: None,
                    branch: None,
                    snapshot: None,
                    setup_incomplete: None,
                    recreatable: None,
                }
            }
        }
    }

    pub(crate) async fn validate_peer_restore_workspace(
        host: &crate::core::Host,
        card: &ThreadCard,
    ) -> Result<PathBuf, CommandError> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => rt.validate_peer_restore_workspace(host, card).await,
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    "worktree runtime is not installed on this host",
                ))
            }
        }
    }

    pub async fn restore_thread_workspace(
        host: &crate::core::Host,
        thread_id: &ThreadId,
        mode: WorkspaceRestoreMode,
    ) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => rt.restore_thread_workspace(host, thread_id, mode).await,
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err(RestoreError::passing(
                    RestoreErrorKind::Unavailable,
                    "worktree runtime is not installed on this host",
                ))
            }
        }
    }

    pub async fn restore_missing_for_start(
        host: &crate::core::Host,
        thread_id: &ThreadId,
    ) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
        match &host.inner.opts.worktree_runtime {
            Some(rt) => rt.restore_missing_for_start(host, thread_id).await,
            None => {
                tracing::warn!("worktree runtime is not installed on this host");
                Err(RestoreError::passing(
                    RestoreErrorKind::Unavailable,
                    "worktree runtime is not installed on this host",
                ))
            }
        }
    }
}
