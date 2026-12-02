//! The Part 1 MCP paths' effects ([McpHost] for [Host]). Authority comes from the caller
//! (token -> thread -> active run): a thread may only send to, read, wait on and stop its own
//! children; a worker may not start children (depth 1); a parent runs at most 4 children.
//!
//! Strict internal module DAG:
//! `helpers` -> `{threads_selection, providers, worktree, workspace, projects, screen, code_mode,
//! schedules, environment, threads_control, attachments, handoff}`
//! -> `{threads_continue, threads_extra}` -> `threads` -> `mod`.

mod attachments;
mod code_mode;
mod environment;
mod handoff;
mod helpers;
mod projects;
mod providers;
mod schedules;
mod screen;
mod threads;
mod threads_continue;
mod threads_control;
mod threads_extra;
mod threads_selection;
mod workspace;
mod worktree;

#[cfg(test)]
mod handoff_tests;
#[cfg(test)]
mod mcp3b_contract_tests;
#[cfg(test)]
mod paging_tests;
#[cfg(test)]
mod screen_host_tests;
#[cfg(test)]
mod screen_tests;

pub(crate) use threads_selection::task_with_role_prefix;

use async_trait::async_trait;
use goat2_contracts::{
    AppearanceThemeSetInput, DecisionAnswerInput, DecisionEscalateInput, MachineColorSetInput,
    ProjectListInput, ProjectReadInput, RequestSecretInput, ScreenCellActionKind, ScreenRunRequest,
    ScreenRunStatus, ThreadId, ThreadOrganizeInput,
};

use crate::api::{
    AppearanceThemeReadArgs, AttachmentDiscardArgs, AttachmentPendingListArgs,
    AttachmentPrepareUploadArgs, BotNotesChangeArgs, BotNotesReadArgs, Caller, DecisionRequestArgs,
    EnvironmentSettingsReadArgs, EnvironmentSettingsUpdateArgs, EnvironmentUsageArgs,
    HandoffObservation, HandoffWithdrawArgs, HostDiagnosticsArgs, HostStatusArgs, HtmlRenderArgs,
    MachineConnectArgs, MachineForgetArgs, MachineStatusArgs, MachineTrustArgs, McpGrant, McpHost,
    MemoryEditArgs, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs, MemorySearchArgs,
    MemorySourceArgs, MemoryStatusArgs, OriginReportArgs, ProjectCreateArgs, ProjectUpdateArgs,
    ProviderCheckArgs, ProviderListArgs, ProviderSetDefaultArgs, ProviderSetEnabledArgs,
    ProviderUpdateArgs, QueuedRunStartArgs, ReportResultArgs, RequestAskArgs, SurfaceError,
    SurfaceResult, TaskCancelArgs, TaskCreateArgs, TaskReadArgs, TerminalHandleKeyedArgs,
    TerminalListArgs, TerminalOpenArgs, TerminalReadArgs, TerminalWriteArgs, ThreadForkArgs,
    ThreadInterruptArgs, ThreadLaunchArgs, ThreadListArgs, ThreadMergeBackArgs, ThreadReadArgs,
    ThreadSearchArgs, ThreadSendArgs, ThreadSendAttachmentsArgs, ThreadStartMcpInput,
    ThreadStatusArgs, ThreadStopArgs, ThreadUnwatchArgs, ThreadWaitArgs, UserSendArgs,
    WorkspaceListArgs, WorkspaceReadArgs, WorkspaceSearchArgs, WorkspaceWriteArgs,
    WorktreeCleanupArgs, WorktreeInventoryArgs, WorktreeListArgs, WorktreeRemoveArgs,
};
use crate::core::Host;

#[async_trait]
impl McpHost for Host {
    async fn provider_list(&self, caller: &Caller, args: ProviderListArgs) -> SurfaceResult {
        self.op_provider_list(caller, args).await
    }

    async fn authorize_terminal_operate(
        &self,
        caller: &Caller,
        path: &str,
        handle: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        crate::core::mcp_terminal::authorize_operate(self, caller, path, handle).await
    }

    async fn terminal_list(&self, caller: &Caller, args: TerminalListArgs) -> SurfaceResult {
        crate::core::mcp_terminal::list(self, caller, args).await
    }

    async fn terminal_read(&self, caller: &Caller, args: TerminalReadArgs) -> SurfaceResult {
        crate::core::mcp_terminal::read(self, caller, args).await
    }

    async fn terminal_open(&self, caller: &Caller, args: TerminalOpenArgs) -> SurfaceResult {
        crate::core::mcp_terminal::open(self, caller, args).await
    }

    async fn terminal_write(&self, caller: &Caller, args: TerminalWriteArgs) -> SurfaceResult {
        crate::core::mcp_terminal::write(self, caller, args).await
    }

    async fn terminal_clear(
        &self,
        caller: &Caller,
        args: TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        crate::core::mcp_terminal::clear(self, caller, args).await
    }

    async fn terminal_restart(
        &self,
        caller: &Caller,
        args: TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        crate::core::mcp_terminal::restart(self, caller, args).await
    }

    async fn terminal_close(
        &self,
        caller: &Caller,
        args: TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        crate::core::mcp_terminal::close(self, caller, args).await
    }

    async fn worktree_list(&self, caller: &Caller, args: WorktreeListArgs) -> SurfaceResult {
        self.op_worktree_list(caller, args).await
    }

    async fn worktree_inventory(
        &self,
        caller: &Caller,
        args: WorktreeInventoryArgs,
    ) -> SurfaceResult {
        self.op_worktree_inventory(caller, args).await
    }

    async fn authorize_worktree_remove(
        &self,
        caller: &Caller,
        _arg0: &WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_worktree_remove(caller, _arg0).await
    }

    async fn worktree_remove(&self, caller: &Caller, args: WorktreeRemoveArgs) -> SurfaceResult {
        self.op_worktree_remove(caller, args).await
    }

    async fn authorize_worktree_cleanup(
        &self,
        caller: &Caller,
        args: &WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_worktree_cleanup(caller, args).await
    }

    async fn worktree_cleanup(&self, caller: &Caller, args: WorktreeCleanupArgs) -> SurfaceResult {
        self.op_worktree_cleanup(caller, args).await
    }

    async fn workspace_search(&self, caller: &Caller, args: WorkspaceSearchArgs) -> SurfaceResult {
        self.op_workspace_search(caller, args).await
    }

    async fn authorize_workspace_write(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_workspace_write(caller, args).await
    }

    async fn workspace_write(&self, caller: &Caller, args: WorkspaceWriteArgs) -> SurfaceResult {
        self.op_workspace_write(caller, args).await
    }

    async fn workspace_read(&self, caller: &Caller, args: WorkspaceReadArgs) -> SurfaceResult {
        self.op_workspace_read(caller, args).await
    }

    async fn workspace_list(&self, caller: &Caller, args: WorkspaceListArgs) -> SurfaceResult {
        self.op_workspace_list(caller, args).await
    }

    async fn project_list(&self, _arg0: &Caller, args: ProjectListInput) -> SurfaceResult {
        self.op_project_list(_arg0, args).await
    }

    async fn authorize_project_create(
        &self,
        caller: &Caller,
        _arg0: &ProjectCreateArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_project_create(caller, _arg0).await
    }

    async fn project_create(&self, caller: &Caller, args: ProjectCreateArgs) -> SurfaceResult {
        self.op_project_create(caller, args).await
    }

    async fn authorize_project_update(
        &self,
        caller: &Caller,
        _arg0: &ProjectUpdateArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_project_update(caller, _arg0).await
    }

    async fn project_update(&self, caller: &Caller, args: ProjectUpdateArgs) -> SurfaceResult {
        self.op_project_update(caller, args).await
    }

    async fn project_read(&self, _arg0: &Caller, args: ProjectReadInput) -> SurfaceResult {
        self.op_project_read(_arg0, args).await
    }

    async fn handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError> {
        self.op_handoff_read(thread, handoff_id).await
    }

    fn data_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }

    fn keys(&self) -> Option<crate::mcp::keys::KeysHandle> {
        Some(Host::keys(self))
    }

    fn grant(&self, token: &str) -> Option<McpGrant> {
        self.op_grant(token)
    }

    async fn caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError> {
        self.op_caller(grant).await
    }

    async fn screen_run(
        &self,
        caller: &Caller,
        args: ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        self.op_screen_run(caller, args, screen_capable).await
    }

    async fn thread_start(&self, caller: &Caller, args: ThreadStartMcpInput) -> SurfaceResult {
        self.op_thread_start(caller, args).await
    }

    async fn thread_send(&self, caller: &Caller, args: ThreadSendArgs) -> SurfaceResult {
        self.op_thread_send(caller, args).await
    }

    async fn thread_read(&self, caller: &Caller, args: ThreadReadArgs) -> SurfaceResult {
        self.op_thread_read(caller, args).await
    }

    async fn thread_list(&self, caller: &Caller, args: ThreadListArgs) -> SurfaceResult {
        self.op_thread_list(caller, args).await
    }

    async fn thread_wait(&self, caller: &Caller, args: ThreadWaitArgs) -> SurfaceResult {
        self.op_thread_wait(caller, args).await
    }

    async fn authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_thread_interrupt(caller, args).await
    }

    async fn thread_interrupt(&self, caller: &Caller, args: ThreadInterruptArgs) -> SurfaceResult {
        self.op_thread_interrupt(caller, args).await
    }

    async fn thread_stop(&self, caller: &Caller, args: ThreadStopArgs) -> SurfaceResult {
        self.op_thread_stop(caller, args).await
    }

    async fn report_result(&self, caller: &Caller, args: ReportResultArgs) -> SurfaceResult {
        self.op_report_result(caller, args).await
    }

    async fn thread_launch(&self, caller: &Caller, args: ThreadLaunchArgs) -> SurfaceResult {
        crate::mcp::remote_dispatch::thread_launch(self, caller, args).await
    }

    async fn task_create(&self, caller: &Caller, args: TaskCreateArgs) -> SurfaceResult {
        crate::mcp::remote_dispatch::task_create(self, caller, args).await
    }

    async fn thread_status(&self, caller: &Caller, args: ThreadStatusArgs) -> SurfaceResult {
        crate::mcp::remote_dispatch::thread_status(self, caller, args).await
    }

    async fn origin_report(&self, caller: &Caller, args: OriginReportArgs) -> SurfaceResult {
        crate::mcp::remote_dispatch::origin_report(self, caller, args).await
    }

    async fn memory_search(&self, caller: &Caller, args: MemorySearchArgs) -> SurfaceResult {
        crate::memory::mcp::handle_search(&self.inner.memory, caller, args).await
    }

    async fn memory_read(&self, caller: &Caller, args: MemoryReadArgs) -> SurfaceResult {
        crate::memory::mcp::handle_read(&self.inner.memory, caller, args).await
    }

    async fn memory_edit(&self, caller: &Caller, args: MemoryEditArgs) -> SurfaceResult {
        crate::memory::mcp::handle_edit(&self.inner.memory, caller, args).await
    }

    async fn memory_remember(&self, caller: &Caller, args: MemoryRememberArgs) -> SurfaceResult {
        let card = self.inner.store.card(&caller.thread_id);
        let default_project = Some(crate::memory::mcp::derive_project_key(
            card.as_ref()
                .and_then(|c| c.project_id.as_ref().map(|p| p.as_str())),
            card.as_ref().map(|c| c.engine.cwd.as_str()),
            &caller.thread_id,
        ));
        crate::memory::mcp::handle_remember(&self.inner.memory, caller, args, default_project).await
    }

    async fn memory_forget(&self, caller: &Caller, args: MemoryForgetArgs) -> SurfaceResult {
        crate::memory::mcp::handle_forget(&self.inner.memory, caller, args).await
    }

    async fn memory_source(&self, caller: &Caller, args: MemorySourceArgs) -> SurfaceResult {
        crate::memory::mcp::handle_source(&self.inner.memory, caller, args).await
    }

    async fn memory_status(&self, caller: &Caller, _args: MemoryStatusArgs) -> SurfaceResult {
        crate::memory::mcp::handle_status(&self.inner.memory, caller).await
    }

    async fn authorize_schedule_write(
        &self,
        caller: &Caller,
        path: &str,
        target_task_id: Option<&str>,
        mutates_execution: bool,
    ) -> Result<(), SurfaceResult> {
        self.op_authorize_schedule_write(caller, path, target_task_id, mutates_execution)
            .await
    }

    async fn schedule_create(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        self.op_schedule_create(caller, args).await
    }

    async fn schedule_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleListArgs,
    ) -> SurfaceResult {
        self.op_schedule_list(caller, args).await
    }

    async fn schedule_update(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        self.op_schedule_update(caller, args).await
    }

    async fn schedule_delete(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        self.op_schedule_delete(caller, args).await
    }

    async fn schedule_run(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleRunArgs,
    ) -> SurfaceResult {
        self.op_schedule_run(caller, args).await
    }

    async fn schedule_delivery_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        self.op_schedule_delivery_list(caller, args).await
    }

    async fn scheduler_status(
        &self,
        _caller: &Caller,
        args: crate::mcp::schedule::SchedulerStatusArgs,
    ) -> SurfaceResult {
        self.op_scheduler_status(_caller, args).await
    }

    async fn user_send(&self, caller: &Caller, args: UserSendArgs) -> SurfaceResult {
        self.op_user_send(caller, args).await
    }

    async fn authorize_thread_fork(
        &self,
        caller: &Caller,
        args: &ThreadForkArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_thread_fork(caller, args).await
    }

    async fn thread_fork(&self, caller: &Caller, args: ThreadForkArgs) -> SurfaceResult {
        self.op_thread_fork(caller, args).await
    }

    async fn authorize_thread_merge_back(
        &self,
        caller: &Caller,
        args: &ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_thread_merge_back(caller, args).await
    }

    async fn thread_merge_back(&self, caller: &Caller, args: ThreadMergeBackArgs) -> SurfaceResult {
        self.op_thread_merge_back(caller, args).await
    }

    async fn authorize_thread_organize(
        &self,
        caller: &Caller,
        args: &ThreadOrganizeInput,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_thread_organize(caller, args).await
    }

    /// v1 `goat_thread_organize` (apps/server/src/mcp/toolkits/thread/handlers.ts:452-491).
    /// Settling the caller during its turn arms an end-of-turn settle and answers
    /// `settlesWhenTurnEnds` (v1 ThreadManagementService.ts:1661-1673); other actions
    /// return the card's `appliedSeq` as `sequence`.
    async fn thread_organize(&self, caller: &Caller, args: ThreadOrganizeInput) -> SurfaceResult {
        self.op_thread_organize(caller, args).await
    }

    /// v1 apps/server/src/mcp/toolkits/html/handlers.ts:26-50, 80-95 @916b5ccc1b2: the caller's
    /// own thread only; exactly one of html and path; a path only from a full-access thread
    /// (the host reads the file for the caller, so a supervised thread passes the HTML its
    /// provider already let it read).
    async fn html_render(&self, caller: &Caller, args: HtmlRenderArgs) -> SurfaceResult {
        self.op_html_render(caller, args).await
    }

    async fn request_ask(&self, caller: &Caller, args: RequestAskArgs) -> SurfaceResult {
        self.op_request_ask(caller, args).await
    }

    async fn bot_notes_read(&self, caller: &Caller, args: BotNotesReadArgs) -> SurfaceResult {
        crate::bot::mcp::notes_read(self, caller, args).await
    }

    async fn bot_notes_change(&self, caller: &Caller, args: BotNotesChangeArgs) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::mcp::notes_change(self, caller, args).await
    }

    async fn authorize_attachment_prepare_upload(
        &self,
        caller: &Caller,
        _arg0: &AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_attachment_prepare_upload(caller, _arg0)
            .await
    }

    /// v1 `goat_attachment_prepare_upload` (toolkits/attachment/handlers.ts:131-143): the upload is
    /// the calling thread's, made by it. Its record keeps the caller-namespaced key, so the same
    /// key and arguments answer the same claim (after a restart too; a discarded one with
    /// `expiresAt` 0), other arguments are a conflict.
    async fn attachment_prepare_upload(
        &self,
        caller: &Caller,
        args: AttachmentPrepareUploadArgs,
    ) -> SurfaceResult {
        self.op_attachment_prepare_upload(caller, args).await
    }

    /// v1 `goat_attachment_pending_list` (handlers.ts:144-158): the caller's unsent uploads in its
    /// own thread, whether their bytes arrived, and no URL or token.
    async fn attachment_pending_list(
        &self,
        caller: &Caller,
        _arg0: AttachmentPendingListArgs,
    ) -> SurfaceResult {
        self.op_attachment_pending_list(caller, _arg0).await
    }

    /// v1 `goat_attachment_discard` (handlers.ts:159-188): only the caller that prepared it; a
    /// failed removal leaves the record, so discarding again works.
    async fn attachment_discard(
        &self,
        caller: &Caller,
        args: AttachmentDiscardArgs,
    ) -> SurfaceResult {
        self.op_attachment_discard(caller, args).await
    }

    async fn authorize_thread_send_attachments(
        &self,
        caller: &Caller,
        args: &ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_thread_send_attachments(caller, args)
            .await
    }

    /// v1 `goat_thread_send_attachments` (handlers.ts:189-245) through the person's send_input path
    /// (validation, binding and the command's dedupe are that path's), to the caller's own thread.
    async fn thread_send_attachments(
        &self,
        caller: &Caller,
        args: ThreadSendAttachmentsArgs,
    ) -> SurfaceResult {
        self.op_thread_send_attachments(caller, args).await
    }

    async fn mcp_host_status(&self, _caller: &Caller, args: HostStatusArgs) -> SurfaceResult {
        crate::mcp::host_status::execute(self, args).await
    }

    async fn mcp_host_diagnostics(
        &self,
        _caller: &Caller,
        args: HostDiagnosticsArgs,
    ) -> SurfaceResult {
        self.op_mcp_host_diagnostics(_caller, args).await
    }

    async fn authorize_queued_run_start(
        &self,
        caller: &Caller,
        args: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError> {
        self.op_authorize_queued_run_start(caller, args).await
    }

    async fn queued_run_start(&self, caller: &Caller, args: QueuedRunStartArgs) -> SurfaceResult {
        self.op_queued_run_start(caller, args).await
    }

    /// `handoff.create` / `request_secret` (`goat_handoff_create`): opens a value-free secret
    /// request card (`RequestOpened` kind `secret`) in the caller's thread, or reports the
    /// status of an existing card named by `clientRequestId`. No secret value is ever stored in
    /// the log or returned here.
    async fn handoff_create(&self, caller: &Caller, args: RequestSecretInput) -> SurfaceResult {
        self.op_handoff_create(caller, args).await
    }

    /// `handoff.withdraw` / `goat_handoff_withdraw` (v1 `Handoffs.withdraw`,
    /// `openHandoffEnds.ts:22-27`): withdraws an open request this thread asked for, leaving
    /// browser/computer-use handoffs and already-resolved requests untouched.
    async fn handoff_withdraw(&self, caller: &Caller, args: HandoffWithdrawArgs) -> SurfaceResult {
        self.op_handoff_withdraw(caller, args).await
    }

    async fn decision_list(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionListArgs,
    ) -> SurfaceResult {
        crate::bot::decisions::list(self, caller, args).await
    }

    async fn decision_read(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionReadArgs,
    ) -> SurfaceResult {
        crate::bot::decisions::read(self, caller, args).await
    }

    async fn decision_answer(&self, caller: &Caller, args: DecisionAnswerInput) -> SurfaceResult {
        // Fenced like every MCP write: an answer from a run that has already ended is refused,
        // and the run cannot end while the answer is being committed.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::answer(self, caller, args).await
    }

    async fn decision_escalate(
        &self,
        caller: &Caller,
        args: DecisionEscalateInput,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::escalate(self, caller, args).await
    }

    #[allow(clippy::result_large_err)]
    async fn authorize_control_write(
        &self,
        caller: &Caller,
        path: &str,
        target: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        Host::authorize_control_write(self, caller, path, target).await
    }

    #[allow(clippy::result_large_err)]
    async fn precheck_appearance_write(
        &self,
        _caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::appearance::mcp::precheck(self, path, args)
    }

    async fn environment_settings_read(
        &self,
        caller: &Caller,
        args: EnvironmentSettingsReadArgs,
    ) -> SurfaceResult {
        crate::control::settings::read(self, caller, args).await
    }

    async fn environment_settings_update(
        &self,
        caller: &Caller,
        args: EnvironmentSettingsUpdateArgs,
    ) -> SurfaceResult {
        crate::control::settings::update(self, caller, args).await
    }

    async fn environment_usage(
        &self,
        _caller: &Caller,
        args: EnvironmentUsageArgs,
    ) -> SurfaceResult {
        self.op_environment_usage(_caller, args).await
    }

    async fn provider_set_enabled(
        &self,
        caller: &Caller,
        args: ProviderSetEnabledArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_enabled(self, caller, args).await
    }

    async fn provider_update(&self, caller: &Caller, args: ProviderUpdateArgs) -> SurfaceResult {
        crate::control::provider::update(self, caller, args).await
    }

    async fn resolve_code_mode_exposed(&self, grant: &McpGrant) -> bool {
        self.op_resolve_code_mode_exposed(grant).await
    }

    fn sandbox_gate_reason(&self) -> Option<String> {
        self.op_sandbox_gate_reason()
    }

    fn is_code_mode_disabled_live(&self, grant: &McpGrant) -> bool {
        self.op_is_code_mode_disabled_live(grant)
    }

    fn provider_version(&self, grant: &McpGrant) -> Option<String> {
        self.op_provider_version(grant)
    }

    fn record_mcp_initialize(
        &self,
        grant: &McpGrant,
        client_name: Option<&str>,
        has_native_code_mode: bool,
    ) {
        self.op_record_mcp_initialize(grant, client_name, has_native_code_mode)
    }

    fn screen_supervisor(&self) -> Option<std::sync::Arc<crate::screen::supervisor::Supervisor>> {
        Some(self.inner.screen.clone())
    }

    fn cell_journals(&self) -> Option<std::sync::Arc<crate::screen::journal::CellJournalStore>> {
        Some(self.inner.cell_journals.clone())
    }

    fn ephemeral_scripts(
        &self,
    ) -> Option<std::sync::Arc<crate::screen::journal::EphemeralScriptStore>> {
        Some(self.inner.ephemeral_scripts.clone())
    }

    fn turn_code_task_count(
        &self,
        caller: &Caller,
    ) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        self.op_turn_code_task_count(caller)
    }

    fn redact_text(&self, text: &str) -> String {
        self.op_redact_text(text)
    }

    async fn record_code_cell_item(
        &self,
        caller: &Caller,
        cell_id: &str,
        status: ScreenRunStatus,
        action: ScreenCellActionKind,
        started_at: String,
        duration_ms: u64,
    ) {
        self.op_record_code_cell_item(caller, cell_id, status, action, started_at, duration_ms)
            .await
    }

    async fn provider_set_default(
        &self,
        caller: &Caller,
        args: ProviderSetDefaultArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_default(self, caller, args).await
    }

    async fn provider_check(&self, caller: &Caller, args: ProviderCheckArgs) -> SurfaceResult {
        crate::control::provider::check(self, caller, args).await
    }

    async fn machine_status(&self, caller: &Caller, args: MachineStatusArgs) -> SurfaceResult {
        crate::control::machine::status(self, caller, args).await
    }

    async fn machine_connect(&self, caller: &Caller, args: MachineConnectArgs) -> SurfaceResult {
        crate::control::machine::connect(self, caller, args).await
    }

    async fn machine_trust(&self, caller: &Caller, args: MachineTrustArgs) -> SurfaceResult {
        crate::control::machine::trust(self, caller, args).await
    }

    async fn machine_forget(&self, caller: &Caller, args: MachineForgetArgs) -> SurfaceResult {
        crate::control::machine::forget(self, caller, args).await
    }

    async fn decision_request(&self, caller: &Caller, args: DecisionRequestArgs) -> SurfaceResult {
        self.op_decision_request(caller, args).await
    }

    async fn task_read(&self, caller: &Caller, args: TaskReadArgs) -> SurfaceResult {
        self.op_task_read(caller, args).await
    }

    async fn task_cancel(&self, caller: &Caller, args: TaskCancelArgs) -> SurfaceResult {
        self.op_task_cancel(caller, args).await
    }

    async fn thread_search(&self, caller: &Caller, args: ThreadSearchArgs) -> SurfaceResult {
        self.op_thread_search(caller, args).await
    }

    async fn thread_unwatch(&self, caller: &Caller, args: ThreadUnwatchArgs) -> SurfaceResult {
        self.op_thread_unwatch(caller, args).await
    }

    async fn dispatch_extra(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        crate::mcp::extra_dispatch::handle_host(self, caller, path, args).await
    }

    async fn appearance_theme_read(
        &self,
        _caller: &Caller,
        _args: AppearanceThemeReadArgs,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_read(self).await
    }

    async fn appearance_theme_set(
        &self,
        _caller: &Caller,
        args: AppearanceThemeSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_set(self, args).await
    }

    async fn machine_color_set(
        &self,
        _caller: &Caller,
        args: MachineColorSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::machine_color_set(self, args).await
    }
}
