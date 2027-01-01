//! What the MCP module needs from the host ([`McpHost`]).

use std::any::Any;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicU32};

use async_trait::async_trait;
use goat2_contracts::*;
use goat2_host_assets::assets::AssetService;
use goat2_host_kit::output_spill::SavedOutput;
use serde_json::Value;
use tokio::sync::mpsc;

use super::types::{
    HostDiagnosticsArgs, HtmlRenderArgs, MediaCallerContext, memory_unavailable, not_available,
    not_supported, not_supported_msg, unavailable,
};
use super::*;
use crate::mcp::aside_answers::AsideAnswer;
use crate::{
    auth::ClientTokenGrant,
    bot::decisions::{DecisionListArgs, DecisionReadArgs},
    brain_deadline::BrainDeadline,
    diagnostics::HostDiagnostics,
    mcp::{keys::KeysHandle, schedule::*},
    remote_symmetry::RemoteRepoMapTarget,
    screen::{
        engines::RoutingTabPort,
        journal::{CellJournalStore, EphemeralScriptStore},
        supervisor::Supervisor,
    },
};

/// What the MCP module needs from the host. The MCP module owns the registry, `goat_describe`,
/// argument decoding, `clientRequestId` reservation and the HTTP/auth layer; the host owns the
/// effects. Every method returns the v1 three-shape envelope.
#[async_trait]
pub trait McpHost: Send + Sync + 'static {
    /// Held for one MCP tool call: the host counts it as busy (SB-06, its stall ticker runs while
    /// calls do). None: nothing is counted.
    fn call_busy(&self) -> Option<Box<dyn Any + Send>> {
        None
    }
    /// Sees what a read tool is about to hand its caller, so a thread that is shown another
    /// thread's private connector content counts as holding it.
    fn note_read_result(&self, _c: &Caller, _value: &Value) {}
    /// Whether bot proposal tools are enabled on this host.
    fn bot_proposals_enabled(&self) -> bool {
        false
    }
    /// Whether any screen surface (computer use, agent browser access or agent device access) is
    /// on for agents. When all three are off, goat_screen_run leaves tools/list and goat_describe
    /// hides screen.run, so an agent pays 0 bytes for surfaces it cannot use; a direct call keeps
    /// its per-surface refusal. The default keeps the screen tools listed.
    async fn screen_tools_enabled(&self) -> bool {
        true
    }
    /// Whether the durable artifact store is open, which turns the `artifact.*` tools on (GOAT
    /// Artifacts P1-B; switch `GOAT2_ARTIFACTS_STORE`).
    fn artifacts_enabled(&self) -> bool {
        false
    }
    /// The Slack tool tiers (`slack.*`, [goat2_contracts::SlackToolTier]) this host's Slack
    /// connection turns on for agents. The default, all off, keeps every Slack tool out of
    /// `tools/list`, goat_describe and calls.
    fn slack_tool_gate(&self, _caller: Option<&Caller>) -> SlackToolGate {
        SlackToolGate::default()
    }
    /// The Discord tools (`discord.*`) this host's Discord connections turn on for agents; the
    /// default keeps every Discord tool out of listings, goat_describe and calls.
    fn discord_tool_gate(&self) -> DiscordToolGate {
        DiscordToolGate::default()
    }
    /// The Telegram tools (`telegram.*`) this host's Telegram connections turn on for agents; the
    /// default keeps every Telegram tool out of listings, goat_describe and calls.
    fn telegram_tool_gate(&self) -> TelegramToolGate {
        TelegramToolGate::default()
    }
    /// Resolve a bearer token. `None` = unknown or revoked token (HTTP 401).
    fn grant(&self, token: &str) -> Option<McpGrant>;
    /// What a local call may act as that signed in as `client` and named the turn `goat_turn`
    /// ([crate::mcp::aside_turns]).
    fn aside_turn_grant(&self, _client: &ClientTokenGrant, _goat_turn: &str) -> AsideTurnMatch {
        AsideTurnMatch::NotRunning
    }
    /// Whether an Aside turn runs that `client` could act as, had it named it.
    fn aside_turn_open_to(&self, _client: &ClientTokenGrant) -> bool {
        false
    }
    /// Keeps the answer to a call that acted as an Aside turn, so the row Aside prints for it is known as GOAT's
    /// ([crate::mcp::aside_answers]).
    fn note_aside_answer(&self, _turn: &AsideTurnRef, _answer: AsideAnswer) {}
    /// What `tools/list` shows an Aside that signed in as `client`. It never depends on a running turn, as Aside keeps
    /// one list for all its conversations. None: the list of every outside client.
    fn aside_tool_list(&self, _client: &ClientTokenGrant) -> Option<AsideToolList> {
        None
    }
    /// Where keyed call outcomes are kept across restarts (`<dataDir>/mcp-keys/mcp-keys.sqlite`); None
    /// keeps them in memory for this start only.
    fn data_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Keep one tool answer of the thread as the file `name` in its scratch folder, under the thread
    /// store's write gate, and answer the path. The caller removed secrets from `text` first
    /// ([McpHost::redact_untrusted_value]). Blocking. None: nothing was kept.
    fn write_tool_output(&self, _thread: &ThreadId, _name: &str, _text: &str) -> Option<PathBuf> {
        None
    }
    /// Redact host vault secrets and live approval values from an untrusted JSON value before
    /// returning it over MCP resource reads (`goat://mcp/events*`, etc.).
    fn redact_untrusted_value(&self, _value: &mut Value) {}
    /// From now until the host stops, a cell of this thread may return memory text or the reply to a
    /// request sent with a secret: [McpHost::save_long_output] keeps nothing of it.
    fn mark_private_cells(&self, _thread: &ThreadId) {}
    /// Keeps the whole of a tool output that is too long to show, where this thread's agent can read
    /// it. None when it may not read this machine's files, or nothing was saved.
    fn save_long_output(&self, _thread: &ThreadId, _text: &str) -> Option<SavedOutput> {
        None
    }
    /// Live shared asset service for persisting generated media blobs under the host's index lock.
    fn asset_service(&self) -> Option<Arc<AssetService>> {
        None
    }
    /// Resolved workspace root and runtime mode for the calling thread.
    async fn media_caller_context(&self, _caller: &Caller) -> Option<MediaCallerContext> {
        None
    }
    /// The host's own keyed-record store, shared with its commands; None opens one from
    /// [McpHost::data_dir] for the MCP router alone (tests).
    fn keys(&self) -> Option<KeysHandle> {
        None
    }
    /// True for a path whose handler settles its own keyed-call reservation in its domain's
    /// transaction (state_in, then admit_in with its accepted answer, later complete_in /
    /// unknown_in / release_in): the MCP router reserves the key, never settles it and keeps no
    /// answer in memory, so retries read the store. No effect may start before the admission
    /// commits, and the admission (or a settlement) must commit before the handler returns: a
    /// row still running then is settled by the router as an early refusal. A waiter may hear
    /// outcome_unknown (the router could not confirm the row) and a later retry the admitted
    /// answer: unknown is never a claim that nothing ran.
    fn settles_own_key(&self, _p: &str) -> bool {
        false
    }
    /// The caller for a grant: the thread's active run now. Refuses (no effect) when no run is
    /// active, or when the process or host generation is old.
    async fn caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError>;
    /// Returns `true` when the calling thread is in read-only Plan mode.
    async fn is_plan_mode(&self, _caller: &Caller) -> bool {
        false
    }
    /// Whether the calling thread is currently in read-only Plan mode.
    async fn caller_in_plan_mode(&self, _caller: &Caller) -> bool {
        false
    }
    /// Whether this thread runs behind the Vault fence, or will when it starts.
    async fn thread_runs_fenced(&self, _thread: &str) -> bool {
        false
    }
    /// The Pool brain fence of one non-read call (`GOAT2_POOL=1`): the MCP router asks it for every
    /// tool whose registry `effect` is not `read` (the `code.run` and `surface.call` containers
    /// excepted: each call inside them comes back through the router), after the Plan guard and
    /// before any authorization, key reservation or effect. A refusal is returned as is and
    /// nothing runs. The host refuses the Pool's main bot unless this machine holds the Pool's
    /// brain under a quorum-confirmed fence; every other caller, and every caller with the Pool
    /// off, passes.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    async fn brain_fence(&self, _c: &Caller, _p: &str) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// The end of the brain permit the last [McpHost::brain_fence] of this caller confirmed, when
    /// the call is gated: the router runs the handler inside
    /// [crate::brain_deadline::CALL_BRAIN_DEADLINE] so a mutation after a wait is checked against
    /// it. None when not gated; refused when the permit is already gone.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    fn brain_deadline(&self, _caller: &Caller) -> Result<Option<BrainDeadline>, SurfaceResult> {
        Ok(None)
    }
    /// Whether what `thread` holds may go to a receiver other than its own model (a provider
    /// instance or a reserved voice or media id).
    fn may_send_thread_to(&self, _thread: &ThreadId, _receiver: &str) -> bool {
        false
    }
    /// The result of `path` as the calling thread's model may see it: text of threads holding Google
    /// Workspace data is left out when the model may not receive it.
    async fn screen_tool_result(&self, _g: &McpGrant, _p: &str, _a: &Value, value: Value) -> Value {
        value
    }
    /// Admit one screen request from the active caller.
    async fn screen_run(
        &self,
        c: &Caller,
        a: ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult;
    async fn thread_start(&self, c: &Caller, a: ThreadStartMcpInput) -> SurfaceResult;
    async fn thread_send(&self, c: &Caller, a: ThreadSendArgs) -> SurfaceResult;
    async fn workspace_list(&self, c: &Caller, a: WorkspaceListArgs) -> SurfaceResult;
    async fn workspace_read(&self, c: &Caller, a: WorkspaceReadArgs) -> SurfaceResult;
    async fn workspace_search(&self, c: &Caller, a: WorkspaceSearchArgs) -> SurfaceResult;
    async fn authorize_workspace_write(
        &self,
        c: &Caller,
        a: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError>;
    async fn workspace_write(&self, c: &Caller, a: WorkspaceWriteArgs) -> SurfaceResult;
    async fn worktree_list(&self, c: &Caller, a: WorktreeListArgs) -> SurfaceResult;
    async fn worktree_inventory(&self, c: &Caller, a: WorktreeInventoryArgs) -> SurfaceResult;
    async fn authorize_worktree_remove(
        &self,
        c: &Caller,
        a: &WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError>;
    async fn worktree_remove(&self, c: &Caller, a: WorktreeRemoveArgs) -> SurfaceResult;
    async fn authorize_worktree_cleanup(
        &self,
        c: &Caller,
        a: &WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError>;
    async fn worktree_cleanup(&self, c: &Caller, a: WorktreeCleanupArgs) -> SurfaceResult;
    async fn project_list(&self, c: &Caller, a: ProjectListArgs) -> SurfaceResult;
    async fn provider_list(&self, c: &Caller, a: ProviderListArgs) -> SurfaceResult;
    async fn provider_diagnose(&self, _c: &Caller, _a: ProviderDiagnoseArgs) -> SurfaceResult {
        not_supported("provider.diagnose")
    }
    async fn provider_addable_list(
        &self,
        _c: &Caller,
        _a: ProviderAddableListArgs,
    ) -> SurfaceResult {
        not_supported("provider.addable_list")
    }
    /// Authorize a keyed `terminal.*` mutation (`terminal:operate` grant + handle ownership check)
    /// before the MCP router reserves `clientRequestId`. Returns `Err(SurfaceResult)` directly so
    /// `needs_human` (pending person-only dock approval) or `capability_denied` never burns the key.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    async fn authorize_terminal_operate(
        &self,
        caller: &Caller,
        path: &str,
        handle: Option<&str>,
    ) -> Result<(), SurfaceResult>;
    async fn terminal_list(&self, c: &Caller, a: TerminalListArgs) -> SurfaceResult;
    async fn terminal_read(&self, c: &Caller, a: TerminalReadArgs) -> SurfaceResult;
    async fn terminal_open(&self, c: &Caller, a: TerminalOpenArgs) -> SurfaceResult;
    async fn terminal_write(&self, c: &Caller, a: TerminalWriteArgs) -> SurfaceResult;
    async fn terminal_clear(&self, c: &Caller, a: TerminalHandleKeyedArgs) -> SurfaceResult;
    async fn terminal_restart(&self, c: &Caller, a: TerminalHandleKeyedArgs) -> SurfaceResult;
    async fn terminal_close(&self, c: &Caller, a: TerminalHandleKeyedArgs) -> SurfaceResult;
    async fn project_read(&self, c: &Caller, a: ProjectReadInput) -> SurfaceResult;
    async fn authorize_project_create(
        &self,
        c: &Caller,
        a: &ProjectCreateArgs,
    ) -> Result<(), SurfaceError>;
    async fn project_create(&self, c: &Caller, a: ProjectCreateArgs) -> SurfaceResult;
    async fn authorize_project_update(
        &self,
        c: &Caller,
        a: &ProjectUpdateArgs,
    ) -> Result<(), SurfaceError>;
    async fn project_update(&self, c: &Caller, a: ProjectUpdateArgs) -> SurfaceResult;
    async fn thread_read(&self, c: &Caller, a: ThreadReadArgs) -> SurfaceResult;
    async fn thread_turn_diff(&self, c: &Caller, a: ThreadTurnDiffArgs) -> SurfaceResult;
    /// A remote surface path (`goat2_host_peer::remote_surface`: a thread's diff, workspace,
    /// worktree or pull requests, or the schedules) whose `host` (`machine` on `pull_request.list`)
    /// names another machine: that machine's answer. `None` runs the call here (no such argument,
    /// or it names this machine). Called after the call's gates and key reservation.
    async fn surface_remote(&self, _c: &Caller, _p: &str, _a: &Value) -> Option<SurfaceResult> {
        None
    }
    async fn thread_list(&self, c: &Caller, a: ThreadListArgs) -> SurfaceResult;
    async fn thread_wait(&self, c: &Caller, a: ThreadWaitArgs) -> SurfaceResult;
    /// Returns true when an omitted-`host` `thread.wait` will auto-route to a remote peer launched
    /// by `caller`, so the MCP edge grants remote timeout headroom.
    fn thread_wait_uses_remote_host(&self, _c: &Caller, _thread_id: &ThreadId) -> bool {
        false
    }
    /// `thread.replies_inbox` (lane goat2_mcp_reply_delivery S3): the outside MCP client's replies after
    /// its cursor.
    async fn thread_replies_inbox(&self, _c: &Caller, _a: ThreadRepliesInboxArgs) -> SurfaceResult {
        not_supported_msg("the reply inbox is not available on this host")
    }
    async fn mailbox_register(&self, _c: &Caller, _a: MailboxRegisterArgs) -> SurfaceResult {
        not_supported_msg("external mailboxes are not available on this host")
    }
    async fn mailbox_send(&self, _c: &Caller, _a: MailboxSendArgs) -> SurfaceResult {
        not_supported_msg("external mailboxes are not available on this host")
    }
    async fn mailbox_read(&self, _c: &Caller, _a: MailboxReadArgs) -> SurfaceResult {
        not_supported_msg("external mailboxes are not available on this host")
    }
    async fn mailbox_wait(&self, _c: &Caller, _a: MailboxWaitArgs) -> SurfaceResult {
        not_supported_msg("external mailboxes are not available on this host")
    }
    async fn mailbox_close(&self, _c: &Caller, _a: MailboxCloseArgs) -> SurfaceResult {
        not_supported_msg("external mailboxes are not available on this host")
    }
    /// S3: an outside MCP client's keyed `thread.send` answer as the edge hands it out, a replayed one
    /// included (a retry after a lost answer or a host restart never reaches `thread_send`): watches the
    /// message for the client's reply inbox again when nothing does and sets `inbox` to where its
    /// reply stands. Hosts without an inbox return the answer as it is.
    async fn refresh_send_inbox(&self, _c: &Caller, result: SurfaceResult) -> SurfaceResult {
        result
    }
    /// `resources/read goat://threads/<id>/replies` (lane goat2_mcp_reply_delivery S2): the thread's
    /// [goat2_contracts::ThreadRepliesSnapshot], under `thread.read`'s authorization.
    async fn thread_replies_read(&self, _c: &Caller, _thread_id: ThreadId) -> SurfaceResult {
        not_supported_msg("thread replies are not available on this host")
    }
    /// `subscriptions/listen` on a thread's replies resource: a receiver that yields once per change
    /// (a run start or end, a request opened or answered; a burst coalesces into one), until the receiver is dropped.
    /// Same authorization as [McpHost::thread_replies_read].
    fn thread_replies_watch(
        &self,
        _c: &Caller,
        _thread_id: &ThreadId,
    ) -> Result<mpsc::Receiver<()>, Box<SurfaceError>> {
        Err(Box::new(SurfaceError::new(
            ErrorCode::Unavailable,
            "not_supported",
            "thread replies are not available on this host",
            false,
        )))
    }
    async fn thread_stop(&self, c: &Caller, a: ThreadStopArgs) -> SurfaceResult;
    async fn authorize_thread_interrupt(
        &self,
        c: &Caller,
        a: &ThreadInterruptArgs,
    ) -> Result<(), SurfaceError>;
    async fn thread_interrupt(&self, c: &Caller, a: ThreadInterruptArgs) -> SurfaceResult;
    /// Refuses a `thread.resend` the caller may not make before its key is reserved, with the
    /// same error the execution would give.
    async fn authorize_thread_resend(
        &self,
        c: &Caller,
        a: &ThreadResendArgs,
    ) -> Result<(), SurfaceError>;
    /// `thread.resend`: answer a thread's pending "The engine could not start. Retry or drop?".
    async fn thread_resend(&self, c: &Caller, a: ThreadResendArgs) -> SurfaceResult;
    async fn report_result(&self, c: &Caller, a: ReportResultArgs) -> SurfaceResult;
    async fn user_send(&self, c: &Caller, a: UserSendArgs) -> SurfaceResult;
    async fn request_ask(&self, c: &Caller, a: RequestAskArgs) -> SurfaceResult;
    /// `html.render` (P3-R): publish a page into the caller's own thread.
    async fn html_render(&self, c: &Caller, a: HtmlRenderArgs) -> SurfaceResult;
    async fn html_list(&self, c: &Caller, a: HtmlListArgs) -> SurfaceResult;
    /// Read a request from the caller thread's durable store, independently of its actor/run.
    async fn handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError>;
    /// Read-only authorization: does not use a key or cause an effect, and refuses with the
    /// same error the execution check in thread_organize would. A retry authorized at
    /// admission may receive the already-admitted result; a revocation after admission does
    /// not retract it.
    async fn authorize_thread_organize(
        &self,
        c: &Caller,
        a: &ThreadOrganizeInput,
    ) -> Result<(), SurfaceError>;
    /// Organize the caller's own thread or child.
    async fn thread_organize(&self, c: &Caller, a: ThreadOrganizeInput) -> SurfaceResult;
    /// Change an existing thread's model and/or reasoning options while keeping its conversation
    /// and worktree (`thread.set_model`).
    async fn thread_set_model(&self, _c: &Caller, _a: ThreadSetModelArgs) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_available",
            "thread.set_model is not available on this host",
            false,
        )
    }
    async fn authorize_thread_fork(
        &self,
        c: &Caller,
        a: &ThreadForkArgs,
    ) -> Result<(), SurfaceError>;
    async fn thread_fork(&self, c: &Caller, a: ThreadForkArgs) -> SurfaceResult;
    async fn authorize_thread_merge_back(
        &self,
        c: &Caller,
        a: &ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError>;
    async fn thread_merge_back(&self, c: &Caller, a: ThreadMergeBackArgs) -> SurfaceResult;
    /// Open decisions and questions of the caller and its workers (`decision.list`).
    async fn decision_list(&self, _c: &Caller, _a: DecisionListArgs) -> SurfaceResult {
        not_supported_msg("no decisions here")
    }
    /// One open decision (`decision.read`).
    async fn decision_read(&self, _c: &Caller, _a: DecisionReadArgs) -> SurfaceResult {
        not_supported_msg("no decisions here")
    }
    /// Answer a worker's decision or question (`decision.answer`).
    async fn decision_answer(&self, _c: &Caller, _a: DecisionAnswerInput) -> SurfaceResult {
        not_supported_msg("no decisions here")
    }
    /// Hand a worker's open item to the person (`decision.escalate`).
    async fn decision_escalate(&self, _c: &Caller, _a: DecisionEscalateInput) -> SurfaceResult {
        not_supported_msg("no decisions here")
    }
    /// A bot reads its notes.
    async fn bot_notes_read(&self, _c: &Caller, _a: BotNotesReadArgs) -> SurfaceResult {
        not_supported_msg("no bot notes here")
    }
    async fn bot_wait_until(&self, _c: &Caller, _a: BotWaitUntilArgs) -> SurfaceResult {
        not_supported_msg("no bot waits here")
    }
    async fn bot_list_waits(&self, _c: &Caller, _a: BotListWaitsArgs) -> SurfaceResult {
        not_supported_msg("no bot waits here")
    }
    async fn bot_cancel_wait(&self, _c: &Caller, _a: BotCancelWaitArgs) -> SurfaceResult {
        not_supported_msg("no bot waits here")
    }
    /// A bot reads pending proposals.
    async fn bot_proposals(&self, _c: &Caller, _a: BotProposalsArgs) -> SurfaceResult {
        not_supported_msg("no bot proposals here")
    }
    /// A bot proposes a member bot for review.
    async fn bot_propose(&self, _c: &Caller, _a: BotProposeArgs) -> SurfaceResult {
        not_supported_msg("no bot proposals here")
    }
    /// A bot saves or corrects a note.
    async fn bot_notes_change(&self, _c: &Caller, _a: BotNotesChangeArgs) -> SurfaceResult {
        not_supported_msg("no bot notes here")
    }
    /// The main bot makes its proactive messages quieter because the person asked.
    async fn bot_proactive_update(&self, _c: &Caller, _a: BotProactiveUpdateArgs) -> SurfaceResult {
        not_supported_msg("no proactive bot here")
    }
    /// `handoff.create` / `request_secret` (`goat_handoff_create`): open or collect a value-free
    /// secret request card in the caller's thread.
    async fn handoff_create(&self, _c: &Caller, _a: RequestSecretInput) -> SurfaceResult {
        not_supported_msg("secret handoffs are not supported here")
    }
    /// `handoff.withdraw` / `goat_handoff_withdraw`: withdraw an open request this thread asked for.
    async fn handoff_withdraw(&self, _c: &Caller, _a: HandoffWithdrawArgs) -> SurfaceResult {
        not_supported("handoff withdrawal")
    }
    /// `queued_run.start`: ok `{accepted: true, threadId, queuedRunId, runId}` (`runId` null
    /// while the run waits for a slot), or an error whose `reason` is the refusal. Keyed by
    /// `clientRequestId` once the path's catalog entry carries `idempotency: "key"`.
    async fn authorize_queued_run_start(
        &self,
        c: &Caller,
        a: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError>;
    async fn queued_run_start(&self, c: &Caller, a: QueuedRunStartArgs) -> SurfaceResult;
    /// Read-only: the upload is the calling thread's (its card exists). Refuses as the execution
    /// would; no key is used and nothing is written.
    async fn authorize_attachment_prepare_upload(
        &self,
        c: &Caller,
        a: &AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError>;
    /// `attachment.prepare_upload`: an upload URL in the calling thread's upload record, made by
    /// this caller; the record keeps the key, so the same key and arguments answer the same claim.
    async fn attachment_prepare_upload(
        &self,
        c: &Caller,
        a: AttachmentPrepareUploadArgs,
    ) -> SurfaceResult;
    /// `attachment.deliver`: copy files of this machine into the calling thread and attach them to
    /// the running turn's reply.
    async fn attachment_deliver(&self, c: &Caller, a: AttachmentDeliverArgs) -> SurfaceResult;
    /// `attachment.pending_list`: the caller's unsent uploads, without URLs.
    async fn attachment_pending_list(
        &self,
        c: &Caller,
        a: AttachmentPendingListArgs,
    ) -> SurfaceResult;
    /// `attachment.discard`: remove one of the caller's unsent uploads.
    async fn attachment_discard(&self, c: &Caller, a: AttachmentDiscardArgs) -> SurfaceResult;
    /// Validate the caller and target without delivering. Cross-thread targets use thread.send's
    /// authorization during the send effect.
    async fn authorize_thread_send_attachments(
        &self,
        c: &Caller,
        a: &ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError>;
    /// `thread.send_attachments`: same-thread sends use the person's send_input path; cross-thread
    /// sends copy the caller's uploads through thread.send's attachment path.
    async fn thread_send_attachments(
        &self,
        c: &Caller,
        a: ThreadSendAttachmentsArgs,
    ) -> SurfaceResult;
    /// `host.status` (`goat_host_status`): live local and Pen 2 remote host capacity, metrics, and placement.
    async fn mcp_host_status(&self, _c: &Caller, _a: HostStatusArgs) -> SurfaceResult {
        not_supported("host.status")
    }
    /// The diagnostics service whose storage guard answers `storage.usage` and `storage.clean`
    /// (scan, consent tickets, the host.jsonl audit line); None = not available on this host.
    fn storage_diagnostics(&self) -> Option<HostDiagnostics> {
        None
    }
    /// `host.diagnostics` (`goat_host_diagnostics`): read-only local host health, stalls, strays,
    /// storage usage, and structured redacted `host.jsonl` tail.
    async fn mcp_host_diagnostics(&self, _c: &Caller, _a: HostDiagnosticsArgs) -> SurfaceResult {
        not_supported("host.diagnostics")
    }
    /// A person's `offload_thread` or `delete_finished_threads` for a thread of this machine: answers
    /// with `threadOffload` or `threadCleanup`.
    async fn person_thread_command(
        &self,
        _frame: ClientFrame,
    ) -> Result<CommandValue, CommandError> {
        Err(not_available("this host cannot do that"))
    }
    /// Host start: continues or ends the thread moves the last process left open.
    fn resume_thread_moves(&self) {}
    /// `thread.launch`: create and optionally start a top-level thread locally or on a remote Pen 2 peer.
    async fn thread_launch(&self, _c: &Caller, _a: ThreadLaunchArgs) -> SurfaceResult {
        not_supported("thread.launch")
    }
    /// `task.create`: delegate a bounded task locally or to a remote Pen 2 peer.
    async fn task_create(&self, _c: &Caller, _a: TaskCreateArgs) -> SurfaceResult {
        not_supported("task.create")
    }
    /// `thread.status`: read a thread's run phase and activity locally or on a remote Pen 2 peer.
    async fn thread_status(&self, _c: &Caller, _a: ThreadStatusArgs) -> SurfaceResult {
        not_supported("thread.status")
    }
    /// `origin.report`: send a report back to this thread's remote origin or local launcher.
    async fn origin_report(&self, _c: &Caller, _a: OriginReportArgs) -> SurfaceResult {
        not_supported("origin.report")
    }
    /// `artifact.pull`: one file of a thread on a linked machine into this thread's `artifacts/`.
    async fn artifact_pull(&self, _c: &Caller, _a: ArtifactPullArgs) -> SurfaceResult {
        not_supported("artifact.pull")
    }
    /// `artifact.push`: one file of this thread into a thread's `artifacts/` on a linked machine.
    async fn artifact_push(&self, _c: &Caller, _a: ArtifactPushArgs) -> SurfaceResult {
        not_supported("artifact.push")
    }
    /// Pre-key authorization for destructive control-plane writes (`settings.write`):
    /// allowed directly inside `full-access` (except `machine.decommission`, where a person approves
    /// the exact machine and plan in every mode); otherwise raises an
    /// inline dock approval popup and returns `Err(SurfaceResult::NeedsHuman { .. })` without
    /// burning `clientRequestId`.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    async fn authorize_control_write(
        &self,
        _c: &Caller,
        _p: &str,
        _target: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Pre-authorization policy and sanitizer validation for appearance writes
    /// (`appearance.theme_set`, `machine.color_set`): checks `enableAgentThemeWrites` and CSS/color
    /// validation BEFORE prompting a person for `settings.write` approval or reserving
    /// `clientRequestId`.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    async fn precheck_appearance_write(
        &self,
        _c: &Caller,
        _p: &str,
        _a: &Value,
    ) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Pre-authorization host-state validation for extended control-plane writes (`bot.create`,
    /// `bot.update`, `skill.set_enabled`): verifies bot existence, Main Bot face invariants,
    /// enabled provider/model selection, and skill validity BEFORE opening a person approval card
    /// or reserving `clientRequestId`.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    async fn precheck_control_extended_write(
        &self,
        _c: &Caller,
        _p: &str,
        _a: &Value,
    ) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Pre-key authorization for extra-dispatch writes (`pull_request.link`,
    /// `queue.{edit,cancel,reorder,resume}`, `review_findings.record`, `task.cancel`): validates
    /// arguments and target ownership, then enforces `ApprovalRequired` capability approval
    /// without burning `clientRequestId`.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    async fn authorize_extra_write(
        &self,
        _c: &Caller,
        _p: &str,
        _a: &Value,
    ) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Pre-key authorization for destructive scheduled task writes (`schedule.create`,
    /// `schedule.update`, `schedule.delete`, `schedule.run`): enforces run fence, hard-blocks
    /// recursive `schedule.create` from scheduled task runs, enforces privilege ceilings, and
    /// opens an inline dock approval request for `ApprovalRequired` callers without burning
    /// `clientRequestId`. `event_driven`: the call asks for a webhook or app event trigger, which
    /// only the person may set up.
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason preserves existing McpHost SurfaceResult refusal boundary
    async fn authorize_schedule_write(
        &self,
        _caller_: &Caller,
        _path_: &str,
        _target_task_id_: Option<&str>,
        _mutates_execution_: bool,
        _event_driven_: bool,
    ) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// `environment.settings_read`: read host settings (redacted; person-only values omitted).
    async fn environment_settings_read(
        &self,
        _c: &Caller,
        _a: EnvironmentSettingsReadArgs,
    ) -> SurfaceResult {
        not_supported("environment.settings_read")
    }
    /// `environment.usage`: read aggregated local token & cost usage from the host Usage Ledger.
    async fn environment_usage(&self, _c: &Caller, _a: EnvironmentUsageArgs) -> SurfaceResult {
        not_supported("environment.usage")
    }
    /// `environment.settings_update`: update allowlisted host settings via `UpdateSettings`.
    async fn environment_settings_update(
        &self,
        _c: &Caller,
        _a: EnvironmentSettingsUpdateArgs,
    ) -> SurfaceResult {
        not_supported("environment.settings_update")
    }
    /// `provider.set_enabled`: enable or disable a provider instance via `SetProviderInstance`.
    async fn provider_set_enabled(&self, _c: &Caller, _a: ProviderSetEnabledArgs) -> SurfaceResult {
        not_supported("provider.set_enabled")
    }
    /// `provider.update`: update a provider instance's enabled state and/or Code Mode setting.
    async fn provider_update(&self, _c: &Caller, _a: ProviderUpdateArgs) -> SurfaceResult {
        not_supported("provider.update")
    }
    /// Resolve whether `goat_run` (`code.run`) is exposed for `grant` (2-layer probe + freeze).
    async fn resolve_code_mode_exposed(&self, _g: &McpGrant) -> bool {
        false
    }
    /// Non-`None` when the OS sandbox probe currently gates `goat_run` off (fail-closed).
    fn sandbox_gate_reason(&self) -> Option<String> {
        None
    }
    /// Live check whether the provider instance currently has `codeMode == Off`.
    /// Used on `code.run` execution so switching a provider to `Off` takes effect immediately in
    /// running sessions without mutating the frozen `tools/list` surface.
    fn is_code_mode_disabled_live(&self, _g: &McpGrant) -> bool {
        false
    }
    /// Latest probed provider CLI/engine version for metadata-only Code Mode telemetry.
    fn provider_version(&self, _g: &McpGrant) -> Option<String> {
        None
    }
    /// Record Layer 2 MCP `initialize` client capability hint (never used for permissions).
    fn record_mcp_initialize(
        &self,
        _g: &McpGrant,
        _client_name: Option<&str>,
        _has_native_code_mode: bool,
    ) {
    }
    /// Shared QuickJS cell supervisor for `code.run` (`goat_run`).
    fn screen_supervisor(&self) -> Option<Arc<Supervisor>> {
        None
    }
    /// The browser router that holds a tab while a person answers its CAPTCHA.
    fn engine_router(&self) -> Option<Arc<RoutingTabPort>> {
        None
    }
    /// Host-authoritative cell replay journal store.
    fn cell_journals(&self) -> Option<Arc<CellJournalStore>> {
        None
    }
    /// Ephemeral redacted script store referenced by `scriptBlobId`.
    fn ephemeral_scripts(&self) -> Option<Arc<EphemeralScriptStore>> {
        None
    }
    /// Per-turn shared task counter enforcing `CODE_TASKS_PER_TURN_MAX` (8).
    fn turn_code_task_count(&self, _caller: &Caller) -> Arc<AtomicU32> {
        Arc::new(AtomicU32::new(0))
    }
    /// Redact live and pattern-matched secrets from free-form text.
    fn redact_text(&self, text: &str) -> String {
        crate::secrets::redact::redact_text(text)
    }
    /// Persist a strictly source-free `TurnItemBody::ScreenCell` row for a finished code cell.
    async fn record_code_cell_item(
        &self,
        _c: &Caller,
        _cell_id: &str,
        _status: ScreenRunStatus,
        _action: ScreenCellActionKind,
        _started_at: String,
        _duration_ms: u64,
    ) {
    }
    /// Fallback hook to attach `CodeCellApprovalMeta` to an opened approval request if not
    /// already embedded at `RequestOpened` time.
    async fn attach_code_cell_approval(
        &self,
        _c: &Caller,
        _request_id: &str,
        _meta: CodeCellApprovalMeta,
    ) {
    }
    /// Receive a redacted and bounded Code Mode notification.
    async fn emit_code_cell_notify(&self, _c: &Caller, _cell_id: &str, _seq: u32, _message: &str) {}
    /// Record live inner-call progress for an in-flight `goat_run` cell and rebroadcast any
    /// matching running timeline row.
    async fn update_code_run_progress(
        &self,
        _c: &Caller,
        _cell_id: &str,
        _title: Option<String>,
        _inner_calls: Vec<CodeRunInnerCall>,
        _total: u32,
    ) {
    }
    /// Finalize inner-call progress for a finished `goat_run` cell and store a cell-id-matched
    /// recovery snapshot for engines that strip MCP tool results.
    async fn finish_code_run_progress(
        &self,
        _c: &Caller,
        _cell_id: &str,
        _title: Option<String>,
        _inner_calls: Vec<CodeRunInnerCall>,
        _total: u32,
    ) {
    }
    /// `provider.set_default`: set the default provider/model via `SetProviderInstance` + `UpdateSettings`.
    async fn provider_set_default(&self, _c: &Caller, _a: ProviderSetDefaultArgs) -> SurfaceResult {
        not_supported("provider.set_default")
    }
    /// provider.use: choose the account new work of a driver uses when it names none.
    async fn provider_use(&self, _c: &Caller, _a: ProviderUseArgs) -> SurfaceResult {
        not_supported("provider.use")
    }
    /// `provider.check`: refresh provider probes and model catalogs via `RefreshProviders`.
    async fn provider_check(&self, _c: &Caller, _a: ProviderCheckArgs) -> SurfaceResult {
        not_supported("provider.check")
    }
    /// `machine.status`: read local and fleet machine status (redacted).
    async fn machine_status(&self, _c: &Caller, _a: MachineStatusArgs) -> SurfaceResult {
        not_supported("machine.status")
    }
    /// `machine.connect`: open a remote machine connection via `OpenMachine` (+ optional `SetMachineInterest`).
    async fn machine_connect(&self, _c: &Caller, _a: MachineConnectArgs) -> SurfaceResult {
        not_supported("machine.connect")
    }
    /// `machine.trust`: trust a changed machine identity via `TrustMachine`.
    async fn machine_trust(&self, _c: &Caller, _a: MachineTrustArgs) -> SurfaceResult {
        not_supported("machine.trust")
    }
    /// `machine.forget`: forget a bound machine via `ForgetMachine`.
    async fn machine_forget(&self, _c: &Caller, _a: MachineForgetArgs) -> SurfaceResult {
        not_supported("machine.forget")
    }
    /// `machine.cordon`: cordon a machine so it refuses new placements while preserving running work.
    async fn machine_cordon(&self, _c: &Caller, _a: MachineCordonArgs) -> SurfaceResult {
        not_supported("machine.cordon")
    }
    /// `machine.uncordon`: uncordon a machine back to active placement admission.
    async fn machine_uncordon(&self, _c: &Caller, _a: MachineUncordonArgs) -> SurfaceResult {
        not_supported("machine.uncordon")
    }
    /// `machine.drain`: transition a machine into draining (or drained if zero runs are active).
    async fn machine_drain(&self, _c: &Caller, _a: MachineDrainArgs) -> SurfaceResult {
        not_supported("machine.drain")
    }
    /// `machine.complete_drain`: finalize draining once zero active runs remain.
    async fn machine_complete_drain(
        &self,
        _c: &Caller,
        _a: MachineCompleteDrainArgs,
    ) -> SurfaceResult {
        not_supported("machine.complete_drain")
    }
    /// `machine.hide`: hide a bound machine from this hub's fleet views (#4438).
    async fn machine_hide(&self, _c: &Caller, _a: MachineHideArgs) -> SurfaceResult {
        not_supported("machine.hide")
    }
    /// `machine.unhide`: show a hidden machine again (#4438).
    async fn machine_unhide(&self, _c: &Caller, _a: MachineHideArgs) -> SurfaceResult {
        not_supported("machine.unhide")
    }
    /// `machine.decommission`: drain, wait, uninstall/wipe, leave, forget and power off a machine (#4437).
    async fn machine_decommission(
        &self,
        _c: &Caller,
        _a: MachineDecommissionArgs,
    ) -> SurfaceResult {
        not_supported("machine.decommission")
    }
    /// `machine.decommission_status`: the decommissions this host keeps (#4437).
    async fn machine_decommission_status(
        &self,
        _c: &Caller,
        _a: MachineDecommissionStatusArgs,
    ) -> SurfaceResult {
        not_supported("machine.decommission_status")
    }
    /// `machine.placement`: rank eligible fleet machines for workload placement.
    async fn machine_placement(&self, _c: &Caller, _a: MachinePlacementArgs) -> SurfaceResult {
        not_supported("machine.placement")
    }
    async fn memory_search(&self, _c: &Caller, _a: MemorySearchArgs) -> SurfaceResult {
        memory_unavailable("memory.search")
    }
    async fn memory_read(&self, _c: &Caller, _a: MemoryReadArgs) -> SurfaceResult {
        memory_unavailable("memory.read")
    }
    async fn memory_edit(&self, _c: &Caller, _a: MemoryEditArgs) -> SurfaceResult {
        memory_unavailable("memory.edit")
    }
    async fn memory_remember(&self, _c: &Caller, _a: MemoryRememberArgs) -> SurfaceResult {
        memory_unavailable("memory.remember")
    }
    async fn memory_forget(&self, _c: &Caller, _a: MemoryForgetArgs) -> SurfaceResult {
        memory_unavailable("memory.forget")
    }
    async fn memory_source(&self, _c: &Caller, _a: MemorySourceArgs) -> SurfaceResult {
        memory_unavailable("memory.source")
    }
    async fn memory_status(&self, _c: &Caller, _a: MemoryStatusArgs) -> SurfaceResult {
        memory_unavailable("memory.status")
    }
    /// `schedule.create` (`goat_schedule_create`): create a persistent scheduled task.
    async fn schedule_create(&self, _c: &Caller, _a: ScheduleCreateArgs) -> SurfaceResult {
        not_supported("schedule.create")
    }
    /// `schedule.list` (`goat_schedule_list`): list scheduled tasks in scope.
    async fn schedule_list(&self, _c: &Caller, _a: ScheduleListArgs) -> SurfaceResult {
        not_supported("schedule.list")
    }
    /// `schedule.update` (`goat_schedule_update`): update or pause a scheduled task.
    async fn schedule_update(&self, _c: &Caller, _a: ScheduleUpdateArgs) -> SurfaceResult {
        not_supported("schedule.update")
    }
    /// `schedule.delete` (`goat_schedule_delete`): delete a scheduled task.
    async fn schedule_delete(&self, _c: &Caller, _a: ScheduleDeleteArgs) -> SurfaceResult {
        not_supported("schedule.delete")
    }
    /// `schedule.run` (`goat_schedule_run`): dispatch an immediate manual run of a scheduled task.
    async fn schedule_run(&self, _c: &Caller, _a: ScheduleRunArgs) -> SurfaceResult {
        not_supported("schedule.run")
    }
    /// `schedule.delivery_list` (`goat_schedule_delivery_list`): list retained webhook deliveries.
    async fn schedule_delivery_list(
        &self,
        _c: &Caller,
        _a: ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        not_supported("schedule.delivery_list")
    }
    /// `schedule.test_filter` (`goat_schedule_test_filter`): dry-run a webhook task's filters,
    /// semantic classifier and template against a sample payload (B-06).
    async fn schedule_test_filter(&self, _c: &Caller, _a: ScheduleTestFilterArgs) -> SurfaceResult {
        not_supported("schedule.test_filter")
    }
    /// `scheduler.status` (`goat_scheduler_status`): read fleet placement and scheduler status.
    async fn scheduler_status(&self, _c: &Caller, _a: SchedulerStatusArgs) -> SurfaceResult {
        not_supported("scheduler.status")
    }
    /// `decision.request`: request a durable decision with options on this thread.
    async fn decision_request(&self, _c: &Caller, _a: DecisionRequestArgs) -> SurfaceResult {
        not_supported("decision.request")
    }
    /// `task.read`: inspect a delegated child task or launched thread's state and latest output.
    async fn task_read(&self, _c: &Caller, _a: TaskReadArgs) -> SurfaceResult {
        not_supported("task.read")
    }
    /// MCP `tasks/list`: list delegated child tasks and launches owned by the calling thread.
    async fn task_list(&self, _c: &Caller, _a: TaskListArgs) -> SurfaceResult {
        not_supported("task.list")
    }
    /// `task.cancel`: cancel a running delegated child task or launched thread.
    async fn task_cancel(&self, _c: &Caller, _a: TaskCancelArgs) -> SurfaceResult {
        not_supported("task.cancel")
    }
    /// `thread.search`: search thread titles and messages across this host.
    async fn thread_search(&self, _c: &Caller, _a: ThreadSearchArgs) -> SurfaceResult {
        not_supported("thread.search")
    }
    /// `thread.unwatch`: stop completion notifications on a thread.
    async fn thread_unwatch(&self, _c: &Caller, _a: ThreadUnwatchArgs) -> SurfaceResult {
        not_supported("thread.unwatch")
    }
    /// Dispatch extra dynamically registered MCP tool paths handled outside the core trait methods.
    async fn dispatch_extra(&self, _c: &Caller, _p: &str, _a: Value) -> Option<SurfaceResult> {
        None
    }
    /// Peer-authorized host-level `repo.map` (`projectId` or absolute `path` outside a thread),
    /// called only after the owning host verified the bound full peer (`RemoteThreads` + `ControlThreads`).
    async fn peer_repo_map(&self, _peer_id: &str, _a: Value) -> SurfaceResult {
        not_supported("peer repo.map")
    }
    /// Calling-machine check for remote `repo.map` targeting another machine's project or
    /// outside-workspace absolute path (called before handshake and rechecked before send).
    async fn authorize_remote_repo_map(
        &self,
        _c: &Caller,
        _target: &RemoteRepoMapTarget,
    ) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Recheck live authority before a keyed channel action, including cached receipts.
    async fn authorize_channel_action(
        &self,
        _c: &Caller,
        _p: &str,
        _a: &Value,
    ) -> Result<String, SurfaceResult> {
        Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "channel_action_denied",
            "Channel action unavailable.",
            false,
        ))
    }
    /// Runs one `discord.*` tool for `caller`, after the router checked [McpHost::discord_tool_gate].
    async fn discord_tool(&self, _c: &Caller, _p: &str, _a: Value) -> SurfaceResult {
        unavailable(
            "discord_not_connected",
            "Discord is not connected on this host.",
        )
    }
    /// Runs one `telegram.*` tool for `caller`, after the router checked [McpHost::telegram_tool_gate].
    async fn telegram_tool(&self, _c: &Caller, _p: &str, _a: Value) -> SurfaceResult {
        unavailable(
            "telegram_not_connected",
            "Telegram is not connected on this host.",
        )
    }
    /// Runs one `slack.*` tool for `caller`, after the router checked [McpHost::slack_tool_gate].
    async fn slack_tool(&self, _c: &Caller, _p: &str, _a: Value) -> SurfaceResult {
        unavailable(
            "slack_not_connected",
            "Slack is not connected on this host.",
        )
    }
    /// Pre-key authorization for `device.open` so revoked access cannot replay cached credentials.
    async fn authorize_device_open(&self, _caller: &Caller) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Pre-key authorization and precondition check for Part 5 modular MCP paths.
    async fn authorize_part5(&self, _c: &Caller, _p: &str, _a: &Value) -> Result<(), SurfaceError> {
        Ok(())
    }
    /// Dispatch Part 5 modular MCP paths (`worktree.status`, `worktree.handoff`,
    /// `project.clone`, `project.delete`, `thread.diff`, `queue.promote_to_steer`).
    async fn dispatch_part5(&self, _c: &Caller, _p: &str, _a: Value) -> Option<SurfaceResult> {
        None
    }
    /// `appearance.theme_read` (`goat_appearance_theme_read`): read active appearance theme & policy.
    async fn appearance_theme_read(
        &self,
        _c: &Caller,
        _a: AppearanceThemeReadArgs,
    ) -> SurfaceResult {
        not_supported("appearance.theme_read")
    }
    /// `appearance.theme_set` (`goat_appearance_theme_set`): publish or clear a sanitized environment theme.
    async fn appearance_theme_set(
        &self,
        _c: &Caller,
        _a: AppearanceThemeSetInput,
    ) -> SurfaceResult {
        not_supported("appearance.theme_set")
    }
    /// `machine.color_set` (`goat_machine_color_set`): set or clear this host machine's accent color.
    async fn machine_color_set(&self, _c: &Caller, _a: MachineColorSetInput) -> SurfaceResult {
        not_supported("machine.color_set")
    }
    /// Runs one local-control-plane-only `connector.*` tool for `caller` (Phase 1).
    async fn connector_tool(&self, _c: &Caller, _p: &str, _a: Value) -> SurfaceResult {
        unavailable(
            "connectors_unavailable",
            "Connector service is not available on this host.",
        )
    }
}
