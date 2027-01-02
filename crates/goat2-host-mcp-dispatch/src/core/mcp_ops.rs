//! The Part 1+ MCP paths' effects ([McpHost] for [Host]). Authority comes from the caller
//! (token -> thread -> active run): a thread may only send to, read, wait on and stop its own
//! children; a worker may not start children (depth 1); a parent runs up to its configured
//! concurrent child budget (default `DEFAULT_MAX_CHILDREN_PER_PARENT` = 32).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::limits::{
    BLOB_THRESHOLD_BYTES, NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS,
};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    AppearanceThemeSetInput, ChildStarted, ClientFrame, CodeRunInnerCall, CommandError,
    CommandValue, DecisionAnswerInput, DecisionEscalateInput, DiscordToolGate, EngineConfig,
    InputSource, ItemId, LogEvent, MachineColorSetInput, ParentRef, ProjectReadInput,
    REQUEST_SECRET_DEFAULT_TIMEOUT_MS, RequestId, RequestKind, RequestOpened, RequestOrigin,
    RequestOutcome, RequestResolved, RequestSecret, RequestSecretDelivery, RequestSecretInput,
    ScreenCellActionKind, ScreenRunRequest, ScreenRunStatus, SecretDelivery, SecretRequestKind,
    SecretRequestKindKnown, SlackToolGate, StartMode, TelegramToolGate, ThreadCard, ThreadId,
    ThreadKind, ThreadOrganizeInput, UserNotified,
};
use goat2_host_kit::output_spill::SavedOutput;
use goat2_host_ports::brain_deadline::BrainDeadline;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_host_ports::mcp::aside_answers::AsideAnswer;
use goat2_host_ports::remote_symmetry::RemoteRepoMapTarget;
use serde_json::{Value, json};

use super::actor::{InputAck, Msg, NewInput};
use super::commands::{NewThread, ask};
use super::mcp_terminal;
use super::peer_exec::*;
use super::schedule_writes::*;
use super::thread_list::*;
use super::{ChildOutcome, Host};
use crate::McpSurface;
use crate::api::*;
use crate::assets::AssetService;
use crate::auth::ClientTokenGrant;
use crate::bot::decisions::{DecisionListArgs, DecisionReadArgs};
use crate::control::{accounts, decommission, machine, provider, provider_diagnosis, settings};
use crate::diagnostics::HostDiagnostics;
use crate::mcp::keys::KeysHandle;
use crate::mcp::outbound::MCP_LIST_PAGE_MAX_BYTES;
use crate::mcp::remote_dispatch;
use crate::mcp::schedule::{
    ScheduleCreateArgs, ScheduleDeleteArgs, ScheduleDeliveryListArgs, ScheduleListArgs,
    ScheduleRunArgs, ScheduleTestFilterArgs, ScheduleUpdateArgs, SchedulerStatusArgs,
};
use crate::screen::journal::{CellJournalStore, EphemeralScriptStore};
use crate::screen::supervisor::Supervisor;
use crate::skills::builtin::{code_mode_off, effective_code_mode};
use crate::util::new_id;

// MCP effects by topic. Submodules read this module's names through `use super::*;` and selected
// items are re-exported here so `mcp_ops::<item>` paths hold.
mod aside_bridge;
mod attachments_requests;
mod bot_decisions;
mod channel_tools;
mod child_start;
mod child_wait;
mod connectors;
mod decisions_tasks;
mod environment;
pub(crate) mod event_routines;
mod guards;
mod handoffs;
mod host_surface;
mod image_metadata;
mod inbox_watch;
mod long_output;
mod mailbox;
mod memory;
mod organize;
mod peer_search;
pub(crate) mod pre_program_checkpoint;
mod projects;
mod provider_list;
mod provider_list_compact;
mod providers_worktrees;
mod repo_map;
mod schedule_queries;
mod schedules;
mod screen_run;
mod slack;
mod summaries;
mod thread_actions;
mod thread_control;
mod thread_read_wait;
mod thread_search;
mod thread_send;
mod thread_start;
mod waits;
mod workspace;
mod workspace_files;

use self::child_start::*;
pub(crate) use self::guards::render_permits;
use self::guards::*;
#[cfg(test)]
use self::screen_run::image_size;
use self::summaries::*;
pub(crate) use self::thread_send::sent_message_preview;
use self::workspace::*;

// `outside_client_for_caller`, `is_plan_mode_key` and `is_plan_mode_option_id` live in
// goat2-host-ports.
pub(crate) use goat2_host_ports::core::mcp_ops::outside_client_for_caller;

#[async_trait]
impl McpHost for McpSurface {
    fn call_busy(&self) -> Option<Box<dyn std::any::Any + Send>> {
        Some(Box::new(self.stall_recorder().busy()))
    }
    fn note_read_result(&self, c: &Caller, v: &Value) {
        self.note_private_output_read(&c.thread_id, v);
    }
    fn bot_proposals_enabled(&self) -> bool {
        self.options().bot_proposals_enabled
    }
    fn may_send_thread_to(&self, thread: &ThreadId, receiver: &str) -> bool {
        self.may_send_thread_to_id(thread, receiver)
    }
    async fn screen_tool_result(&self, g: &McpGrant, p: &str, a: &Value, v: Value) -> Value {
        self.mcp_screen_tool_result(g, p, a, v).await
    }
    async fn screen_tools_enabled(&self) -> bool {
        self.mcp_screen_tools_enabled().await
    }
    fn artifacts_enabled(&self) -> bool {
        self.artifact_store().is_some()
    }
    fn asset_service(&self) -> Option<Arc<AssetService>> {
        Some(self.files_state().assets().clone())
    }
    async fn media_caller_context(&self, c: &Caller) -> Option<MediaCallerContext> {
        <Host as WsHost>::thread_media_context(self, &c.thread_id).await
    }
    // Channels & connectors
    fn slack_tool_gate(&self, c: Option<&Caller>) -> SlackToolGate {
        c.map_or_else(Default::default, |caller| slack::gate(self, caller))
    }
    async fn slack_tool(&self, c: &Caller, p: &str, a: Value) -> SurfaceResult {
        self.mcp_slack_tool(c, p, a).await
    }
    fn discord_tool_gate(&self) -> DiscordToolGate {
        self.mcp_discord_tool_gate()
    }
    fn telegram_tool_gate(&self) -> TelegramToolGate {
        self.mcp_telegram_tool_gate()
    }
    async fn authorize_channel_action(
        &self,
        c: &Caller,
        p: &str,
        a: &Value,
    ) -> Result<String, SurfaceResult> {
        channel_tools::channel_action(self, c, p, a).await
    }
    async fn discord_tool(&self, c: &Caller, p: &str, a: Value) -> SurfaceResult {
        channel_tools::run(self, c, p, a).await
    }
    async fn telegram_tool(&self, c: &Caller, p: &str, a: Value) -> SurfaceResult {
        channel_tools::run(self, c, p, a).await
    }
    async fn connector_tool(&self, c: &Caller, p: &str, a: Value) -> SurfaceResult {
        self.mcp_connector_tool(c, p, a).await
    }
    async fn provider_list(&self, c: &Caller, a: ProviderListArgs) -> SurfaceResult {
        self.mcp_provider_list(c, a).await
    }
    // Terminals
    async fn authorize_terminal_operate(
        &self,
        c: &Caller,
        p: &str,
        h: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        mcp_terminal::authorize_operate(self, c, p, h).await
    }
    async fn terminal_list(&self, c: &Caller, a: TerminalListArgs) -> SurfaceResult {
        self.mcp_terminal_list(c, a).await
    }
    async fn terminal_read(&self, c: &Caller, a: TerminalReadArgs) -> SurfaceResult {
        mcp_terminal::read(self, c, a).await
    }
    async fn terminal_open(&self, c: &Caller, a: TerminalOpenArgs) -> SurfaceResult {
        pre_program_checkpoint::snapshot_before_tool(self, c, "terminal.open", &[]).await;
        mcp_terminal::open(self, c, a).await
    }
    async fn terminal_write(&self, c: &Caller, a: TerminalWriteArgs) -> SurfaceResult {
        if !a.data.is_empty() {
            pre_program_checkpoint::snapshot_before_tool(self, c, "terminal.write", &[]).await;
        }
        mcp_terminal::write(self, c, a).await
    }
    async fn terminal_clear(&self, c: &Caller, a: TerminalHandleKeyedArgs) -> SurfaceResult {
        mcp_terminal::clear(self, c, a).await
    }
    async fn terminal_restart(&self, c: &Caller, a: TerminalHandleKeyedArgs) -> SurfaceResult {
        pre_program_checkpoint::snapshot_before_tool(self, c, "terminal.restart", &[]).await;
        mcp_terminal::restart(self, c, a).await
    }
    async fn terminal_close(&self, c: &Caller, a: TerminalHandleKeyedArgs) -> SurfaceResult {
        mcp_terminal::close(self, c, a).await
    }
    // Worktrees, workspaces & projects
    async fn worktree_list(&self, c: &Caller, a: WorktreeListArgs) -> SurfaceResult {
        self.mcp_worktree_list(c, a).await
    }
    async fn worktree_inventory(&self, c: &Caller, a: WorktreeInventoryArgs) -> SurfaceResult {
        self.mcp_worktree_inventory(c, a).await
    }
    async fn authorize_worktree_remove(
        &self,
        c: &Caller,
        _: &WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError> {
        self.authorize_worktree_remover(c).map_err(|e| *e)
    }
    async fn worktree_remove(&self, c: &Caller, a: WorktreeRemoveArgs) -> SurfaceResult {
        self.mcp_worktree_remove(c, a).await
    }
    async fn authorize_worktree_cleanup(
        &self,
        c: &Caller,
        a: &WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_worktree_cleanup(c, a).map_err(|e| *e)
    }
    async fn worktree_cleanup(&self, c: &Caller, a: WorktreeCleanupArgs) -> SurfaceResult {
        self.mcp_worktree_cleanup(c, a).await
    }
    async fn workspace_search(&self, c: &Caller, a: WorkspaceSearchArgs) -> SurfaceResult {
        self.mcp_workspace_search(c, a).await
    }
    async fn authorize_workspace_write(
        &self,
        c: &Caller,
        a: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_workspace_write(c, a).await
    }
    async fn workspace_write(&self, c: &Caller, a: WorkspaceWriteArgs) -> SurfaceResult {
        self.mcp_workspace_write(c, a).await
    }
    async fn workspace_read(&self, c: &Caller, a: WorkspaceReadArgs) -> SurfaceResult {
        self.mcp_workspace_read(c, a).await
    }
    async fn workspace_list(&self, c: &Caller, a: WorkspaceListArgs) -> SurfaceResult {
        self.mcp_workspace_list(c, a).await
    }
    async fn project_list(&self, c: &Caller, a: ProjectListArgs) -> SurfaceResult {
        self.mcp_project_list(c, a).await
    }
    async fn authorize_project_create(
        &self,
        c: &Caller,
        _: &ProjectCreateArgs,
    ) -> Result<(), SurfaceError> {
        crate::bot::capabilities::authorize_local_owner(self, c, "Creating a project")
            .map_err(|e| *e)
    }
    async fn project_create(&self, c: &Caller, a: ProjectCreateArgs) -> SurfaceResult {
        self.mcp_project_create(c, a).await
    }
    async fn authorize_project_update(
        &self,
        c: &Caller,
        a: &ProjectUpdateArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_project_update(c, a).await
    }
    async fn project_update(&self, c: &Caller, a: ProjectUpdateArgs) -> SurfaceResult {
        self.mcp_project_update(c, a).await
    }
    async fn project_read(&self, c: &Caller, a: ProjectReadInput) -> SurfaceResult {
        self.mcp_project_read(c, a).await
    }
    // Grants, caller context, output spilling & fences
    async fn handoff_read(
        &self,
        t: &ThreadId,
        id: &str,
    ) -> Result<HandoffObservation, SurfaceError> {
        self.mcp_handoff_read(t, id).await
    }
    fn data_dir(&self) -> Option<PathBuf> {
        Some(self.options().data_dir.clone())
    }
    fn write_tool_output(&self, t: &ThreadId, n: &str, text: &str) -> Option<PathBuf> {
        self.mcp_write_tool_output(t, n, text)
    }
    fn mark_private_cells(&self, t: &ThreadId) {
        self.mcp_state().mark_private_cells(t);
    }
    fn save_long_output(&self, t: &ThreadId, text: &str) -> Option<SavedOutput> {
        self.mcp_save_long_output(t, text)
    }
    fn redact_untrusted_value(&self, v: &mut Value) {
        crate::control::redact_host_value(self, v);
    }
    fn keys(&self) -> Option<KeysHandle> {
        Some(Host::keys(self))
    }
    fn grant(&self, token: &str) -> Option<McpGrant> {
        self.mcp_grant(token)
    }
    fn aside_turn_grant(&self, c: &ClientTokenGrant, turn: &str) -> AsideTurnMatch {
        self.named_aside_turn(c, turn)
    }
    fn note_aside_answer(&self, turn: &AsideTurnRef, answer: AsideAnswer) {
        let (mcp, thread) = (self.mcp_state(), answer.thread.clone());
        mcp.cell_recovery().note_aside_answer(answer);
        // The turn ends before its run does, which takes the answers away. After that nothing else would.
        if !mcp.aside_turns().is_running(turn) {
            mcp.cell_recovery().end_run(&thread, &turn.run_id);
        }
    }
    fn aside_turn_open_to(&self, c: &ClientTokenGrant) -> bool {
        self.has_aside_turn_for(c)
    }
    fn aside_tool_list(&self, c: &ClientTokenGrant) -> Option<AsideToolList> {
        self.aside_tools(c)
    }
    async fn caller(&self, g: &McpGrant) -> Result<Caller, SurfaceError> {
        self.mcp_caller(g).await
    }
    async fn is_plan_mode(&self, c: &Caller) -> bool {
        self.is_caller_in_plan_mode(c)
    }
    async fn caller_in_plan_mode(&self, c: &Caller) -> bool {
        self.is_caller_in_plan_mode(c)
    }
    async fn thread_runs_fenced(&self, thread: &str) -> bool {
        Host::thread_runs_fenced(self, &ThreadId::new(thread)).await
    }
    async fn brain_fence(&self, c: &Caller, p: &str) -> Result<(), SurfaceResult> {
        self.mcp_brain_fence(c, p).await
    }
    fn brain_deadline(&self, c: &Caller) -> Result<Option<BrainDeadline>, SurfaceResult> {
        self.mcp_brain_deadline(c).map_err(|e| *e)
    }
    async fn screen_run(&self, c: &Caller, a: ScreenRunRequest, cap: bool) -> SurfaceResult {
        self.mcp_screen_run(c, a, cap).await
    }
    // Threads, mailboxes & remote dispatch
    async fn thread_start(&self, c: &Caller, a: ThreadStartMcpInput) -> SurfaceResult {
        self.mcp_thread_start(c, a).await
    }
    async fn thread_send(&self, c: &Caller, a: ThreadSendArgs) -> SurfaceResult {
        self.mcp_thread_send_and_carry(c, a).await
    }
    async fn thread_replies_read(&self, c: &Caller, id: ThreadId) -> SurfaceResult {
        self.mcp_thread_replies_read(c, id).await
    }
    fn thread_replies_watch(
        &self,
        c: &Caller,
        id: &ThreadId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, Box<SurfaceError>> {
        self.mcp_thread_replies_watch(c, id)
    }
    async fn thread_replies_inbox(&self, c: &Caller, a: ThreadRepliesInboxArgs) -> SurfaceResult {
        self.mcp_thread_replies_inbox(c, a).await
    }
    async fn mailbox_register(&self, c: &Caller, a: MailboxRegisterArgs) -> SurfaceResult {
        self.mcp_mailbox_register(c, a).await
    }
    async fn mailbox_send(&self, c: &Caller, a: MailboxSendArgs) -> SurfaceResult {
        self.mcp_mailbox_send(c, a).await
    }
    async fn mailbox_read(&self, c: &Caller, a: MailboxReadArgs) -> SurfaceResult {
        self.mcp_mailbox_read(c, a).await
    }
    async fn mailbox_wait(&self, c: &Caller, a: MailboxWaitArgs) -> SurfaceResult {
        self.mcp_mailbox_wait(c, a).await
    }
    async fn mailbox_close(&self, c: &Caller, a: MailboxCloseArgs) -> SurfaceResult {
        self.mcp_mailbox_close(c, a).await
    }
    async fn refresh_send_inbox(&self, c: &Caller, r: SurfaceResult) -> SurfaceResult {
        self.mcp_refresh_send_inbox(c, r).await
    }
    async fn thread_turn_diff(&self, c: &Caller, a: ThreadTurnDiffArgs) -> SurfaceResult {
        self.mcp_thread_turn_diff(c, a).await
    }
    async fn surface_remote(&self, c: &Caller, p: &str, a: &Value) -> Option<SurfaceResult> {
        remote_dispatch::surface_with_host(self, c, p, a).await
    }
    async fn thread_read(&self, c: &Caller, a: ThreadReadArgs) -> SurfaceResult {
        self.mcp_thread_read_and_carry(c, a).await
    }
    async fn thread_list(&self, c: &Caller, a: ThreadListArgs) -> SurfaceResult {
        self.mcp_thread_list(c, a).await
    }
    async fn thread_wait(&self, c: &Caller, a: ThreadWaitArgs) -> SurfaceResult {
        self.mcp_thread_wait_and_carry(c, a).await
    }
    fn thread_wait_uses_remote_host(&self, c: &Caller, id: &ThreadId) -> bool {
        matches!(
            remote_dispatch::resolve_target_host_for_thread(self, c, id, None),
            Ok(Some(_))
        )
    }
    async fn authorize_thread_interrupt(
        &self,
        c: &Caller,
        a: &ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_thread_interrupt(c, a).await
    }
    async fn thread_interrupt(&self, c: &Caller, a: ThreadInterruptArgs) -> SurfaceResult {
        self.mcp_thread_interrupt(c, a).await
    }
    async fn thread_stop(&self, c: &Caller, a: ThreadStopArgs) -> SurfaceResult {
        self.mcp_thread_stop(c, a).await
    }
    async fn report_result(&self, c: &Caller, a: ReportResultArgs) -> SurfaceResult {
        self.mcp_report_result(c, a).await
    }
    async fn person_thread_command(
        &self,
        frame: ClientFrame,
    ) -> Result<CommandValue, CommandError> {
        self.mcp_person_thread_command(frame).await
    }
    fn resume_thread_moves(&self) {
        crate::mcp::offload::resume_open_moves(self);
    }
    async fn thread_launch(&self, c: &Caller, a: ThreadLaunchArgs) -> SurfaceResult {
        remote_dispatch::thread_launch(self, c, a).await
    }
    async fn task_create(&self, c: &Caller, a: TaskCreateArgs) -> SurfaceResult {
        remote_dispatch::task_create(self, self, c, a).await
    }
    async fn thread_status(&self, c: &Caller, a: ThreadStatusArgs) -> SurfaceResult {
        self.mcp_thread_status(c, a).await
    }
    async fn origin_report(&self, c: &Caller, a: OriginReportArgs) -> SurfaceResult {
        remote_dispatch::origin_report(self, c, a).await
    }
    async fn artifact_pull(&self, c: &Caller, a: ArtifactPullArgs) -> SurfaceResult {
        remote_dispatch::artifact_transfer::pull(self, c, a).await
    }
    async fn artifact_push(&self, c: &Caller, a: ArtifactPushArgs) -> SurfaceResult {
        remote_dispatch::artifact_transfer::push(self, c, a).await
    }
    // Memory (default_project keeps the single allowlisted `engine.cwd` read in `mcp_ops.rs`)
    async fn memory_search(&self, c: &Caller, a: MemorySearchArgs) -> SurfaceResult {
        self.mcp_memory_search(c, a).await
    }
    async fn memory_read(&self, c: &Caller, a: MemoryReadArgs) -> SurfaceResult {
        self.mcp_memory_read(c, a).await
    }
    async fn memory_edit(&self, c: &Caller, a: MemoryEditArgs) -> SurfaceResult {
        self.mcp_memory_edit(c, a).await
    }
    async fn memory_remember(&self, c: &Caller, a: MemoryRememberArgs) -> SurfaceResult {
        self.mcp_memory_remember(c, a, || {
            let card = self.store().card(&c.thread_id);
            Some(crate::memory::mcp::derive_project_key(
                card.as_ref()
                    .and_then(|c| c.project_id.as_ref().map(|p| p.as_str())),
                card.as_ref().map(|c| c.engine.cwd.as_str()),
                &c.thread_id,
            ))
        })
        .await
    }
    async fn memory_forget(&self, c: &Caller, a: MemoryForgetArgs) -> SurfaceResult {
        self.mcp_memory_forget(c, a).await
    }
    async fn memory_source(&self, c: &Caller, a: MemorySourceArgs) -> SurfaceResult {
        self.mcp_memory_source(c, a).await
    }
    async fn memory_status(&self, c: &Caller, a: MemoryStatusArgs) -> SurfaceResult {
        self.mcp_memory_status(c, a).await
    }
    // Schedules
    async fn authorize_schedule_write(
        &self,
        c: &Caller,
        p: &str,
        id: Option<&str>,
        m: bool,
        e: bool,
    ) -> Result<(), SurfaceResult> {
        crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(self, c, p, id, m, e)
            .await
            .map(|_| ())
    }
    async fn schedule_create(&self, c: &Caller, a: ScheduleCreateArgs) -> SurfaceResult {
        self.mcp_schedule_create(c, a).await
    }
    async fn schedule_list(&self, c: &Caller, a: ScheduleListArgs) -> SurfaceResult {
        self.mcp_schedule_list(c, a).await
    }
    async fn schedule_update(&self, c: &Caller, a: ScheduleUpdateArgs) -> SurfaceResult {
        self.mcp_schedule_update(c, a).await
    }
    async fn schedule_delete(&self, c: &Caller, a: ScheduleDeleteArgs) -> SurfaceResult {
        self.mcp_schedule_delete(c, a).await
    }
    async fn schedule_run(&self, c: &Caller, a: ScheduleRunArgs) -> SurfaceResult {
        self.mcp_schedule_run(c, a).await
    }
    async fn schedule_delivery_list(
        &self,
        c: &Caller,
        a: ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        self.mcp_schedule_delivery_list(c, a).await
    }
    async fn schedule_test_filter(&self, c: &Caller, a: ScheduleTestFilterArgs) -> SurfaceResult {
        self.mcp_schedule_test_filter(c, a).await
    }
    async fn scheduler_status(&self, _: &Caller, a: SchedulerStatusArgs) -> SurfaceResult {
        crate::mcp::schedule::execute_scheduler_status(self, a).await
    }
    // Thread mutations, HTML & user requests
    async fn user_send(&self, c: &Caller, a: UserSendArgs) -> SurfaceResult {
        self.mcp_user_send(c, a).await
    }
    async fn authorize_thread_fork(
        &self,
        c: &Caller,
        a: &ThreadForkArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(c, a.thread_id.as_ref())
            .map_err(|e| *e)
    }
    async fn thread_fork(&self, c: &Caller, a: ThreadForkArgs) -> SurfaceResult {
        self.mcp_thread_fork(c, a).await
    }
    async fn authorize_thread_merge_back(
        &self,
        c: &Caller,
        a: &ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_thread_merge_back(c, a).map_err(|e| *e)
    }
    async fn thread_merge_back(&self, c: &Caller, a: ThreadMergeBackArgs) -> SurfaceResult {
        self.mcp_thread_merge_back(c, a).await
    }
    async fn authorize_thread_resend(
        &self,
        c: &Caller,
        a: &ThreadResendArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_thread_resend(c, a).await
    }
    async fn thread_resend(&self, c: &Caller, a: ThreadResendArgs) -> SurfaceResult {
        self.mcp_thread_resend(c, a).await
    }
    async fn authorize_thread_organize(
        &self,
        c: &Caller,
        a: &ThreadOrganizeInput,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_thread_organize(c, a).await
    }
    async fn thread_organize(&self, c: &Caller, a: ThreadOrganizeInput) -> SurfaceResult {
        self.mcp_thread_organize(c, a).await
    }
    async fn thread_set_model(&self, c: &Caller, a: ThreadSetModelArgs) -> SurfaceResult {
        self.mcp_thread_set_model(c, a).await
    }
    async fn html_list(&self, c: &Caller, a: HtmlListArgs) -> SurfaceResult {
        self.mcp_html_list(c, a).await
    }
    async fn html_render(&self, c: &Caller, a: HtmlRenderArgs) -> SurfaceResult {
        self.mcp_html_render(c, a).await
    }
    async fn request_ask(&self, c: &Caller, a: RequestAskArgs) -> SurfaceResult {
        self.mcp_request_ask(c, a).await
    }
    // Bots, attachments, queued runs & handoffs
    async fn bot_notes_read(&self, c: &Caller, a: BotNotesReadArgs) -> SurfaceResult {
        self.mcp_bot_notes_read(c, a).await
    }
    async fn bot_wait_until(&self, c: &Caller, a: BotWaitUntilArgs) -> SurfaceResult {
        self.mcp_bot_wait_until(c, a).await
    }
    async fn bot_list_waits(&self, c: &Caller, a: BotListWaitsArgs) -> SurfaceResult {
        crate::bot::waits::list_waits(self, c, a)
    }
    async fn bot_cancel_wait(&self, c: &Caller, a: BotCancelWaitArgs) -> SurfaceResult {
        self.mcp_bot_cancel_wait(c, a).await
    }
    async fn bot_proposals(&self, c: &Caller, a: BotProposalsArgs) -> SurfaceResult {
        self.mcp_bot_proposals(c, a).await
    }
    async fn bot_propose(&self, c: &Caller, a: BotProposeArgs) -> SurfaceResult {
        self.mcp_bot_propose(c, a).await
    }
    async fn bot_notes_change(&self, c: &Caller, a: BotNotesChangeArgs) -> SurfaceResult {
        self.mcp_bot_notes_change(c, a).await
    }
    async fn bot_proactive_update(&self, c: &Caller, a: BotProactiveUpdateArgs) -> SurfaceResult {
        self.mcp_bot_proactive_update(c, a).await
    }
    async fn authorize_attachment_prepare_upload(
        &self,
        c: &Caller,
        _: &AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, c, None).map(|_| ()).map_err(|e| *e)
    }
    async fn attachment_prepare_upload(
        &self,
        c: &Caller,
        a: AttachmentPrepareUploadArgs,
    ) -> SurfaceResult {
        self.mcp_attachment_prepare_upload(c, a).await
    }
    async fn attachment_pending_list(
        &self,
        c: &Caller,
        a: AttachmentPendingListArgs,
    ) -> SurfaceResult {
        self.mcp_attachment_pending_list(c, a).await
    }
    async fn attachment_deliver(&self, c: &Caller, a: AttachmentDeliverArgs) -> SurfaceResult {
        self.mcp_attachment_deliver(c, a).await
    }
    async fn attachment_discard(&self, c: &Caller, a: AttachmentDiscardArgs) -> SurfaceResult {
        self.mcp_attachment_discard(c, a).await
    }
    async fn authorize_thread_send_attachments(
        &self,
        c: &Caller,
        a: &ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, c, a.thread_id.as_ref())
            .map(|_| ())
            .map_err(|e| *e)
    }
    async fn thread_send_attachments(
        &self,
        c: &Caller,
        a: ThreadSendAttachmentsArgs,
    ) -> SurfaceResult {
        self.mcp_thread_send_attachments(c, a).await
    }
    async fn mcp_host_status(&self, _: &Caller, a: HostStatusArgs) -> SurfaceResult {
        self.mcp_host_status_impl(a).await
    }
    async fn mcp_host_diagnostics(&self, c: &Caller, a: HostDiagnosticsArgs) -> SurfaceResult {
        self.mcp_mcp_host_diagnostics(c, a).await
    }
    fn storage_diagnostics(&self) -> Option<HostDiagnostics> {
        self.diagnostics().cloned()
    }
    async fn authorize_queued_run_start(
        &self,
        c: &Caller,
        a: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_queued_run_start(c, a).await
    }
    async fn queued_run_start(&self, c: &Caller, a: QueuedRunStartArgs) -> SurfaceResult {
        self.mcp_queued_run_start(c, a).await
    }
    async fn handoff_create(&self, c: &Caller, a: RequestSecretInput) -> SurfaceResult {
        self.mcp_handoff_create(c, a).await
    }
    async fn handoff_withdraw(&self, c: &Caller, a: HandoffWithdrawArgs) -> SurfaceResult {
        self.mcp_handoff_withdraw(c, a).await
    }
    // Decisions, control plane & code-mode runtime
    async fn decision_list(&self, c: &Caller, a: DecisionListArgs) -> SurfaceResult {
        crate::bot::decisions::list(self, c, a).await
    }
    async fn decision_read(&self, c: &Caller, a: DecisionReadArgs) -> SurfaceResult {
        crate::bot::decisions::read(self, c, a).await
    }
    async fn decision_answer(&self, c: &Caller, a: DecisionAnswerInput) -> SurfaceResult {
        self.mcp_decision_answer(c, a).await
    }
    async fn decision_escalate(&self, c: &Caller, a: DecisionEscalateInput) -> SurfaceResult {
        self.mcp_decision_escalate(c, a).await
    }
    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_control_write(
        &self,
        c: &Caller,
        p: &str,
        t: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        crate::control::gate::authorize_control_write(self, c, p, t).await
    }
    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_appearance_write(
        &self,
        _: &Caller,
        p: &str,
        a: &Value,
    ) -> Result<(), SurfaceResult> {
        crate::appearance::mcp::precheck(self, p, a)
    }
    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_control_extended_write(
        &self,
        c: &Caller,
        p: &str,
        a: &Value,
    ) -> Result<(), SurfaceResult> {
        self.mcp_precheck_control_extended_write(c, p, a).await
    }
    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_extra_write(
        &self,
        c: &Caller,
        p: &str,
        a: &Value,
    ) -> Result<(), SurfaceResult> {
        crate::mcp::extra_dispatch::authorize_extra_write(self, c, p, a).await
    }
    async fn environment_settings_read(
        &self,
        c: &Caller,
        a: EnvironmentSettingsReadArgs,
    ) -> SurfaceResult {
        settings::read(self, c, a).await
    }
    async fn environment_settings_update(
        &self,
        c: &Caller,
        a: EnvironmentSettingsUpdateArgs,
    ) -> SurfaceResult {
        settings::update(self, c, a).await
    }
    async fn environment_usage(&self, c: &Caller, a: EnvironmentUsageArgs) -> SurfaceResult {
        self.mcp_environment_usage(c, a).await
    }
    async fn provider_set_enabled(&self, c: &Caller, a: ProviderSetEnabledArgs) -> SurfaceResult {
        provider::set_enabled(self, c, a).await
    }
    async fn provider_update(&self, c: &Caller, a: ProviderUpdateArgs) -> SurfaceResult {
        provider::update(self, c, a).await
    }
    async fn resolve_code_mode_exposed(&self, g: &McpGrant) -> bool {
        self.mcp_resolve_code_mode_exposed(g).await
    }
    fn sandbox_gate_reason(&self) -> Option<String> {
        self.screen_state().sandbox_probe().gate_reason()
    }
    fn is_code_mode_disabled_live(&self, g: &McpGrant) -> bool {
        self.mcp_is_code_mode_disabled_live(g)
    }
    fn provider_version(&self, g: &McpGrant) -> Option<String> {
        self.mcp_provider_version(g)
    }
    fn record_mcp_initialize(&self, g: &McpGrant, name: Option<&str>, native: bool) {
        self.mcp_record_mcp_initialize(g, name, native);
    }
    fn screen_supervisor(&self) -> Option<Arc<Supervisor>> {
        Some(self.screen_state().supervisor().clone())
    }
    fn engine_router(&self) -> Option<Arc<crate::screen::engines::RoutingTabPort>> {
        Some(self.screen_state().engine_router().clone())
    }
    fn cell_journals(&self) -> Option<Arc<CellJournalStore>> {
        Some(self.screen_state().cell_journals().clone())
    }
    fn ephemeral_scripts(&self) -> Option<Arc<EphemeralScriptStore>> {
        Some(self.screen_state().ephemeral_scripts().clone())
    }
    fn turn_code_task_count(&self, c: &Caller) -> Arc<AtomicU32> {
        self.mcp_state().turn_code_task_count(&c.thread_id)
    }
    fn redact_text(&self, text: &str) -> String {
        self.mcp_redact_text(text)
    }
    async fn record_code_cell_item(
        &self,
        c: &Caller,
        id: &str,
        st: ScreenRunStatus,
        act: ScreenCellActionKind,
        at: String,
        ms: u64,
    ) {
        self.mcp_record_code_cell_item(c, id, st, act, at, ms).await
    }
    async fn update_code_run_progress(
        &self,
        c: &Caller,
        id: &str,
        t: Option<String>,
        calls: Vec<CodeRunInnerCall>,
        total: u32,
    ) {
        self.mcp_update_code_run_progress(c, id, t, calls, total)
            .await
    }
    async fn finish_code_run_progress(
        &self,
        c: &Caller,
        id: &str,
        t: Option<String>,
        calls: Vec<CodeRunInnerCall>,
        total: u32,
    ) {
        self.mcp_finish_code_run_progress(c, id, t, calls, total)
            .await
    }
    // Providers, machines, tasks, search, extra & appearance
    async fn provider_set_default(&self, c: &Caller, a: ProviderSetDefaultArgs) -> SurfaceResult {
        provider::set_default(self, c, a).await
    }
    async fn provider_use(&self, c: &Caller, a: ProviderUseArgs) -> SurfaceResult {
        accounts::use_account(self, c, a).await
    }
    async fn provider_diagnose(&self, _: &Caller, a: ProviderDiagnoseArgs) -> SurfaceResult {
        provider_diagnosis::diagnose(self, a).await
    }
    async fn provider_addable_list(&self, _: &Caller, a: ProviderAddableListArgs) -> SurfaceResult {
        provider_diagnosis::addable_list(self, a).await
    }
    async fn provider_check(&self, c: &Caller, a: ProviderCheckArgs) -> SurfaceResult {
        provider::check(self, c, a).await
    }
    async fn machine_status(&self, c: &Caller, a: MachineStatusArgs) -> SurfaceResult {
        machine::status(self, c, a).await
    }
    async fn machine_connect(&self, c: &Caller, a: MachineConnectArgs) -> SurfaceResult {
        machine::connect(self, c, a).await
    }
    async fn machine_trust(&self, c: &Caller, a: MachineTrustArgs) -> SurfaceResult {
        machine::trust(self, c, a).await
    }
    async fn machine_forget(&self, c: &Caller, a: MachineForgetArgs) -> SurfaceResult {
        machine::forget(self, c, a).await
    }
    async fn machine_cordon(&self, c: &Caller, a: MachineCordonArgs) -> SurfaceResult {
        machine::cordon(self, c, a).await
    }
    async fn machine_uncordon(&self, c: &Caller, a: MachineUncordonArgs) -> SurfaceResult {
        machine::uncordon(self, c, a).await
    }
    async fn machine_drain(&self, c: &Caller, a: MachineDrainArgs) -> SurfaceResult {
        machine::drain(self, c, a).await
    }
    async fn machine_complete_drain(
        &self,
        c: &Caller,
        a: MachineCompleteDrainArgs,
    ) -> SurfaceResult {
        machine::complete_drain(self, c, a).await
    }
    async fn machine_hide(&self, c: &Caller, a: MachineHideArgs) -> SurfaceResult {
        machine::hide(self, c, a).await
    }
    async fn machine_unhide(&self, c: &Caller, a: MachineHideArgs) -> SurfaceResult {
        machine::unhide(self, c, a).await
    }
    async fn machine_decommission(&self, c: &Caller, a: MachineDecommissionArgs) -> SurfaceResult {
        decommission::mcp_decommission(self, c, a).await
    }
    async fn machine_decommission_status(
        &self,
        _: &Caller,
        a: MachineDecommissionStatusArgs,
    ) -> SurfaceResult {
        decommission::mcp_decommission_status(self, a)
    }
    async fn machine_placement(&self, c: &Caller, a: MachinePlacementArgs) -> SurfaceResult {
        machine::placement(self, c, a).await
    }
    async fn decision_request(&self, c: &Caller, a: DecisionRequestArgs) -> SurfaceResult {
        self.mcp_decision_request(c, a).await
    }
    async fn task_read(&self, c: &Caller, a: TaskReadArgs) -> SurfaceResult {
        self.mcp_task_read(c, a).await
    }
    async fn task_list(&self, c: &Caller, a: TaskListArgs) -> SurfaceResult {
        self.mcp_task_list(c, a).await
    }
    async fn task_cancel(&self, c: &Caller, a: TaskCancelArgs) -> SurfaceResult {
        self.mcp_task_cancel(c, a).await
    }
    async fn thread_search(&self, c: &Caller, a: ThreadSearchArgs) -> SurfaceResult {
        self.mcp_thread_search(c, a).await
    }
    async fn thread_unwatch(&self, c: &Caller, a: ThreadUnwatchArgs) -> SurfaceResult {
        remote_dispatch::thread_unwatch(self, c, a).await
    }
    async fn dispatch_extra(&self, c: &Caller, p: &str, a: Value) -> Option<SurfaceResult> {
        self.mcp_dispatch_extra(c, p, a).await
    }
    async fn peer_repo_map(&self, peer_id: &str, a: Value) -> SurfaceResult {
        self.mcp_peer_repo_map(peer_id, a).await
    }
    async fn authorize_remote_repo_map(
        &self,
        c: &Caller,
        t: &RemoteRepoMapTarget,
    ) -> Result<(), SurfaceResult> {
        self.mcp_authorize_remote_repo_map(c, t).await
    }
    async fn authorize_device_open(&self, c: &Caller) -> Result<(), SurfaceResult> {
        crate::mcp::device_dispatch::authorize_device_access(self, c).await
    }
    async fn authorize_part5(&self, c: &Caller, p: &str, a: &Value) -> Result<(), SurfaceError> {
        crate::mcp::part5_ops::authorize_host(self, c, p, a).await
    }
    async fn dispatch_part5(&self, c: &Caller, p: &str, a: Value) -> Option<SurfaceResult> {
        crate::mcp::part5_ops::handle_host(self, c, p, a).await
    }
    async fn appearance_theme_read(&self, _: &Caller, a: AppearanceThemeReadArgs) -> SurfaceResult {
        crate::appearance::mcp::theme_read(self, a.css_offset).await
    }
    async fn appearance_theme_set(&self, c: &Caller, a: AppearanceThemeSetInput) -> SurfaceResult {
        crate::appearance::mcp::theme_set(self, c, a).await
    }
    async fn machine_color_set(&self, c: &Caller, a: MachineColorSetInput) -> SurfaceResult {
        crate::appearance::mcp::machine_color_set(self, c, a).await
    }
}

#[cfg(test)]
#[path = "mcp_ops/event_routines_tests.rs"]
mod event_routines_tests;
#[cfg(test)]
mod fork_workspace_tests;
#[cfg(test)]
mod handoff_tests;
#[cfg(test)]
mod held_start_stop_tests;
#[cfg(test)]
mod mcp3b_contract_tests;
#[cfg(test)]
mod paging_tests;
#[cfg(test)]
mod proactive_channels_tests;
#[cfg(test)]
mod start_admission_tests;
#[cfg(test)]
pub(crate) mod task_cancel_pending_start_tests;
#[cfg(test)]
mod task_list_scoping_tests;
#[cfg(test)]
mod thread_set_model_tests;
