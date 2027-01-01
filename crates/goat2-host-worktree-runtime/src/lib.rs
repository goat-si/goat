//! Worktree runtime crate (`goat2-host-worktree-runtime`, L6; P16-1 Wave C2.2).
//!
//! Hosts storage cleanup runs, person handoff finish, keyed worktree removal, workspace restore,
//! and orphan fork cleanup above `goat2-host-core`.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use goat2_contracts::storage_cleanup::{
    CleanupPreviewResponse, ThreadWorkspaceRestoreResult, ThreadWorkspaceStatus,
    WorkspaceRestoreMode,
};
use goat2_contracts::{
    BuildOutputCleanup, CommandError, ThreadCard, ThreadId, ThreadWorkspace,
    WorktreeMcpHandoffResult, WorktreeRemoval,
};
use goat2_host_core::core::Host;
use goat2_host_core::worktree::WorktreeRuntimePort;
use goat2_host_core::worktree::cleanup_core::CommandAnswer;
use goat2_host_core::worktree::handoff_person::HandoffOptions;
use goat2_host_core::worktree::handoff_receipt::Receipt;
use goat2_host_core::worktree::remove_core::RemoveRefusal;
use goat2_host_core::worktree::remove_host::RemoveRequest;
use goat2_host_core::worktree::restore_core::RestoreError;

pub use goat2_host_core::{
    api, checkpoint, core, dev_import, engine, forge, mcp, pressure, projects, settings, stall,
    store, terminal, ws,
};

pub mod worktree;

/// Runtime dispatcher installed by `goat2-host` via `HostOptions::with_worktree_runtime`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WorktreeRuntimeDispatch;

#[async_trait]
impl WorktreeRuntimePort for WorktreeRuntimeDispatch {
    async fn cleanup_respond_and_publish(
        &self,
        host: &Host,
        preview_id: String,
        response: CleanupPreviewResponse,
        background: bool,
    ) -> Result<CommandAnswer, String> {
        worktree::cleanup_run::respond_and_publish(host, preview_id, response, background).await
    }

    async fn cleanup_run_command(
        &self,
        host: &Host,
        background: bool,
    ) -> Result<CommandAnswer, String> {
        worktree::cleanup_run::run_command(host, background).await
    }

    async fn cleanup_plan_facts(
        &self,
        host: &Host,
        git: &goat2_host_worktree::git::Git,
        ctx: &goat2_host_core::worktree::inventory::InventoryContext,
        facts: &[goat2_host_core::worktree::inventory::WorktreeFacts],
        rules: &goat2_contracts::storage_cleanup::WorktreeCleanupRules,
        now: i64,
    ) -> Vec<goat2_host_worktree::cleanup_core::Decision> {
        worktree::cleanup_run::plan_facts(host, git, ctx, facts, rules, now, None).await
    }

    fn cleanup_start_schedule(&self, host: &Host) {
        worktree::cleanup_run::start_schedule(host);
        worktree::build_reclaim::start(host);
    }

    async fn clean_build_outputs(
        &self,
        host: &Host,
        dry_run: bool,
    ) -> Result<BuildOutputCleanup, String> {
        worktree::build_reclaim::requested(host, dry_run).await
    }

    fn handoff_check_interrupt(
        &self,
        data_dir: &Path,
        point: &str,
    ) -> Result<(), Box<CommandError>> {
        worktree::handoff_person::check_interrupt(data_dir, point)
    }

    async fn handoff_finish(
        &self,
        host: &Host,
        card: &ThreadCard,
        workspace: &ThreadWorkspace,
        started_from_origin: bool,
        options: HandoffOptions,
        receipt: &mut Receipt,
        marker: &str,
    ) -> Result<WorktreeMcpHandoffResult, CommandError> {
        worktree::handoff_person::finish(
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

    async fn remove_worktree_keyed(
        &self,
        host: &Host,
        key: &str,
        args: &str,
        request: &RemoveRequest,
    ) -> Result<WorktreeRemoval, RemoveRefusal> {
        worktree::remove_host::host_remove_worktree_keyed(host, key, args, request).await
    }

    async fn remove_worktree_peer_keyed(
        &self,
        host: &Host,
        key: &str,
        args: &str,
        request: &RemoveRequest,
    ) -> Result<WorktreeRemoval, RemoveRefusal> {
        worktree::remove_host::host_remove_worktree_peer_keyed(host, key, args, request).await
    }

    async fn get_thread_workspace_status(
        &self,
        host: &Host,
        thread_id: &ThreadId,
    ) -> ThreadWorkspaceStatus {
        worktree::restore::get_thread_workspace_status(host, thread_id).await
    }

    async fn validate_peer_restore_workspace(
        &self,
        host: &Host,
        card: &ThreadCard,
    ) -> Result<PathBuf, CommandError> {
        worktree::restore::validate_peer_restore_workspace(host, card).await
    }

    async fn restore_thread_workspace(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        mode: WorkspaceRestoreMode,
    ) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
        worktree::restore::restore_thread_workspace(host, thread_id, mode).await
    }

    async fn restore_missing_for_start(
        &self,
        host: &Host,
        thread_id: &ThreadId,
    ) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
        worktree::restore::restore_missing_for_start(host, thread_id).await
    }

    async fn cleanup_orphan_forks(&self, host: &Host) {
        worktree::wiring_cleanup::cleanup_orphan_forks(host).await;
    }
}
