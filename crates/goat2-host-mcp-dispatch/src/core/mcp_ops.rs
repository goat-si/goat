//! The 11 Part 1 MCP paths' effects ([McpHost] for [Host]). Authority comes from the caller
//! (token -> thread -> active run): a thread may only send to, read, wait on and stop its own
//! children; a worker may not start children (depth 1); a parent runs up to its configured
//! concurrent child budget (default `DEFAULT_MAX_CHILDREN_PER_PARENT` = 32).

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::limits::{
    BLOB_THRESHOLD_BYTES, NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS,
};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ChildStarted, EngineConfig, InputSource, ItemId, LogEvent, ParentRef,
    REQUEST_SECRET_DEFAULT_TIMEOUT_MS, RequestId, RequestKind, RequestOpened, RequestOrigin,
    RequestOutcome, RequestResolved, RequestSecret, RequestSecretDelivery, RequestSecretInput,
    SecretDelivery, SecretRequestKind, SecretRequestKindKnown, StartMode, ThreadCard, ThreadId,
    ThreadKind, UserNotified,
};
use serde_json::{Value, json};

use super::actor::{InputAck, Msg, NewInput};
use super::commands::{NewThread, ask};
use super::peer_exec::*;
use super::schedule_writes::*;
use super::thread_list::*;
use super::{ChildOutcome, Host};
use crate::McpSurface;
use crate::api::{
    AskKind, Caller, DecisionRequestArgs, ErrorCode, Handoff, HandoffObservation,
    HandoffWithdrawArgs, HtmlListArgs, HtmlRenderArgs, ListDetail, McpGrant, McpHost, NextCall,
    ProjectListArgs, QueuedRunStartArgs, ReportResultArgs, RequestAskArgs, SurfaceError,
    SurfaceResult, TaskCancelArgs, TaskListArgs, TaskReadArgs, ThreadListArgs, ThreadReadArgs,
    ThreadSearchArgs, ThreadSendArgs, ThreadStartMcpInput, ThreadStopArgs, ThreadUnwatchArgs,
    ThreadWaitArgs, UserSendArgs, WorkspaceListArgs, WorkspaceReadArgs, WorkspaceSearchArgs,
    WorkspaceWriteArgs,
};
use crate::mcp::outbound::MCP_LIST_PAGE_MAX_BYTES;
use crate::skills::builtin::{code_mode_off, effective_code_mode};
use crate::util::new_id;

// The rest of the MCP effects, by topic (PART_HOT W3 slice 2). Each module reads this one's names
// through `use super::*;` and its items are re-exported here, so `mcp_ops::<item>` paths hold.
mod aside_bridge;
mod attachments_requests;
mod channel_tools;
mod child_start;
mod child_wait;
mod connectors;
mod decisions_tasks;
mod environment;
pub(crate) mod event_routines;
mod handoffs;
mod image_metadata;
mod inbox_watch;
mod long_output;
mod mailbox;
mod organize;
mod peer_search;
mod projects;
mod provider_list;
mod provider_list_compact;
mod providers_worktrees;
mod repo_map;
mod schedules;
mod screen_run;
mod slack;
mod summaries;
mod thread_actions;
mod thread_read_wait;
mod thread_search;
mod thread_send;
mod thread_start;
mod waits;
mod workspace;
mod workspace_files;
use self::child_start::*;
#[cfg(test)]
use self::screen_run::image_size;
use self::summaries::*;
pub(crate) use self::thread_send::sent_message_preview;
use self::workspace::*;

fn mcp_command_key(caller: &Caller, path: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        serde_json::to_vec(&(caller.thread_id.as_str(), path, id)).expect("serializable key"),
    );
    format!(
        "mcp-{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Closes a newly-opened waiting secret card if the `handoff.create` future is dropped before it
/// settles (v1 `SecretRequestTool.ts:194-199` `closeCard` on exit).
struct CloseSecretOnDrop<'a> {
    host: &'a Host,
    thread_id: &'a ThreadId,
    request_id: &'a RequestId,
    armed: bool,
}

impl Drop for CloseSecretOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            super::secret_ledger::close_secret_request_if_open(
                self.host,
                self.thread_id,
                self.request_id,
                RequestOutcome::Cancel,
            );
        }
    }
}

// `outside_client_for_caller`, `is_plan_mode_key` and `is_plan_mode_option_id` live in goat2-host-ports (PART_HOT
// Wave 2 W2-ports): the MCP router checks external clients and Plan mode with them.
pub(crate) use goat2_host_ports::core::mcp_ops::outside_client_for_caller;

fn caller_bot_memory_scope(host: &Host, caller: &Caller) -> crate::memory::access::BotMemoryScope {
    let Some(card) = host.store().card(&caller.thread_id) else {
        // Fail closed if a Bot/Worker caller's card cannot be loaded.
        return crate::memory::access::BotMemoryScope {
            bot_id: None,
            exclude_shared_memory: matches!(caller.kind, ThreadKind::Bot | ThreadKind::Worker),
        };
    };
    match super::actor::resolve_owning_bot_status(host, &card) {
        super::actor::OwningBotResolution::Found(bot) => {
            crate::memory::access::BotMemoryScope::for_bot(
                bot.bot_id.as_str(),
                !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
                    .personal_memory,
            )
        }
        super::actor::OwningBotResolution::OrphanedBot => {
            // Fail closed for orphaned/deleted bot threads or workers whose bot lineage no longer
            // resolves to a live BotProfile.
            crate::memory::access::BotMemoryScope {
                bot_id: None,
                exclude_shared_memory: true,
            }
        }
        super::actor::OwningBotResolution::NotABot => {
            crate::memory::access::BotMemoryScope::default()
        }
    }
}

fn isolated_memory_denial(host: &Host, caller: &Caller) -> Option<SurfaceResult> {
    (!crate::bot::capabilities::personal_memory_access(host, &caller.thread_id)).then(|| {
        err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot access personal memory.",
        )
    })
}

/// Memory reaches every later chat, on any provider, and does not say where a line came from.
fn workspace_memory_denial(host: &Host, caller: &Caller) -> Option<SurfaceResult> {
    host.keeps_workspace_data(&caller.thread_id).then(|| {
        err(
            ErrorCode::PermissionDenied,
            goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            "This chat holds Google Workspace data, so it cannot write to memory that other chats read.",
        )
    })
}

fn history_denial(host: &Host, caller: &Caller, target: &ThreadId) -> Option<SurfaceError> {
    (outside_client_for_caller(caller).is_none()
        && &caller.thread_id != target
        && !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
            .history)
        .then(|| {
            SurfaceError::new(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
                false,
            )
        })
}

fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
}

fn authorize_project_creator(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "bots_only",
            "Only bots can create projects",
            false,
        )))
    }
}

fn authorize_project_updater(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Only bots can update projects",
            false,
        )))
    }
}

/// The error inside an ownership refusal (ownership checks only return errors).
fn refusal(result: Box<SurfaceResult>) -> SurfaceError {
    match *result {
        SurfaceResult::Error { error } => error,
        _ => unreachable!("ownership checks only return errors"),
    }
}

/// The thread an attachment call acts on. Upload preparation, listing and discard always pass
/// `None`, keeping them caller-only. A cross-thread send is authorized by thread.send in its
/// effect, so this step only verifies the calling thread and resolves the requested target.
fn attachment_target(
    host: &Host,
    caller: &Caller,
    thread: Option<&ThreadId>,
) -> Result<ThreadId, Box<SurfaceError>> {
    if host.store().card(&caller.thread_id).is_none() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        )));
    }
    Ok(thread.cloned().unwrap_or_else(|| caller.thread_id.clone()))
}

/// Tries a reply inbox watch makes to read a thread log that fails (backing off 2, 4, 8 and 16 s)
/// before it files a `failed` delivery saying the reply could not be followed.
const INBOX_WATCH_ATTEMPTS: u32 = 5;

#[async_trait]
impl McpHost for McpSurface {
    fn call_busy(&self) -> Option<Box<dyn std::any::Any + Send>> {
        Some(Box::new(self.stall_recorder().busy()))
    }
    fn note_read_result(&self, caller: &Caller, value: &serde_json::Value) {
        self.note_private_output_read(&caller.thread_id, value);
    }
    fn bot_proposals_enabled(&self) -> bool {
        self.options().bot_proposals_enabled
    }
    fn may_send_thread_to(&self, thread: &ThreadId, receiver: &str) -> bool {
        self.may_send_thread_to_id(thread, receiver)
    }
    async fn screen_tool_result(
        &self,
        grant: &McpGrant,
        path: &str,
        args: &Value,
        value: Value,
    ) -> Value {
        let reader = crate::core::workspace_relay::ResultReader::Thread(&grant.thread_id);
        Host::screen_tool_result(self, reader, path, args, value).await
    }
    async fn screen_tools_enabled(&self) -> bool {
        let settings = self.settings_store().get();
        if settings.computer_use_enabled || settings.enable_agent_browser_access {
            return true;
        }
        // screen.app/tab/phone({ host }) drive another machine under that machine's own switches,
        // so a host with a bound peer keeps the cell runner listed whatever it allows itself.
        let has_peer = <Host as crate::api::WsHost>::fleet(self)
            .and_then(Result::ok)
            .is_some_and(|fleet| fleet.machines.len() > 1);
        has_peer || self.devices().any_agent_access_allowed().await
    }
    fn artifacts_enabled(&self) -> bool {
        self.artifact_store().is_some()
    }
    fn asset_service(&self) -> Option<std::sync::Arc<crate::assets::AssetService>> {
        Some(self.files_state().assets().clone())
    }
    async fn media_caller_context(&self, c: &Caller) -> Option<crate::api::MediaCallerContext> {
        <Host as crate::api::WsHost>::thread_media_context(self, &c.thread_id).await
    }
    fn slack_tool_gate(&self, caller: Option<&Caller>) -> goat2_contracts::SlackToolGate {
        caller.map_or_else(Default::default, |caller| slack::gate(self, caller))
    }
    async fn slack_tool(&self, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
        slack::run(self, caller, path, args).await.map_or_else(
            |e| SurfaceResult::err(e.surface_code(), e.code, e.message, e.retryable),
            SurfaceResult::ok,
        )
    }
    fn discord_tool_gate(&self) -> goat2_contracts::DiscordToolGate {
        if !self.bot_channels_enabled() {
            return Default::default();
        }
        self.bot_channels()
            .map_or_else(Default::default, |m| m.discord_tools().gate())
    }
    fn telegram_tool_gate(&self) -> goat2_contracts::TelegramToolGate {
        if !self.bot_channels_enabled() {
            return Default::default();
        }
        self.bot_channels()
            .map_or_else(Default::default, |m| m.telegram_tools().gate())
    }
    async fn authorize_channel_action(
        &self,
        caller: &Caller,
        path: &str,
        args: &Value,
    ) -> Result<String, SurfaceResult> {
        channel_tools::channel_action(self, caller, path, args).await
    }
    async fn discord_tool(&self, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
        channel_tools::run(self, caller, path, args).await
    }
    async fn telegram_tool(&self, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
        channel_tools::run(self, caller, path, args).await
    }
    async fn connector_tool(&self, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
        self.mcp_connector_tool(caller, path, args).await
    }
    async fn provider_list(
        &self,
        caller: &Caller,
        args: crate::api::ProviderListArgs,
    ) -> SurfaceResult {
        self.mcp_provider_list(caller, args).await
    }

    async fn authorize_terminal_operate(
        &self,
        caller: &Caller,
        path: &str,
        handle: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        super::mcp_terminal::authorize_operate(self, caller, path, handle).await
    }

    async fn terminal_list(
        &self,
        caller: &Caller,
        args: crate::api::TerminalListArgs,
    ) -> SurfaceResult {
        let listed = super::mcp_terminal::list(self, caller, args).await;
        super::mcp_terminal_activity::add(self, caller, listed).await
    }

    async fn terminal_read(
        &self,
        caller: &Caller,
        args: crate::api::TerminalReadArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::read(self, caller, args).await
    }

    async fn terminal_open(
        &self,
        caller: &Caller,
        args: crate::api::TerminalOpenArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::open(self, caller, args).await
    }

    async fn terminal_write(
        &self,
        caller: &Caller,
        args: crate::api::TerminalWriteArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::write(self, caller, args).await
    }

    async fn terminal_clear(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::clear(self, caller, args).await
    }

    async fn terminal_restart(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::restart(self, caller, args).await
    }

    async fn terminal_close(
        &self,
        caller: &Caller,
        args: crate::api::TerminalHandleKeyedArgs,
    ) -> SurfaceResult {
        super::mcp_terminal::close(self, caller, args).await
    }

    async fn worktree_list(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeListArgs,
    ) -> SurfaceResult {
        self.mcp_worktree_list(caller, args).await
    }
    async fn worktree_inventory(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeInventoryArgs,
    ) -> SurfaceResult {
        let repo = args.repo.as_deref().map(std::path::Path::new);
        let ctx = match self.caller_inventory_context(caller, repo) {
            Ok(ctx) => ctx,
            Err(refusal) => return *refusal,
        };
        let git = crate::worktree::git::Git::default();
        match crate::worktree::inventory::scan(&git, &ctx, repo).await {
            Ok(facts) => {
                let entries: Vec<_> = facts.into_iter().map(|f| f.entry).collect();
                // Sent as the host serializes it: WorktreeMcpInventoryResult's ProjectText would
                // trim a real path that ends in a space (review P2). tests/mcp_worktree.rs checks
                // the shape still decodes as the contract type.
                SurfaceResult::ok(json!({"worktrees": entries}))
            }
            Err(error) => inventory_error(error),
        }
    }
    async fn authorize_worktree_remove(
        &self,
        caller: &Caller,
        _: &crate::api::WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError> {
        self.authorize_worktree_remover(caller)
            .map_err(|error| *error)
    }
    async fn worktree_remove(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeRemoveArgs,
    ) -> SurfaceResult {
        self.mcp_worktree_remove(caller, args).await
    }
    async fn authorize_worktree_cleanup(
        &self,
        caller: &Caller,
        args: &crate::api::WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError> {
        if args.dry_run {
            Ok(())
        } else {
            self.authorize_worktree_remover(caller)
                .map_err(|error| *error)
        }
    }
    async fn worktree_cleanup(
        &self,
        caller: &Caller,
        args: crate::api::WorktreeCleanupArgs,
    ) -> SurfaceResult {
        self.mcp_worktree_cleanup(caller, args).await
    }
    async fn workspace_search(&self, caller: &Caller, args: WorkspaceSearchArgs) -> SurfaceResult {
        self.mcp_workspace_search(caller, args).await
    }

    async fn authorize_workspace_write(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError> {
        self.workspace_write_root(caller, args)
            .await
            .map(|_| ())
            .map_err(|failure| match *failure {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "Authorization failed",
                    false,
                ),
            })
    }

    async fn workspace_write(&self, caller: &Caller, args: WorkspaceWriteArgs) -> SurfaceResult {
        self.mcp_workspace_write(caller, args).await
    }

    async fn workspace_read(&self, caller: &Caller, args: WorkspaceReadArgs) -> SurfaceResult {
        self.mcp_workspace_read(caller, args).await
    }

    async fn workspace_list(&self, caller: &Caller, args: WorkspaceListArgs) -> SurfaceResult {
        self.mcp_workspace_list(caller, args).await
    }

    async fn project_list(&self, caller: &Caller, args: ProjectListArgs) -> SurfaceResult {
        self.mcp_project_list(caller, args).await
    }

    async fn authorize_project_create(
        &self,
        caller: &Caller,
        _: &crate::api::ProjectCreateArgs,
    ) -> Result<(), SurfaceError> {
        authorize_project_creator(caller).map_err(|error| *error)
    }

    async fn project_create(
        &self,
        caller: &Caller,
        args: crate::api::ProjectCreateArgs,
    ) -> SurfaceResult {
        self.mcp_project_create(caller, args).await
    }

    async fn authorize_project_update(
        &self,
        caller: &Caller,
        args: &crate::api::ProjectUpdateArgs,
    ) -> Result<(), SurfaceError> {
        if args.input.repository_actions_enabled.is_some() {
            return Err(SurfaceError::new(
                ErrorCode::PermissionDenied,
                "person_only",
                "Only a person can change repository actions",
                false,
            ));
        }
        authorize_project_updater(caller).map_err(|error| *error)
    }

    async fn project_update(
        &self,
        caller: &Caller,
        args: crate::api::ProjectUpdateArgs,
    ) -> SurfaceResult {
        self.mcp_project_update(caller, args).await
    }

    async fn project_read(
        &self,
        caller: &Caller,
        args: goat2_contracts::ProjectReadInput,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host.as_ref().map(|h| h.as_str()),
        ) {
            Ok(Some(peer)) => {
                let args = serde_json::to_value(&args).unwrap_or_default();
                let args = goat2_host_ports::remote_symmetry::without_host(args);
                let path = "project.read";
                return crate::mcp::remote_dispatch::project_remote(
                    self, caller, &peer, path, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(refused) => return refused,
        }
        let projects = match self.forge_state().projects() {
            Ok(projects) => projects,
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        match projects.get(&args.project_id, false) {
            Some(project) => SurfaceResult::ok(goat2_contracts::ProjectReadResult {
                project,
                host: None,
            }),
            None => err(ErrorCode::NotFound, "not_found", "Project not found"),
        }
    }

    async fn handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError> {
        self.mcp_handoff_read(thread, handoff_id).await
    }
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.options().data_dir.clone())
    }

    fn write_tool_output(
        &self,
        thread: &ThreadId,
        name: &str,
        text: &str,
    ) -> Option<std::path::PathBuf> {
        self.may_read_saved_files(thread)
            .then(|| Host::write_tool_output(self, thread, name, text))
            .flatten()
    }

    fn mark_private_cells(&self, thread: &ThreadId) {
        self.mcp_state().mark_private_cells(thread);
    }

    fn save_long_output(
        &self,
        thread: &ThreadId,
        text: &str,
    ) -> Option<goat2_host_kit::output_spill::SavedOutput> {
        self.mcp_save_long_output(thread, text)
    }

    fn redact_untrusted_value(&self, value: &mut serde_json::Value) {
        crate::control::redact_host_value(self, value);
    }

    fn keys(&self) -> Option<crate::mcp::keys::KeysHandle> {
        Some(Host::keys(self))
    }

    fn grant(&self, token: &str) -> Option<McpGrant> {
        let matched = self.mcp_state().grant(token);
        // B-08 MCP boundary: never a grant for a confined API thread, whatever token it holds.
        if let Some(grant) = &matched
            && self.is_confined_thread(&grant.thread_id)
        {
            return None;
        }
        if matched.is_some() {
            return matched;
        }
        if let Some(client_grant) = self.secrets_state().client_tokens().verify(token) {
            self.secrets_state()
                .client_tokens()
                .mark_used(&client_grant.token_id);
            return Some(McpGrant::outside_client(client_grant));
        }
        None
    }

    fn aside_turn_grant(
        &self,
        client: &crate::auth::ClientTokenGrant,
        goat_turn: &str,
    ) -> goat2_host_ports::api::AsideTurnMatch {
        self.named_aside_turn(client, goat_turn)
    }

    fn aside_turn_open_to(&self, client: &crate::auth::ClientTokenGrant) -> bool {
        self.has_aside_turn_for(client)
    }

    fn aside_tool_list(
        &self,
        client: &crate::auth::ClientTokenGrant,
    ) -> Option<goat2_host_ports::api::AsideToolList> {
        self.aside_tools(client)
    }

    async fn caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError> {
        self.mcp_caller(grant).await
    }

    async fn is_plan_mode(&self, caller: &Caller) -> bool {
        self.is_caller_in_plan_mode(caller)
    }

    async fn caller_in_plan_mode(&self, caller: &Caller) -> bool {
        self.is_caller_in_plan_mode(caller)
    }

    async fn thread_runs_fenced(&self, thread: &str) -> bool {
        Host::thread_runs_fenced(self, &ThreadId::new(thread)).await
    }

    async fn brain_fence(&self, caller: &Caller, _path: &str) -> Result<(), SurfaceResult> {
        // An outside MCP client has no bot thread; with the Pool off the gate is one atomic load.
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(());
        }
        crate::bot::output_allowed(self, &caller.thread_id)
            .await
            .map_err(|why| err(ErrorCode::FailedPrecondition, "brain_fenced", why))
    }

    fn brain_deadline(
        &self,
        caller: &Caller,
    ) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, SurfaceResult> {
        if caller.kind != ThreadKind::Bot || outside_client_for_caller(caller).is_some() {
            return Ok(None);
        }
        // Right after brain_fence passed: the permit it confirmed (gone already: refused).
        crate::bot::pool_brain::output_permit(self, &caller.thread_id)
            .map(|permit| {
                permit.map(|p| goat2_host_ports::brain_deadline::BrainDeadline {
                    until: p.until,
                    until_wall_ms: p.until_wall_ms,
                })
            })
            .map_err(|why| {
                err(
                    ErrorCode::FailedPrecondition,
                    "brain_fenced",
                    why.to_string(),
                )
            })
    }

    async fn screen_run(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult {
        // The owned task outlives a disconnected MCP caller, so it can persist an in-flight
        // effect before releasing the run fence.
        let host = self.clone();
        let caller = caller.clone();
        match tokio::spawn(
            async move { host.screen_run_owned(&caller, args, screen_capable).await },
        )
        .await
        {
            Ok(result) => result,
            Err(_) => err(
                ErrorCode::Unavailable,
                "unknown_outcome",
                "The screen cell ended unexpectedly; its effects may have landed.",
            ),
        }
    }

    async fn thread_start(&self, caller: &Caller, args: ThreadStartMcpInput) -> SurfaceResult {
        self.mcp_thread_start(caller, args).await
    }

    async fn thread_send(&self, caller: &Caller, args: ThreadSendArgs) -> SurfaceResult {
        // A waited reply can hold private connector content.
        let target = args.thread_id.clone();
        let sent = self.mcp_thread_send(caller, args).await;
        self.carry_private_output(&target, &caller.thread_id);
        sent
    }

    async fn thread_replies_read(&self, caller: &Caller, thread_id: ThreadId) -> SurfaceResult {
        if let Some(denied) = history_denial(self, caller, &thread_id) {
            return denied.into();
        }
        // thread.read's authorization: any thread of this machine (readable_local_thread); the MCP
        // edge checks a client token's scope.
        let card = match self.readable_local_thread(&thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let lines = match self.log_after(&card.id, 0).await {
            Ok(lines) => lines,
            Err(e) => return *e,
        };
        let running = self
            .store()
            .card_and_fold(&card.id)
            .is_some_and(|(_, fold)| fold.active_run_id.is_some());
        // Also read as a resource, which does not pass the tool dispatcher.
        self.carry_private_output(&card.id, &caller.thread_id);
        match serde_json::to_value(crate::api::replies_snapshot(&card.id, &lines, running)) {
            Ok(value) => SurfaceResult::ok(value),
            Err(e) => internal(e),
        }
    }

    fn thread_replies_watch(
        &self,
        caller: &Caller,
        thread_id: &ThreadId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, Box<SurfaceError>> {
        self.mcp_thread_replies_watch(caller, thread_id)
    }

    async fn thread_replies_inbox(
        &self,
        caller: &Caller,
        args: crate::api::ThreadRepliesInboxArgs,
    ) -> SurfaceResult {
        self.mcp_thread_replies_inbox(caller, args).await
    }

    async fn mailbox_register(
        &self,
        caller: &Caller,
        args: crate::api::MailboxRegisterArgs,
    ) -> SurfaceResult {
        self.mcp_mailbox_register(caller, args).await
    }

    async fn mailbox_send(
        &self,
        caller: &Caller,
        args: crate::api::MailboxSendArgs,
    ) -> SurfaceResult {
        self.mcp_mailbox_send(caller, args).await
    }

    async fn mailbox_read(
        &self,
        caller: &Caller,
        args: crate::api::MailboxReadArgs,
    ) -> SurfaceResult {
        self.mcp_mailbox_read(caller, args).await
    }

    async fn mailbox_wait(
        &self,
        caller: &Caller,
        args: crate::api::MailboxWaitArgs,
    ) -> SurfaceResult {
        self.mcp_mailbox_wait(caller, args).await
    }

    async fn mailbox_close(
        &self,
        caller: &Caller,
        args: crate::api::MailboxCloseArgs,
    ) -> SurfaceResult {
        let Some(client) = outside_client_for_caller(caller) else {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "mailbox.close is only for outside MCP clients",
            );
        };
        let now_ms = crate::core::external_mailbox::now_unix_ms();
        match self
            .mcp_state()
            .external_mailboxes()
            .close_async(
                client.token_id.clone(),
                args.peer_id,
                args.mailbox_token,
                now_ms,
            )
            .await
        {
            Ok(res) => match serde_json::to_value(res) {
                Ok(v) => SurfaceResult::ok(v),
                Err(e) => internal(e),
            },
            Err(e) => SurfaceResult::Error {
                error: e.into_surface_error(),
            },
        }
    }

    async fn refresh_send_inbox(&self, caller: &Caller, result: SurfaceResult) -> SurfaceResult {
        self.mcp_refresh_send_inbox(caller, result).await
    }

    // v1 `ThreadDiffMcpService.ts:38-56`: authorize before checking the range.
    async fn thread_turn_diff(
        &self,
        caller: &Caller,
        args: crate::api::ThreadTurnDiffArgs,
    ) -> SurfaceResult {
        self.mcp_thread_turn_diff(caller, args).await
    }

    async fn surface_remote(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Option<SurfaceResult> {
        crate::mcp::remote_dispatch::surface_with_host(self, caller, path, args).await
    }

    async fn thread_read(&self, caller: &Caller, args: ThreadReadArgs) -> SurfaceResult {
        let source = args.thread_id.clone();
        let read = self.mcp_thread_read(caller, args).await;
        self.carry_private_output(&source, &caller.thread_id);
        read
    }

    async fn thread_list(&self, caller: &Caller, args: ThreadListArgs) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot list conversation history.",
            );
        }
        self.thread_list_peer_authorized(Some(self), caller, args)
            .await
    }

    async fn thread_wait(&self, caller: &Caller, args: ThreadWaitArgs) -> SurfaceResult {
        let source = args.thread_id.clone();
        let waited = self.mcp_thread_wait(caller, args).await;
        self.carry_private_output(&source, &caller.thread_id);
        waited
    }

    fn thread_wait_uses_remote_host(&self, caller: &Caller, thread_id: &ThreadId) -> bool {
        matches!(
            crate::mcp::remote_dispatch::resolve_target_host_for_thread(
                self, caller, thread_id, None
            ),
            Ok(Some(_))
        )
    }

    async fn authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadInterruptArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_authorize_thread_interrupt(caller, args).await
    }

    async fn thread_interrupt(
        &self,
        caller: &Caller,
        args: crate::api::ThreadInterruptArgs,
    ) -> SurfaceResult {
        self.mcp_thread_interrupt(caller, args).await
    }

    async fn thread_stop(&self, caller: &Caller, args: ThreadStopArgs) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_stop_remote(
                    self,
                    caller,
                    &peer_host,
                    args.thread_id,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        let card = match self.own_child_or_launch(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        // Never queued behind a start in flight (Host::stop_thread).
        match self.stop_thread(&card.id, false).await {
            Ok(run) => SurfaceResult::ok(json!({ "threadId": card.id, "stoppedRunId": run })),
            Err(r) => internal(r.message),
        }
    }

    async fn report_result(&self, caller: &Caller, args: ReportResultArgs) -> SurfaceResult {
        self.mcp_report_result(caller, args).await
    }

    async fn person_thread_command(
        &self,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        match frame {
            goat2_contracts::ClientFrame::DeleteFinishedThreads { .. } => {
                crate::mcp::thread_cleanup::command(self, frame).await
            }
            frame => crate::mcp::offload::offload_thread(self, frame).await,
        }
    }

    fn resume_thread_moves(&self) {
        crate::mcp::offload::resume_open_moves(self);
    }

    async fn thread_launch(
        &self,
        caller: &Caller,
        args: crate::api::ThreadLaunchArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::thread_launch(self, caller, args).await
    }

    async fn task_create(
        &self,
        caller: &Caller,
        args: crate::api::TaskCreateArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::task_create(self, self, caller, args).await
    }

    async fn thread_status(
        &self,
        caller: &Caller,
        mut args: crate::api::ThreadStatusArgs,
    ) -> SurfaceResult {
        let resolved_host = match crate::mcp::remote_dispatch::resolve_target_host_for_thread(
            self,
            caller,
            &args.thread_id,
            args.host.as_deref(),
        ) {
            Ok(h) => h,
            Err(e) => return e,
        };
        if let Some(peer_host) = resolved_host {
            args.host = Some(peer_host);
        }
        if args.host.is_some()
            && outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read remote conversation history.",
            );
        }
        if let Some(denied) = history_denial(self, caller, &args.thread_id) {
            return denied.into();
        }
        crate::mcp::remote_dispatch::thread_status(self, caller, args).await
    }

    async fn origin_report(
        &self,
        caller: &Caller,
        args: crate::api::OriginReportArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::origin_report(self, caller, args).await
    }

    async fn artifact_pull(
        &self,
        caller: &Caller,
        args: crate::api::ArtifactPullArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::artifact_transfer::pull(self, caller, args).await
    }

    async fn artifact_push(
        &self,
        caller: &Caller,
        args: crate::api::ArtifactPushArgs,
    ) -> SurfaceResult {
        crate::mcp::remote_dispatch::artifact_transfer::push(self, caller, args).await
    }

    async fn memory_search(
        &self,
        caller: &Caller,
        args: crate::api::MemorySearchArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_search_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    async fn memory_read(
        &self,
        caller: &Caller,
        args: crate::api::MemoryReadArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_read_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    async fn memory_edit(
        &self,
        caller: &Caller,
        args: crate::api::MemoryEditArgs,
    ) -> SurfaceResult {
        if let Some(denied) =
            isolated_memory_denial(self, caller).or_else(|| workspace_memory_denial(self, caller))
        {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_edit_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    async fn memory_remember(
        &self,
        caller: &Caller,
        args: crate::api::MemoryRememberArgs,
    ) -> SurfaceResult {
        if let Some(denied) =
            isolated_memory_denial(self, caller).or_else(|| workspace_memory_denial(self, caller))
        {
            return denied;
        }
        let card = self.store().card(&caller.thread_id);
        let default_project = Some(crate::memory::mcp::derive_project_key(
            card.as_ref()
                .and_then(|c| c.project_id.as_ref().map(|p| p.as_str())),
            card.as_ref().map(|c| c.engine.cwd.as_str()),
            &caller.thread_id,
        ));
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_remember_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            default_project,
            &bot_scope,
        )
        .await
    }

    async fn memory_forget(
        &self,
        caller: &Caller,
        args: crate::api::MemoryForgetArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_forget_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    async fn memory_source(
        &self,
        caller: &Caller,
        args: crate::api::MemorySourceArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_source_with_scope(
            self.secrets_state().memory(),
            caller,
            args,
            &bot_scope,
        )
        .await
    }

    async fn memory_status(
        &self,
        caller: &Caller,
        _args: crate::api::MemoryStatusArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let bot_scope = caller_bot_memory_scope(self, caller);
        crate::memory::mcp::handle_status_with_scope(
            self.secrets_state().memory(),
            caller,
            &bot_scope,
        )
        .await
    }

    async fn authorize_schedule_write(
        &self,
        caller: &Caller,
        path: &str,
        target_task_id: Option<&str>,
        mutates_execution: bool,
        event_driven: bool,
    ) -> Result<(), SurfaceResult> {
        crate::scheduled_tasks::gate::fence_and_authorize_schedule_write(
            self,
            caller,
            path,
            target_task_id,
            mutates_execution,
            event_driven,
        )
        .await
        .map(|_fenced| ())
    }

    async fn schedule_create(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        self.mcp_schedule_create(caller, args).await
    }

    async fn schedule_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let card = self.store().card(&caller.thread_id);
        let caller_project_id = card
            .as_ref()
            .and_then(|c| c.project_id.as_ref())
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());
        let tasks = self.bot_state().scheduled_tasks();
        let listed = match args.project_id.as_deref().map(str::trim) {
            Some(project) => tasks.list_tasks(Some(project)),
            None => tasks.list_manageable_tasks(&caller_project_id),
        };
        match listed {
            Ok(tasks) => {
                let mut value = json!({ "tasks": tasks });
                if caller.kind == ThreadKind::Bot {
                    value["appEventConnections"] = event_routines::connections(self);
                }
                SurfaceResult::ok(value)
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_update(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        self.mcp_schedule_update(caller, args).await
    }

    async fn schedule_delete(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        self.mcp_schedule_delete(caller, args).await
    }

    async fn schedule_run(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleRunArgs,
    ) -> SurfaceResult {
        self.mcp_schedule_run(caller, args).await
    }

    async fn schedule_delivery_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_delivery_list(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        let caller_project_id = self
            .store()
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        match self
            .bot_state()
            .scheduled_tasks()
            .list_deliveries(&args.scheduled_task_id, Some(&caller_project_id))
        {
            Ok(deliveries) => {
                let seen: Vec<_> = deliveries.into_iter().map(|d| d.for_agent()).collect();
                SurfaceResult::ok(json!({ "deliveries": seen }))
            }
            Err(e) => schedule_error_to_surface(e),
        }
    }

    async fn schedule_test_filter(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleTestFilterArgs,
    ) -> SurfaceResult {
        if let Err(msg) = crate::mcp::schedule::validate_test_filter(&args) {
            return err(ErrorCode::InvalidRequest, "invalid_params", msg);
        }
        // The semantic filter sends the caller's sample to the background model.
        if args.semantic_filter.is_some() && self.keeps_workspace_data(&caller.thread_id) {
            let model = goat2_host_ports::core::git_text_context::text_generation_route(
                self.providers_service(),
                self.settings_store(),
            );
            if !model.is_some_and(|model| Host::may_send_thread_to(self, &caller.thread_id, &model))
            {
                return err(
                    ErrorCode::PermissionDenied,
                    goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
                    "This chat holds Google Workspace data that the background model may not receive.",
                );
            }
        }
        let caller_project_id = self
            .store()
            .card(&caller.thread_id)
            .and_then(|c| c.project_id)
            .map(|p| p.as_str().to_owned())
            .unwrap_or_else(|| "default".to_owned());

        goat2_host_ports::core::mcp_ops::run_schedule_test_filter(
            self.bot_state().scheduled_tasks(),
            &caller_project_id,
            caller.thread_id.as_str(),
            args,
            Some(
                self.bot_state()
                    .scheduled_tasks()
                    .event_classifier_or_default(
                        self.providers_service(),
                        self.settings_store(),
                        &self.options().data_dir,
                        goat2_host_core::core::instructions::extract_reasoning_effort,
                    ),
            ),
        )
        .await
    }

    async fn scheduler_status(
        &self,
        _caller: &Caller,
        args: crate::mcp::schedule::SchedulerStatusArgs,
    ) -> SurfaceResult {
        crate::mcp::schedule::execute_scheduler_status(self, args).await
    }

    async fn user_send(&self, caller: &Caller, args: UserSendArgs) -> SurfaceResult {
        self.mcp_user_send(caller, args).await
    }

    async fn authorize_thread_fork(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadForkArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.thread_id.as_ref())
            .map_err(|e| *e)
    }

    async fn thread_fork(
        &self,
        caller: &Caller,
        args: crate::api::ThreadForkArgs,
    ) -> SurfaceResult {
        self.mcp_thread_fork(caller, args).await
    }

    async fn authorize_thread_merge_back(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.source_thread_id.as_ref())
            .map_err(|e| *e)?;
        self.mcp_fork_target(caller, Some(&args.target_thread_id))
            .map_err(|e| *e)
    }

    async fn thread_merge_back(
        &self,
        caller: &Caller,
        args: crate::api::ThreadMergeBackArgs,
    ) -> SurfaceResult {
        self.mcp_thread_merge_back(caller, args).await
    }

    async fn authorize_thread_resend(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadResendArgs,
    ) -> Result<(), crate::api::SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer).
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        }
        self.resend_target(caller, &args.thread_id)
            .map(|_| ())
            .map_err(refusal)
    }

    /// `thread.resend` (GOAT 2; GOAT 1 had no agent answer to a failed start, its resend was
    /// automatic and bounded: SelectRecoveryResends.ts:24-90 @ 916b5ccc1b2). Answers the target's
    /// "The engine could not start. Retry or drop?" on this machine, or with `host` on the
    /// machine that owns it.
    async fn thread_resend(
        &self,
        caller: &Caller,
        args: crate::api::ThreadResendArgs,
    ) -> SurfaceResult {
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(peer_host)) => {
                return crate::mcp::remote_dispatch::thread_resend_remote(
                    self, caller, &peer_host, args,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => return e,
        }
        if let Err(error) = self.resend_target(caller, &args.thread_id) {
            return *error;
        }
        // The caller's run must still be live while the answer is applied.
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let (card, ceiling) = match self.resend_target(caller, &args.thread_id) {
            Ok(target) => target,
            Err(error) => return *error,
        };
        self.apply_thread_resend(&card.id, args.choice, ceiling, self.caller_label(caller))
            .await
    }

    async fn authorize_thread_organize(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(), crate::api::SurfaceError> {
        // A thread on another machine is authorized there (its launch binding, or a full peer),
        // as for thread.interrupt and thread.send.
        let remote = match crate::mcp::remote_dispatch::resolve_target_host(
            self,
            args.host().map(|h| h.as_str()),
        ) {
            Ok(host) => host.is_some(),
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {
                return Err(SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "invalid host",
                    false,
                ));
            }
        };
        self.authorize_display_destination(caller, args, remote)
            .await?;
        if remote {
            return Ok(());
        }
        self.organize_target(caller, args)
            .map(|_| ())
            .map_err(refusal)
    }

    /// v1 `goat_thread_organize` (apps/server/src/mcp/toolkits/thread/handlers.ts:452-491).
    /// Settling the caller during its turn arms an end-of-turn settle and answers
    /// `settlesWhenTurnEnds` (v1 ThreadManagementService.ts:1661-1673); other actions
    /// return the card's `appliedSeq` as `sequence`.
    async fn thread_organize(
        &self,
        caller: &Caller,
        args: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult {
        self.mcp_thread_organize(caller, args).await
    }

    async fn thread_set_model(
        &self,
        caller: &Caller,
        args: crate::api::ThreadSetModelArgs,
    ) -> SurfaceResult {
        self.mcp_thread_set_model(caller, args).await
    }

    /// v1 apps/server/src/mcp/toolkits/html/handlers.ts:26-50, 80-95 @916b5ccc1b2: the caller's
    /// own thread only; exactly one of html and path; a path only from a full-access thread
    /// (the host reads the file for the caller, so a supervised thread passes the HTML its
    /// provider already let it read).
    async fn html_list(&self, caller: &Caller, args: HtmlListArgs) -> SurfaceResult {
        if args.limit.is_some_and(|n| !(1..=100).contains(&n)) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "limit must be between 1 and 100.",
            );
        }
        let assets = self.files_state().assets().clone();
        let thread = caller.thread_id.clone();
        match tokio::task::spawn_blocking(move || {
            assets.list_html(&thread, args.cursor.as_deref(), args.limit.unwrap_or(20))
        })
        .await
        {
            Ok(Ok(pages)) => SurfaceResult::ok(pages),
            _ => SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                "The saved HTML pages could not be listed.",
                false,
            ),
        }
    }

    async fn html_render(&self, caller: &Caller, args: HtmlRenderArgs) -> SurfaceResult {
        self.mcp_html_render(caller, args).await
    }

    async fn request_ask(&self, caller: &Caller, args: RequestAskArgs) -> SurfaceResult {
        self.mcp_request_ask(caller, args).await
    }

    async fn bot_notes_read(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesReadArgs,
    ) -> SurfaceResult {
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        crate::bot::mcp::notes_read(self, caller, args).await
    }

    async fn bot_wait_until(
        &self,
        caller: &Caller,
        args: crate::api::BotWaitUntilArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::wait_until(self, caller, args).await
    }
    async fn bot_list_waits(
        &self,
        caller: &Caller,
        args: crate::api::BotListWaitsArgs,
    ) -> SurfaceResult {
        crate::bot::waits::list_waits(self, caller, args)
    }
    async fn bot_cancel_wait(
        &self,
        caller: &Caller,
        args: crate::api::BotCancelWaitArgs,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::waits::cancel_wait(self, caller, args)
    }

    async fn bot_proposals(
        &self,
        caller: &Caller,
        args: crate::api::BotProposalsArgs,
    ) -> SurfaceResult {
        if !self.options().bot_proposals_enabled {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "bot proposals are disabled",
                false,
            );
        }
        if caller.kind != goat2_contracts::ThreadKind::Bot
            || crate::bot::registry::bot_of_thread(self, &caller.thread_id).is_none()
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_a_bot",
                "only bot threads can read proposals",
                false,
            );
        }
        match crate::bot::proposals::list_for_bot(self, caller, &args.client_request_id).await {
            Ok(value) => SurfaceResult::ok(serde_json::json!({"botProposals": value})),
            Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
        }
    }
    async fn bot_propose(
        &self,
        caller: &Caller,
        args: crate::api::BotProposeArgs,
    ) -> SurfaceResult {
        if !self.options().bot_proposals_enabled {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "bot proposals are disabled",
                false,
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::proposals::propose(self, caller, args).await
    }

    async fn bot_notes_change(
        &self,
        caller: &Caller,
        args: crate::api::BotNotesChangeArgs,
    ) -> SurfaceResult {
        // Every chat of the bot reads its notes.
        if let Some(denied) = workspace_memory_denial(self, caller) {
            return denied;
        }
        if let Some(denied) = isolated_memory_denial(self, caller) {
            return denied;
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::mcp::notes_change(self, caller, args).await
    }

    async fn bot_proactive_update(
        &self,
        caller: &Caller,
        args: crate::api::BotProactiveUpdateArgs,
    ) -> SurfaceResult {
        use goat2_host_bot::bot::proactive::chat_tool::{Begun, begin, finish, look_up};
        let mut request = {
            let _fenced = match self.fence(caller).await {
                Ok(guard) => guard,
                Err(e) => return *e,
            };
            match begin(self, caller, args) {
                Begun::Done(result) => return *result,
                Begun::Go(request) => request,
            }
        };
        // Stop and the end of the run wait for the fence, so it is not held while Slack or Discord
        // is asked. Taken again, it also proves that the run is still the active one.
        look_up(self, &mut request).await;
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        finish(self, caller, *request).await
    }

    async fn authorize_attachment_prepare_upload(
        &self,
        caller: &Caller,
        _: &crate::api::AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, None)
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_attachment_prepare_upload` (toolkits/attachment/handlers.ts:131-143): the upload is
    /// the calling thread's, made by it. Its record keeps the caller-namespaced key, so the same
    /// key and arguments answer the same claim (after a restart too; a discarded one with
    /// `expiresAt` 0), other arguments are a conflict.
    async fn attachment_prepare_upload(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentPrepareUploadArgs,
    ) -> SurfaceResult {
        self.mcp_attachment_prepare_upload(caller, args).await
    }

    /// v1 `goat_attachment_pending_list` (handlers.ts:144-158): the caller's unsent uploads in its
    /// own thread, whether their bytes arrived, and no URL or token.
    async fn attachment_pending_list(
        &self,
        caller: &Caller,
        _: crate::api::AttachmentPendingListArgs,
    ) -> SurfaceResult {
        let uploads = self.files_state().uploads().clone();
        let thread = caller.thread_id.clone();
        let pending =
            match tokio::task::spawn_blocking(move || uploads.pending(&thread, &thread)).await {
                Ok(pending) => pending,
                Err(e) => return internal(e),
            };
        let mut entries = Vec::with_capacity(pending.len());
        for upload in pending {
            let mut entry = match serde_json::to_value(&upload.metadata) {
                Ok(value) => value,
                Err(e) => return internal(e),
            };
            entry["attachmentId"] = json!(upload.attachment_id);
            entry["expiresAt"] = json!(upload.expires_at);
            entry["uploaded"] = json!(upload.uploaded);
            if let Some(duration_ms) = upload.duration_ms {
                entry["durationMs"] = json!(duration_ms);
            }
            if let Some(width) = upload.width {
                entry["width"] = json!(width);
            }
            if let Some(height) = upload.height {
                entry["height"] = json!(height);
            }
            entries.push(entry);
        }
        SurfaceResult::ok(json!({ "uploads": entries }))
    }

    async fn attachment_deliver(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentDeliverArgs,
    ) -> SurfaceResult {
        self.mcp_attachment_deliver(caller, args).await
    }

    /// v1 `goat_attachment_discard` (handlers.ts:159-188): only the caller that prepared it; a
    /// failed removal leaves the record, so discarding again works.
    async fn attachment_discard(
        &self,
        caller: &Caller,
        args: crate::api::AttachmentDiscardArgs,
    ) -> SurfaceResult {
        self.mcp_attachment_discard(caller, args).await
    }

    async fn authorize_thread_send_attachments(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError> {
        attachment_target(self, caller, args.thread_id.as_ref())
            .map(|_| ())
            .map_err(|e| *e)
    }

    /// v1 `goat_thread_send_attachments` (handlers.ts:189-245) through the person's send_input path
    /// (validation, binding and the command's dedupe are that path's), to the caller's own thread.
    async fn thread_send_attachments(
        &self,
        caller: &Caller,
        args: crate::api::ThreadSendAttachmentsArgs,
    ) -> SurfaceResult {
        self.mcp_thread_send_attachments(caller, args).await
    }

    async fn mcp_host_status(
        &self,
        _caller: &Caller,
        args: crate::api::HostStatusArgs,
    ) -> SurfaceResult {
        let compact = args.compact == Some(true);
        let mut answer = crate::mcp::host_status::execute(self, args).await;
        if compact {
            goat2_host_ports::mcp::host_status_compact::compact_answer(&mut answer);
        }
        answer
    }

    async fn mcp_host_diagnostics(
        &self,
        caller: &Caller,
        args: crate::api::HostDiagnosticsArgs,
    ) -> SurfaceResult {
        self.mcp_mcp_host_diagnostics(caller, args).await
    }

    fn storage_diagnostics(&self) -> Option<crate::diagnostics::HostDiagnostics> {
        self.diagnostics().cloned()
    }

    async fn authorize_queued_run_start(
        &self,
        caller: &Caller,
        args: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError> {
        // A thread on another machine is authorized there (queue_with_host).
        match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(SurfaceResult::Error { error }) => return Err(error),
            Err(_) => {}
        }
        let card = self.own_child(caller, &args.thread_id).map_err(refusal)?;
        crate::core::scope_ceiling::refuse_wider_thread(self, caller, &card)?;
        Ok(())
    }

    async fn queued_run_start(&self, caller: &Caller, args: QueuedRunStartArgs) -> SurfaceResult {
        let raw = serde_json::to_value(&args).unwrap_or_default();
        let path = "queued_run.start";
        if let Some(remote) =
            crate::mcp::extra_dispatch::queue_with_host(self, caller, path, &raw).await
        {
            return remote;
        }
        match self.own_child(caller, &args.thread_id) {
            Ok(_) => self.probe_queued_start_plan(&args.thread_id).await,
            Err(e) => return *e,
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let card = match self.own_child(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        if let Err(refused) = crate::core::scope_ceiling::refuse_wider_thread(self, caller, &card) {
            return refused.into();
        }
        if card.archived_at.is_some() {
            let why = "the thread is archived; only the person can start its queue";
            return SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", why, false);
        }
        match self
            .start_queued_input_after_probe(&card.id, &args.queued_run_id)
            .await
        {
            Ok(started) => SurfaceResult::ok(json!({
                "accepted": true,
                "threadId": card.id,
                "queuedRunId": args.queued_run_id,
                "runId": started.run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    /// `handoff.create` / `request_secret` (`goat_handoff_create`): opens a value-free secret
    /// request card (`RequestOpened` kind `secret`) in the caller's thread, or reports the
    /// status of an existing card named by `clientRequestId`. No secret value is ever stored in
    /// the log or returned here.
    async fn handoff_create(&self, caller: &Caller, args: RequestSecretInput) -> SurfaceResult {
        self.mcp_handoff_create(caller, args).await
    }

    /// `handoff.withdraw` / `goat_handoff_withdraw` (v1 `Handoffs.withdraw`,
    /// `openHandoffEnds.ts:22-27`): withdraws an open request this thread asked for, leaving
    /// browser/computer-use handoffs and already-resolved requests untouched.
    async fn handoff_withdraw(&self, caller: &Caller, args: HandoffWithdrawArgs) -> SurfaceResult {
        self.mcp_handoff_withdraw(caller, args).await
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

    async fn decision_answer(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionAnswerInput,
    ) -> SurfaceResult {
        // Gate D-1 P1-2: human-only connector approval records (`cap_*`) are never answerable by
        // agents via `decision.answer`.
        if args.id.trim().starts_with("cap_") {
            return err(
                ErrorCode::PermissionDenied,
                "human_approval_required",
                "Connector install and Draft->Send approvals require authenticated human confirmation.",
            );
        }
        // A worker this thread launched on another machine is answered there; no fence is held
        // across the network (the caller's run is checked live before the call, as for a remote
        // send).
        match crate::mcp::remote_dispatch::decision_machine(
            self,
            caller,
            &args.id,
            args.host.as_deref(),
        ) {
            Err(e) => return e,
            Ok(Some(machine)) => {
                return crate::mcp::remote_dispatch::decision_answer_remote(
                    self, caller, &machine, args,
                )
                .await;
            }
            Ok(None) => {}
        }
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
        args: goat2_contracts::DecisionEscalateInput,
    ) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        crate::bot::decisions::escalate(self, caller, args).await
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_control_write(
        &self,
        caller: &Caller,
        path: &str,
        target: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        crate::control::gate::authorize_control_write(self, caller, path, target).await
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_appearance_write(
        &self,
        _caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::appearance::mcp::precheck(self, path, args)
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn precheck_control_extended_write(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        if path == "control.run" {
            return crate::mcp::control_plane::precheck_run(self, caller, args).await;
        }
        crate::mcp::control_extended::precheck_write(self, caller, path, args)
    }

    #[allow(clippy::result_large_err)] // reason: the error is the SurfaceResult handed back to the MCP caller unchanged
    async fn authorize_extra_write(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        crate::mcp::extra_dispatch::authorize_extra_write(self, caller, path, args).await
    }

    async fn environment_settings_read(
        &self,
        caller: &Caller,
        args: crate::api::EnvironmentSettingsReadArgs,
    ) -> SurfaceResult {
        crate::control::settings::read(self, caller, args).await
    }

    async fn environment_settings_update(
        &self,
        caller: &Caller,
        args: crate::api::EnvironmentSettingsUpdateArgs,
    ) -> SurfaceResult {
        crate::control::settings::update(self, caller, args).await
    }

    async fn environment_usage(
        &self,
        caller: &Caller,
        args: crate::api::EnvironmentUsageArgs,
    ) -> SurfaceResult {
        self.mcp_environment_usage(caller, args).await
    }

    async fn provider_set_enabled(
        &self,
        caller: &Caller,
        args: crate::api::ProviderSetEnabledArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_enabled(self, caller, args).await
    }

    async fn provider_update(
        &self,
        caller: &Caller,
        args: crate::api::ProviderUpdateArgs,
    ) -> SurfaceResult {
        crate::control::provider::update(self, caller, args).await
    }

    async fn resolve_code_mode_exposed(&self, grant: &McpGrant) -> bool {
        if grant.client.is_some() {
            return false;
        }
        let gate_reason = self.screen_state().sandbox_probe().gate_reason();
        // A process that starts with the code-mode skill off gets goat_run frozen out of tools/list.
        let mut grant = grant.clone();
        let disabled = self.settings_store().get().disabled_built_in_skills;
        grant.code_mode_setting = effective_code_mode(grant.code_mode_setting, &disabled);
        self.mcp_state()
            .code_mode_probes()
            .resolve_exposed_with_sandbox(
                &grant,
                crate::mcp::code_mode::DEFAULT_PROBE_WAIT,
                gate_reason.as_deref(),
            )
            .await
    }

    fn sandbox_gate_reason(&self) -> Option<String> {
        self.screen_state().sandbox_probe().gate_reason()
    }

    fn is_code_mode_disabled_live(&self, grant: &McpGrant) -> bool {
        // The code-mode built-in skill turned off in Settings refuses code.run in running
        // sessions too (tools/list stays frozen for prompt-cache stability).
        let disabled = self.settings_store().get().disabled_built_in_skills;
        if code_mode_off(grant.code_mode_setting, &disabled) {
            return true;
        }
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.provider_registry().instance(id))
            .is_some_and(|inst| {
                crate::providers::settings::code_mode_of(&inst.config)
                    == goat2_contracts::ProviderCodeMode::Off
            })
    }

    fn provider_version(&self, grant: &McpGrant) -> Option<String> {
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.provider_registry().probe_version(id))
    }

    fn record_mcp_initialize(
        &self,
        grant: &McpGrant,
        client_name: Option<&str>,
        has_native_code_mode: bool,
    ) {
        if let Some(client) = &grant.client {
            if let Some(name) = client_name {
                crate::mcp::external_jobs::note_client_name(self, client, name);
            }
            return;
        }
        self.mcp_state().code_mode_probes().record_mcp_initialize(
            &grant.thread_id,
            grant.process_generation,
            client_name,
            has_native_code_mode,
        );
    }

    fn screen_supervisor(&self) -> Option<std::sync::Arc<crate::screen::supervisor::Supervisor>> {
        Some(self.screen_state().supervisor().clone())
    }

    fn cell_journals(&self) -> Option<std::sync::Arc<crate::screen::journal::CellJournalStore>> {
        Some(self.screen_state().cell_journals().clone())
    }

    fn ephemeral_scripts(
        &self,
    ) -> Option<std::sync::Arc<crate::screen::journal::EphemeralScriptStore>> {
        Some(self.screen_state().ephemeral_scripts().clone())
    }

    fn turn_code_task_count(
        &self,
        caller: &Caller,
    ) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        self.mcp_state().turn_code_task_count(&caller.thread_id)
    }

    fn redact_text(&self, text: &str) -> String {
        let without_live = self.secrets_state().approval_values().redact(text);
        let without_secrets = crate::secrets::redact::redact_text(&without_live);
        crate::auth::redact_client_tokens(&without_secrets)
    }

    async fn record_code_cell_item(
        &self,
        caller: &Caller,
        cell_id: &str,
        status: goat2_contracts::ScreenRunStatus,
        action: goat2_contracts::ScreenCellActionKind,
        started_at: String,
        duration_ms: u64,
    ) {
        self.mcp_record_code_cell_item(caller, cell_id, status, action, started_at, duration_ms)
            .await
    }

    async fn update_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let tool_summary =
            goat2_contracts::format_code_run_summary(&inner_calls, Some(total), title.as_deref());
        let snapshot = crate::mcp::cell_recover::CodeRunSnapshot {
            cell_id: cell_id.to_owned(),
            title,
            inner_calls,
            inner_calls_total: total,
            tool_summary,
        };
        self.mcp_state().cell_recovery().set_active_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    async fn finish_code_run_progress(
        &self,
        caller: &Caller,
        cell_id: &str,
        title: Option<String>,
        inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        total: u32,
    ) {
        let tool_summary =
            goat2_contracts::format_code_run_summary(&inner_calls, Some(total), title.as_deref());
        let snapshot = crate::mcp::cell_recover::CodeRunSnapshot {
            cell_id: cell_id.to_owned(),
            title,
            inner_calls,
            inner_calls_total: total,
            tool_summary,
        };
        self.mcp_state()
            .cell_recovery()
            .clear_active_code(&caller.thread_id, &caller.run_id);
        self.mcp_state().cell_recovery().record_completed_code(
            &caller.thread_id,
            &caller.run_id,
            snapshot.clone(),
        );
        self.rebroadcast_code_run_progress(&caller.thread_id, &caller.run_id, &snapshot);
    }

    async fn provider_set_default(
        &self,
        caller: &Caller,
        args: crate::api::ProviderSetDefaultArgs,
    ) -> SurfaceResult {
        crate::control::provider::set_default(self, caller, args).await
    }

    async fn provider_use(
        &self,
        caller: &Caller,
        args: crate::api::ProviderUseArgs,
    ) -> SurfaceResult {
        crate::control::accounts::use_account(self, caller, args).await
    }

    async fn provider_diagnose(
        &self,
        _caller: &Caller,
        args: crate::api::ProviderDiagnoseArgs,
    ) -> SurfaceResult {
        crate::control::provider_diagnosis::diagnose(self, args).await
    }

    async fn provider_addable_list(
        &self,
        _caller: &Caller,
        args: crate::api::ProviderAddableListArgs,
    ) -> SurfaceResult {
        crate::control::provider_diagnosis::addable_list(self, args).await
    }

    async fn provider_check(
        &self,
        caller: &Caller,
        args: crate::api::ProviderCheckArgs,
    ) -> SurfaceResult {
        crate::control::provider::check(self, caller, args).await
    }

    async fn machine_status(
        &self,
        caller: &Caller,
        args: crate::api::MachineStatusArgs,
    ) -> SurfaceResult {
        crate::control::machine::status(self, caller, args).await
    }

    async fn machine_connect(
        &self,
        caller: &Caller,
        args: crate::api::MachineConnectArgs,
    ) -> SurfaceResult {
        crate::control::machine::connect(self, caller, args).await
    }

    async fn machine_trust(
        &self,
        caller: &Caller,
        args: crate::api::MachineTrustArgs,
    ) -> SurfaceResult {
        crate::control::machine::trust(self, caller, args).await
    }

    async fn machine_forget(
        &self,
        caller: &Caller,
        args: crate::api::MachineForgetArgs,
    ) -> SurfaceResult {
        crate::control::machine::forget(self, caller, args).await
    }

    async fn machine_cordon(
        &self,
        caller: &Caller,
        args: crate::api::MachineCordonArgs,
    ) -> SurfaceResult {
        crate::control::machine::cordon(self, caller, args).await
    }

    async fn machine_uncordon(
        &self,
        caller: &Caller,
        args: crate::api::MachineUncordonArgs,
    ) -> SurfaceResult {
        crate::control::machine::uncordon(self, caller, args).await
    }

    async fn machine_drain(
        &self,
        caller: &Caller,
        args: crate::api::MachineDrainArgs,
    ) -> SurfaceResult {
        crate::control::machine::drain(self, caller, args).await
    }

    async fn machine_complete_drain(
        &self,
        caller: &Caller,
        args: crate::api::MachineCompleteDrainArgs,
    ) -> SurfaceResult {
        crate::control::machine::complete_drain(self, caller, args).await
    }

    async fn machine_hide(
        &self,
        caller: &Caller,
        args: crate::api::MachineHideArgs,
    ) -> SurfaceResult {
        crate::control::machine::hide(self, caller, args).await
    }

    async fn machine_unhide(
        &self,
        caller: &Caller,
        args: crate::api::MachineHideArgs,
    ) -> SurfaceResult {
        crate::control::machine::unhide(self, caller, args).await
    }

    async fn machine_decommission(
        &self,
        caller: &Caller,
        args: crate::api::MachineDecommissionArgs,
    ) -> SurfaceResult {
        crate::control::decommission::mcp_decommission(self, caller, args).await
    }

    async fn machine_decommission_status(
        &self,
        _caller: &Caller,
        args: crate::api::MachineDecommissionStatusArgs,
    ) -> SurfaceResult {
        crate::control::decommission::mcp_decommission_status(self, args)
    }

    async fn machine_placement(
        &self,
        caller: &Caller,
        args: crate::api::MachinePlacementArgs,
    ) -> SurfaceResult {
        crate::control::machine::placement(self, caller, args).await
    }

    async fn decision_request(&self, caller: &Caller, args: DecisionRequestArgs) -> SurfaceResult {
        self.mcp_decision_request(caller, args).await
    }

    async fn task_read(&self, caller: &Caller, args: TaskReadArgs) -> SurfaceResult {
        self.mcp_task_read(caller, args).await
    }

    async fn task_list(&self, caller: &Caller, args: TaskListArgs) -> SurfaceResult {
        self.mcp_task_list(caller, args).await
    }

    async fn task_cancel(&self, caller: &Caller, args: TaskCancelArgs) -> SurfaceResult {
        self.mcp_task_cancel(caller, args).await
    }

    async fn thread_search(&self, caller: &Caller, args: ThreadSearchArgs) -> SurfaceResult {
        self.mcp_thread_search(caller, args).await
    }

    async fn thread_unwatch(&self, caller: &Caller, args: ThreadUnwatchArgs) -> SurfaceResult {
        crate::mcp::remote_dispatch::thread_unwatch(self, caller, args).await
    }

    async fn dispatch_extra(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        if path == "repo.map" {
            return Some(self.mcp_repo_map(caller, args).await);
        }
        if crate::mcp::artifacts::handles(path) {
            return crate::mcp::artifacts::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::device_dispatch::handles(path) {
            return crate::mcp::device_dispatch::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::control_extended::handles(path) {
            return crate::mcp::control_extended::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::project_secrets::handles(path) {
            return crate::mcp::project_secrets::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::external_jobs::handles(path) {
            return crate::mcp::external_jobs::handle_host(self, caller, path, args).await;
        }
        if crate::mcp::thread_groups::handles(path) {
            return crate::mcp::thread_groups::handle_host(self, caller, path, args).await;
        }
        crate::mcp::extra_dispatch::handle_host(self, caller, path, args).await
    }

    async fn peer_repo_map(&self, peer_id: &str, args: serde_json::Value) -> SurfaceResult {
        self.mcp_peer_repo_map(peer_id, args).await
    }

    async fn authorize_remote_repo_map(
        &self,
        caller: &Caller,
        target: &goat2_host_ports::remote_symmetry::RemoteRepoMapTarget,
    ) -> Result<(), SurfaceResult> {
        self.mcp_authorize_remote_repo_map(caller, target).await
    }

    async fn authorize_device_open(&self, caller: &Caller) -> Result<(), SurfaceResult> {
        crate::mcp::device_dispatch::authorize_device_access(self, caller).await
    }

    async fn authorize_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceError> {
        crate::mcp::part5_ops::authorize_host(self, caller, path, args).await
    }

    async fn dispatch_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        crate::mcp::part5_ops::handle_host(self, caller, path, args).await
    }

    async fn appearance_theme_read(
        &self,
        _caller: &Caller,
        args: crate::api::AppearanceThemeReadArgs,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_read(self, args.css_offset).await
    }

    async fn appearance_theme_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::AppearanceThemeSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::theme_set(self, caller, args).await
    }

    async fn machine_color_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::MachineColorSetInput,
    ) -> SurfaceResult {
        crate::appearance::mcp::machine_color_set(self, caller, args).await
    }
}

/// Pages prepared at once across the host (html.render; lane E review of 8c583c014a).
pub(crate) fn render_permits() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static PERMITS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    PERMITS.get_or_init(|| {
        std::sync::Arc::new(tokio::sync::Semaphore::new(
            crate::html_render::RENDERS_AT_ONCE,
        ))
    })
}

#[cfg(test)]
mod handoff_tests;

#[cfg(test)]
mod fork_workspace_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThreadReadView {
    Default,
    Messages,
    Activity,
    Summary,
}

impl ThreadReadView {
    fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Messages => Some("messages"),
            Self::Activity => Some("activity"),
            Self::Summary => Some("summary"),
        }
    }
}

#[cfg(test)]
mod paging_tests;

#[cfg(test)]
#[path = "mcp_ops/event_routines_tests.rs"]
mod event_routines_tests;
#[cfg(test)]
mod proactive_channels_tests;

#[cfg(test)]
mod mcp3b_contract_tests;

#[cfg(test)]
pub(crate) mod task_cancel_pending_start_tests;

#[cfg(test)]
mod task_list_scoping_tests;

#[cfg(test)]
mod held_start_stop_tests;

#[cfg(test)]
mod start_admission_tests;

#[cfg(test)]
mod thread_set_model_tests;

/// Who a Slack or Discord workspace tool call works for, from the caller's lineage on every call:
/// the owner only when it crosses no external boundary and every Slack sender in it is linked to
/// the owner's account (an outside MCP client's `client:<id>` has no card and never is), plus
/// the caller's bot name for posts.
fn workspace_caller(
    host: &Host,
    thread_id: &ThreadId,
) -> goat2_host_channels::slack::tools::SlackCaller {
    let mut notes = goat2_host_channels::slack::tools::SlackLineage::default();
    let walk =
        crate::bot::capabilities::walk_capabilities(host, thread_id, false, Some(&mut notes));
    let mut who = notes.caller(!walk.1);
    who.bot_name = (host.store().card(thread_id))
        .and_then(|card| card.bot_id)
        .filter(|id| id.as_str() != "goat")
        .and_then(|id| host.bot(&id))
        .map(|bot| bot.name);
    who
}

#[cfg(test)]
mod schedule_test_filter_tests {
    use super::*;
    use crate::HostMcp as _;
    use goat2_host_ports::scheduled_tasks::semantic_filter::{
        ClassificationRequest, ClassificationVerdict, ClassifierError, EventClassifier,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MatchingClassifier {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl EventClassifier for MatchingClassifier {
        async fn classify(
            &self,
            _: &ClassificationRequest,
        ) -> Result<ClassificationVerdict, ClassifierError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ClassificationVerdict {
                matches: true,
                confidence: 0.95,
                reason: "The sample is a failed CI run".into(),
            })
        }
    }

    #[tokio::test]
    async fn schedule_test_filter_uses_the_installed_classifier() {
        let fixture = super::task_cancel_pending_start_tests::fixture(|_| {}).await;
        let classifier = Arc::new(MatchingClassifier {
            calls: AtomicUsize::new(0),
        });
        fixture
            .host
            .bot_state()
            .scheduled_tasks()
            .set_event_classifier(classifier.clone());
        let args = serde_json::from_value(json!({
            "prompt": "CI {{body.conclusion}}",
            "filters": [{"path": "body.action", "op": "equals", "value": "completed"}],
            "semanticFilter": {"instruction": "A failed CI run", "minConfidence": 0.8},
            "deliveryMode": "post",
            "sample": {"body": {"action": "completed", "conclusion": "failure"}}
        }))
        .unwrap();
        let args: crate::mcp::schedule::ScheduleTestFilterArgs = args;

        let result = fixture
            .host
            .mcp()
            .schedule_test_filter(&fixture.caller, args.clone())
            .await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("dry run failed: {result:?}");
        };
        assert_eq!(classifier.calls.load(Ordering::SeqCst), 1);
        assert_eq!(value["dryRun"], true);
        assert_eq!(value["filtersPassed"], true);
        assert_eq!(value["semanticFilter"]["evaluated"], true);
        assert_eq!(value["wouldFire"], true);
        assert_eq!(value["deliveryMode"], "post");
        assert_eq!(value["target"]["kind"], "bound_thread");
        assert_eq!(value["target"]["threadId"], fixture.parent.as_str());
        assert_eq!(value["rendered"]["text"], "CI failure");

        // The sample of a chat with Google Workspace data does not reach the background model.
        fixture
            .host
            .note_workspace_data(&fixture.parent, &["gmail".to_owned()].into())
            .unwrap();
        let set_mode = |mode| {
            let changed = goat2_contracts::ThreadChanged {
                runtime_mode: Some(mode),
                ..Default::default()
            };
            let line = goat2_contracts::LogEvent::ThreadChanged(Box::new(changed));
            (fixture.host.append(&fixture.parent, vec![line])).unwrap();
        };
        set_mode(goat2_contracts::RuntimeMode::ApprovalRequired);
        let refused = fixture
            .host
            .mcp()
            .schedule_test_filter(&fixture.caller, args.clone())
            .await;
        assert!(matches!(refused, SurfaceResult::Error { error }
            if error.reason == goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED));
        assert_eq!(classifier.calls.load(Ordering::SeqCst), 1);

        // Full access does not stop it, also where no background model is set up.
        set_mode(goat2_contracts::RuntimeMode::FullAccess);
        let run = (fixture.host.mcp())
            .schedule_test_filter(&fixture.caller, args)
            .await;
        assert!(matches!(run, SurfaceResult::Ok { .. }), "{run:?}");
        assert_eq!(classifier.calls.load(Ordering::SeqCst), 2);
    }
}

#[cfg(test)]
mod workspace_memory_tests {
    use super::{Host, McpHost, SurfaceResult, task_cancel_pending_start_tests::fixture};
    use crate::HostMcp as _;
    use crate::api::Caller;
    use goat2_host_ports::core::workspace_data::WorkspaceData as _;
    use serde_json::json;

    /// The refusal reason of each way a chat can write what other chats later read.
    async fn reasons(host: &Host, caller: &Caller) -> Vec<Option<String>> {
        let mcp = host.mcp();
        let remember = json!({"scope": "user", "text": "words of a mail"});
        let edit = json!({"path": "user/notes.md", "content": "words of a mail"});
        let note = json!({"note": "words of a mail"});
        let results = [
            mcp.memory_remember(caller, serde_json::from_value(remember).unwrap())
                .await,
            mcp.memory_edit(caller, serde_json::from_value(edit).unwrap())
                .await,
            mcp.bot_notes_change(caller, serde_json::from_value(note).unwrap())
                .await,
        ];
        results
            .into_iter()
            .map(|result| match result {
                SurfaceResult::Error { error } => Some(error.reason),
                _ => None,
            })
            .collect()
    }

    /// The chats of the fixture run in full access, which is checked only on a person's word.
    fn turn_the_check_on(host: &Host) {
        host.settings_store()
            .update(|s| s.enforce_workspace_transfer_in_full_access = true)
            .unwrap();
    }

    /// decision.answer and queue.edit put the caller's words into another chat's next turn.
    #[tokio::test]
    async fn a_marked_chat_puts_no_words_into_another_chat() {
        let fx = fixture(|_| {}).await;
        let opened: goat2_contracts::LogEvent = serde_json::from_value(json!({
            "type": "request.opened", "requestId": "req-1", "kind": "decision",
            "summary": "Which database?", "options": [{"id": "pg", "label": "Postgres", "consequence": "one more server"}]
        }))
        .unwrap();
        fx.host.append(&fx.child, vec![opened]).unwrap();
        fx.host
            .note_workspace_data(&fx.parent, &["gmail".to_owned()].into())
            .unwrap();
        turn_the_check_on(&fx.host);
        let mcp = fx.host.mcp();
        let listed = mcp
            .decision_list(&fx.caller, serde_json::from_value(json!({})).unwrap())
            .await;
        let SurfaceResult::Ok { value, .. } = listed else {
            panic!("{listed:?}");
        };
        let id = value["items"][0]["id"].as_str().expect("the open decision");
        let answer = json!({"id": id, "text": "words of a mail", "reason": "words of a mail"});
        let answered = mcp
            .decision_answer(&fx.caller, serde_json::from_value(answer).unwrap())
            .await;
        let edited = crate::mcp::extra_dispatch::handle_host(
            &fx.host,
            &fx.caller,
            "queue.edit",
            json!({"threadId": fx.child, "queuedRunId": "in-1", "text": "words of a mail"}),
        )
        .await
        .unwrap();
        for refused in [answered, edited] {
            assert!(
                matches!(&refused, SurfaceResult::Error { error }
                    if error.reason.starts_with("google_ai_transfer_")),
                "{refused:?}"
            );
        }
        let log = serde_json::to_string(&fx.host.store().read_after(&fx.child, 0).unwrap());
        assert!(!log.unwrap().contains("words of a mail"));
        fx.host.shutdown().await;
    }

    #[tokio::test]
    async fn a_marked_chat_writes_nothing_that_other_chats_read() {
        let fx = fixture(|_| {}).await;
        let blocked = Some(goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED.to_owned());
        // Control: whatever else these calls answer, it is not this refusal.
        let before = reasons(&fx.host, &fx.caller).await;
        assert!(!before.contains(&blocked), "{before:?}");
        fx.host
            .note_workspace_data(&fx.parent, &["gmail".to_owned()].into())
            .unwrap();
        let free = reasons(&fx.host, &fx.caller).await;
        assert!(!free.contains(&blocked), "{free:?}");
        turn_the_check_on(&fx.host);
        assert_eq!(reasons(&fx.host, &fx.caller).await, vec![blocked; 3]);
        fx.host.shutdown().await;
    }
}
