//! Command routing: boxed futures, remote and phone forwarding, read commands and the handle entry
//! points.

use super::*;

#[inline(never)]
pub(super) fn box_slack_channel_command<'a>(
    host: &'a Host,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(async move {
        let protected = bot_writes::protected(host, &frame)?;
        bot_writes::run(host, protected, slack_channel_command(host, frame)).await
    })
}

#[inline(never)]
pub(super) fn box_bot_channel_command<'a>(
    host: &'a Host,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(async move {
        let protected = bot_writes::protected(host, &frame)?;
        let action =
            goat2_host_mesh::caller_authority::channel_operation(bot_channel_command(host, frame));
        bot_writes::run(host, protected, action).await
    })
}

#[inline(never)]
pub(super) fn box_managed_secret_command<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(async move {
        let person = secrets::NotFromRun::check(caller_run.as_ref())?;
        if let Command::SecretProviders {
            machine: None,
            request,
            ..
        } = frame
        {
            let users = crate::projects::secret_providers::Users {
                projects: host.inner.forge.projects().as_deref().ok(),
                settings: &host.settings_store().get(),
                reader: &**host.secret_reader(),
            };
            let accounts = host.inner.secrets.provider_accounts();
            return crate::projects::secret_providers::answer(accounts, users, request).await;
        }
        handle_managed_secret_command(host, person, frame).await
    })
}

/// Defense in depth: a settings/provider command targeting another machine must be routed via
/// `remote_settings_rpc` (never silently applied to the local host). Kept out of
/// [handle_merge_back_inner] so it does not add a `CommandReply` slot to its debug stack frame.
#[inline(never)]
pub(super) fn reject_unrouted_remote_settings(
    host: &Host,
    frame: &Command,
) -> Option<CommandError> {
    if let Some(machine) = goat2_host_peer::remote_settings::settings_machine(frame)
        .or_else(|| goat2_host_peer::remote_settings::provider_flow_machine(frame))
        && crate::api::WsHost::this_machine(host)
            .is_none_or(|local| local.node_id != machine.node_id)
    {
        return Some(command_error(
            Reason::InvalidRequest,
            "remote settings commands must be forwarded to the target machine",
        ));
    }
    None
}

#[inline(never)]
pub(super) fn box_handle_merge_back_inner<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    if let Some(err) = reject_unrouted_remote_settings(host, &frame) {
        return Box::pin(std::future::ready(Err(err)));
    }
    let mut frame = frame;
    if let Some(routed) = route_remote_projects(host, &mut frame) {
        return routed;
    }
    // Artifact commands use the store ledger, not command receipts.
    if matches!(
        frame,
        Command::ArtifactList { .. }
            | Command::ArtifactGet { .. }
            | Command::ArtifactQuery { .. }
            | Command::ArtifactFacets { .. }
            | Command::ArtifactPreviews { .. }
            | Command::ArtifactSetArchived { .. }
            | Command::ArtifactSetPurpose { .. }
            | Command::ArtifactMarkOpened { .. }
            | Command::ArtifactShare { .. }
            | Command::ArtifactReadText { .. }
            | Command::ArtifactCreate { .. }
            | Command::ArtifactPromote { .. }
            | Command::ArtifactRestore { .. }
            | Command::ArtifactDelete { .. }
            | Command::ArtifactRename { .. }
            | Command::ArtifactUpdate { .. }
            | Command::ArtifactSetStarred { .. }
            | Command::ArtifactSaveToWorkspace { .. }
            | Command::ArtifactSetPinned { .. }
    ) {
        return Box::pin(async move {
            if caller_run.is_some() {
                return Err(command_error(
                    Reason::NotAllowed,
                    "artifact commands require a UI connection",
                ));
            }
            if is_remote_control(host, &frame) {
                return forward_thread_command(host, frame, false).await;
            }
            crate::core::commands::artifact_ui::ui_command(host, frame).await
        });
    }
    // GOAT Artifacts P1-C: a render open belongs to the UI connection that sent it (its bridge
    // handle ends with that connection), never deduplicated: every open is a new frame generation.
    if matches!(frame, Command::ArtifactRenderOpen { .. }) {
        let conn = conn_alive.map(|alive| (conn_id, alive));
        return Box::pin(async move {
            if caller_run.is_some() {
                return Err(command_error(
                    Reason::NotAllowed,
                    "a run cannot open an artifact frame",
                ));
            }
            host.artifact_render_open(conn, frame).await
        });
    }
    if matches!(
        frame,
        Command::MergeBack { .. }
            | Command::MemoryTurnReceipt { .. }
            | Command::HandoffTakeOver { .. }
            | Command::StopComputerUse { .. }
            | Command::ResumeComputerUse { .. }
            // ui_thread_control.branch/1: before this host's reply cache; the owner keeps the receipt.
            | Command::RewindBranch { .. }
            | Command::SwitchBranch { .. }
    ) && goat2_host_peer::thread_commands::thread_command_machine(&frame).is_some()
    {
        return Box::pin(route_merge_receipts(
            host,
            frame,
            caller_run,
            conn_id,
            conn_alive,
            restrict_workspace,
        ));
    }
    // Workspace operations belong to the target host, including their read reservations,
    // idempotency receipts and phone authorization. Never consult a colliding local thread.
    if caller_run.is_none()
        && matches!(
            frame,
            Command::GetThreadWorkspaceStatus { .. }
                | Command::RestoreThreadWorkspace { .. }
                | Command::ChangeThreadWorkspace { .. }
                | Command::HandoffWorktree { .. }
                | Command::RemoveWorktree { .. }
        )
        && is_remote_control(host, &frame)
    {
        return Box::pin(forward_thread_command(host, frame, restrict_workspace));
    }
    // The thread's machine moves it and keeps the move's own record: never a cached reply, and
    // never under the command lock (it waits on another machine). A finished-thread delete checks each
    // thread itself, and a repeated request answers the same without a cached reply.
    if matches!(
        frame,
        Command::OffloadThread { .. } | Command::DeleteFinishedThreads { .. }
    ) {
        if caller_run.is_none() && is_remote_control(host, &frame) {
            return Box::pin(forward_thread_command(host, frame, restrict_workspace));
        }
        return Box::pin(async move {
            match host.mcp_tools() {
                Ok(tools) if caller_run.is_none() => tools.person_thread_command(frame).await,
                _ => Err(command_error(
                    Reason::NotAllowed,
                    "only a person can do this",
                )),
            }
        });
    }
    // An approval lets repository code run on the thread's machine: that machine checks the
    // sender's trust and keeps the receipt (peer-scoped), so a replay is never answered from this
    // host's cache after the owner narrowed its trust (ui_thread_control.worktree_scripts/1).
    // Remote clear_session follows the same rule so a secondary never caches or replays a Hub
    // bot session clear after phone/Hub authority changes.
    if caller_run.is_none()
        && matches!(
            frame,
            Command::ApproveWorktreeScript { .. } | Command::ClearSession { .. }
        )
        && is_remote_control(host, &frame)
    {
        return Box::pin(forward_thread_command(host, frame, false));
    }
    Box::pin(handle_merge_back_inner(
        host,
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
    ))
}

#[inline(never)]
pub(super) async fn route_merge_receipts(
    host: &Host,
    mut frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> CommandReply {
    let machine = goat2_host_peer::thread_commands::thread_command_machine(&frame)
        .expect("machine checked before routing")
        .0
        .clone();
    if crate::mcp::remote_dispatch::local_device_id(host)
        .await
        .as_deref()
        == Some(machine.node_id.as_str())
    {
        goat2_host_peer::thread_commands::clear_thread_command_machine(&mut frame);
        return box_handle_merge_back_inner(
            host,
            frame,
            caller_run,
            conn_id,
            conn_alive,
            restrict_workspace,
        )
        .await;
    }
    if caller_run.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "a run cannot control a thread on another machine",
        ));
    }
    Box::pin(forward_thread_command(host, frame, false)).await
}

#[inline(never)]
pub(super) fn box_handle_read_command<'a>(
    host: &'a Host,
    key: String,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(handle_read_command(host, key, frame))
}

#[inline(never)]
pub(super) fn box_execute<'a>(
    host: &'a Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&'a Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    Box::pin(execute(
        host,
        frame,
        arrived,
        conn_id,
        conn_alive,
        restrict_workspace,
    ))
}

#[inline(never)]
pub(super) fn box_remote_control_command<'a>(
    host: &'a Host,
    frame: Command,
    from_phone: bool,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<crate::api::CommandValue, Refused>> + Send + 'a>,
> {
    Box::pin(remote_control_command(host, frame, from_phone))
}

#[inline(never)]
pub(super) fn box_execute_send_for<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: CallerRun,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    Box::pin(execute_send_for(host, frame, caller_run))
}

#[inline(never)]
pub(super) fn box_refresh_command<'a>(
    host: &'a Host,
    frame: Command,
    key: String,
    arrived: tokio::time::Instant,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(refresh_command(host, frame, key, arrived))
}

#[inline(never)]
pub(super) fn box_remote_side_chat_fork<'a>(
    host: &'a Host,
    frame: Command,
    from_run: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<CommandReply, Command>> + Send + 'a>>
{
    Box::pin(remote_side_chat_fork(host, frame, from_run))
}

#[inline(never)]
pub(super) fn box_remote_secret_answer<'a>(
    host: &'a Host,
    frame: Command,
    from_run: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(remote_secret_answer(host, frame, from_run))
}

#[inline(never)]
pub(super) fn box_answer_secret_request<'a>(
    host: &'a Host,
    person: secrets::NotFromRun,
    thread_id: ThreadId,
    request_id: goat2_contracts::RequestId,
    answer: goat2_contracts::SecretRequestAnswer,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(answer_secret_request(
        host, person, thread_id, request_id, answer,
    ))
}

#[inline(never)]
pub(super) fn box_forge_execute_read<'a>(
    host: &'a Host,
    request: crate::forge::ws::ForgeReadRequest,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(crate::forge::ws::execute_read(
        host,
        host.inner.forge.host(),
        request,
    ))
}

#[inline(never)]
pub(super) fn box_ui_asset_url<'a>(
    host: &'a Host,
    machine: &'a goat2_contracts::MachineRef,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(crate::mcp::remote_dispatch::ui_asset_url(
        host, machine, frame,
    ))
}

#[inline(never)]
pub(super) fn box_local_machine_start<'a>(
    host: &'a Host,
    frame: &'a mut Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(local_machine_start(host, frame))
}

#[inline(never)]
pub(super) fn spawn_memory_command_task(
    owned_host: Host,
    key: String,
    args: Value,
    frame: Command,
    command_label: &'static str,
    fresh_read: bool,
    answered: tokio::sync::watch::Sender<Option<CommandReply>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut finish = FinishInFlight {
            host: &owned_host,
            key: &key,
            answered: Some(answered),
            persist_unknown_on_drop: false,
            unknown_on_drop: true,
        };
        #[cfg(any(test, feature = "test-support"))]
        pause_test_memory(&key).await;
        let protected = bot_writes::memory(&owned_host, &frame);
        let executed = bot_writes::run(
            &owned_host,
            protected,
            Box::pin(execute_11(&owned_host, frame)),
        )
        .await;
        let _guard = owned_host.inner.command_lock.lock(command_label).await;
        let reply = remember(&owned_host, key.clone(), args, executed, false, fresh_read);
        finish.answer(reply);
    })
}

#[inline(never)]
pub(super) fn build_change_or_send_task(
    task_host: Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    arrived: tokio::time::Instant,
    conn_id: u64,
    task_conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send>> {
    Box::pin(async move {
        match caller_run {
            Some(caller) if matches!(frame, Command::SendInput { .. }) => {
                box_execute_send_for(&task_host, frame, caller).await
            }
            _ => {
                box_execute(
                    &task_host,
                    frame,
                    arrived,
                    conn_id,
                    task_conn_alive.as_ref(),
                    restrict_workspace,
                )
                .await
            }
        }
    })
}

#[inline(never)]
pub(super) fn spawn_change_or_send_task(
    owned_host: Host,
    task_key: String,
    args: Value,
    command_label: &'static str,
    change_fence: Option<tokio::sync::OwnedMutexGuard<()>>,
    answered: tokio::sync::watch::Sender<Option<CommandReply>>,
    task: std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send>>,
) -> tokio::task::JoinHandle<()> {
    // The detached command still acts for the caller after waiting for admission.
    goat2_host_mesh::caller_authority::spawn(async move {
        let _change_fence = change_fence;
        let mut finish = FinishInFlight {
            host: &owned_host,
            key: &task_key,
            answered: Some(answered),
            persist_unknown_on_drop: false,
            unknown_on_drop: true,
        };
        let executed = task.await;
        let _guard = owned_host.inner.command_lock.lock(command_label).await;
        let reply = remember(&owned_host, task_key.clone(), args, executed, false, false);
        finish.answer(reply);
    })
}

pub(super) fn is_managed_secret_command(frame: &Command) -> bool {
    matches!(
        frame,
        Command::ListSecrets { .. }
            | Command::CreateSecret { .. }
            | Command::RotateSecret { .. }
            | Command::RevokeSecret { .. }
            | Command::SecretProviders { .. }
    )
}

pub(super) fn is_reserved_read_command(frame: &Command) -> bool {
    matches!(
        frame,
        Command::ListWorktrees { .. }
            | Command::ListDeleteReceipts { .. }
            | Command::ListCodexThreads { .. }
            | Command::GetMachineNewThreadOptions { .. }
            | Command::ListComputerUseApps { .. }
            | Command::ListDesktopApps { .. }
            | Command::NativeAppIconUrl { .. }
            | Command::SurfaceIconUrl { .. }
            | Command::GetThreadWorkspaceStatus { .. }
    ) || (matches!(frame, Command::ComputerUsePermissions { .. }) && crate::cua::status::serves())
        // Settings > Devices reads rerun on a repeat; its setup changes are keyed writes (a late
        // repeat replays the first answer and never undoes a later change).
        || matches!(frame, Command::DeviceSettings { request, .. } if !request.changes_setup())
        || matches!(frame, Command::CloudAgent { request, .. } if !request.is_write())
        || frame.is_project_server_read()
        // Settings > Bots & Channels for another machine: this machine's bots.
        || matches!(frame, Command::ListBots { .. })
}

#[inline(never)]
pub fn handle<'a>(
    host: &'a Host,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    handle_for_connection(host, 0, None, frame, false)
}

/// Apply phone workspace authorization on the owner before looking up command receipts.
pub(crate) async fn handle_remote_phone_workspace(host: &Host, frame: Command) -> CommandReply {
    authorize_phone_workspace_change(host, &frame).await?;
    handle_for_connection(host, 0, None, frame, true).await
}

#[inline(never)]
pub(crate) fn handle_for_connection<'a>(
    host: &'a Host,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    frame: Command,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(async move {
        let _busy = host.inner.stall.busy(); // SB-06: the stall ticker runs while commands do
        // P4-B: commands wait for restart recovery (dedupe table, bots); a failed one refuses them.
        let ready = host.inner.sched.startup.wait_operational().await;
        ready.map_err(|why| command_error(Reason::NotAvailable, why))?;
        if matches!(
            frame,
            Command::SlackChannel { .. } | Command::ProactiveAction { .. }
        ) {
            return box_slack_channel_command(host, frame).await;
        }
        if matches!(frame, Command::BotChannel { .. }) {
            return box_bot_channel_command(host, frame).await;
        }
        if is_managed_secret_command(&frame) {
            return box_managed_secret_command(host, frame, None).await;
        }
        box_handle_merge_back_inner(host, frame, None, conn_id, conn_alive, restrict_workspace)
            .await
    })
}

pub fn bot_channels_disabled_error() -> CommandError {
    CommandError {
        code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
        reason: "bot_channels_disabled".to_owned(),
        message: "Multi-platform bot channels are disabled on this host.".to_owned(),
        retryable: false,
        details: None,
    }
}

/// Unified `bot_channel` command (Slack, Discord, Telegram): bypasses dedupe/command-log and
/// enforces the server-side `bot_channels_enabled()` admission gate.
pub(super) async fn bot_channel_command(host: &Host, frame: Command) -> CommandReply {
    if let Some(err) = reject_unrouted_remote_settings(host, &frame) {
        return Err(err);
    }
    match frame {
        Command::BotChannel {
            client_request_id,
            request,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            if !host.bot_channels_enabled() {
                return Err(bot_channels_disabled_error());
            }
            host.handle_bot_channel_command(request).await
        }
        _ => Err(command_error(Reason::Internal, "not a bot_channel command")),
    }
}

/// `slack_channel` (S4a): Slack settings and the Socket Mode bridge. Its `configure` op carries
/// write-only tokens, so it never enters the dedupe cache or the command log; every op is safe to
/// repeat (settings are written whole, the bridge restart is idempotent).
pub(super) async fn slack_channel_command(host: &Host, frame: Command) -> CommandReply {
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    match frame {
        Command::SlackChannel { request, .. } => {
            crate::channels::slack_runtime::handle_command(host, request).await
        }
        Command::ProactiveAction { action, .. } => {
            host.bot_runtime().proactive_action(host, *action).await
        }
        _ => Err(command_error(
            Reason::Internal,
            "not a slack_channel command",
        )),
    }
}

#[inline(never)]
pub fn handle_merge_back_for<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    // The command future is large (every command's state machine plus CommandValue); boxing it keeps
    // it off the caller's stack, so a caller's own future stays small (C5-36: merge_back tests had
    // reached the 2 MiB test-thread stack on Linux debug builds).
    if matches!(
        frame,
        Command::SlackChannel { .. } | Command::ProactiveAction { .. }
    ) {
        return box_slack_channel_command(host, frame);
    }
    if matches!(frame, Command::BotChannel { .. }) {
        return box_bot_channel_command(host, frame);
    }
    if is_managed_secret_command(&frame) {
        return box_managed_secret_command(host, frame, caller_run);
    }
    box_handle_merge_back_inner(host, frame, caller_run, 0, None, false)
}

pub(super) async fn handle_read_command(host: &Host, key: String, frame: Command) -> CommandReply {
    if let Command::GetMachineNewThreadOptions { machine, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return crate::mcp::remote_dispatch::ui_new_thread_options(host, machine)
            .await
            .map(|options| CommandValue {
                machine_new_thread_options: Some(Box::new(options)),
                ..CommandValue::default()
            })
            .map_err(|refusal| refusal.error);
    }
    if let Command::ListWorktrees { repo, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let repo = repo.as_ref().map(|r| std::path::PathBuf::from(r.as_str()));
        return match crate::worktree::inventory::host_list_worktrees(host, repo.as_deref()).await {
            Ok(inventory) => Ok(CommandValue {
                worktree_inventory: Some(Box::new(inventory)),
                ..CommandValue::default()
            }),
            Err(crate::worktree::inventory::InventoryError::InvalidRequest(message)) => {
                Err(command_error(Reason::InvalidRequest, message))
            }
            Err(crate::worktree::inventory::InventoryError::Unavailable(message)) => {
                Err(command_error(Reason::NotAvailable, message))
            }
        };
    }
    if let Command::ListComputerUseApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_computer_use_apps(host, thread_id.clone())).await;
    }
    if let Command::ListDesktopApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_desktop_apps(host, thread_id.clone())).await;
    }
    if let Command::NativeAppIconUrl { app, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(native_app_icon_url(host, app.clone())).await;
    }
    if let Command::SurfaceIconUrl { icon_hash, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(surface_icon_url(host, icon_hash.clone())).await;
    }
    if let Command::GetThreadWorkspaceStatus { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let status = crate::worktree::restore::get_thread_workspace_status(host, thread_id).await;
        return Ok(CommandValue {
            thread_workspace_status: Some(Box::new(status)),
            ..CommandValue::default()
        });
    }
    if matches!(frame, Command::ListDeleteReceipts { .. }) {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let receipts = host
            .list_active_delete_receipts()
            .await
            .map_err(|refusal| command_error(refusal.code, refusal.message))?;
        return Ok(CommandValue {
            delete_receipts: Some(Box::new(
                receipts.into_iter().map(|r| r.to_wire()).collect(),
            )),
            ..CommandValue::default()
        });
    }
    if let Command::ListCodexThreads {
        archived, before, ..
    } = &frame
    {
        use goat2_host_ports::core::codex_import::Step;
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let (archived, before) = (*archived, before.clone());
        let listed = super::execute_11_13::codex_import(host, Step::List { archived, before });
        return Box::pin(listed).await.map_err(|refused| refused.error);
    }
    if frame.is_project_server() {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(host.project_servers().command(frame)).await;
    }
    if matches!(frame, Command::ListBots { .. }) {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Ok(super::execute_2_3::list_bots_value(host));
    }
    if let Command::CloudAgent { request, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(super::cloud_agent::run(host, request)).await;
    }
    if let Command::DeviceSettings { request, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let value = super::device_settings::run(host, request).await?;
        return Ok(CommandValue {
            device_settings: Some(Box::new(value)),
            ..CommandValue::default()
        });
    }
    if matches!(frame, Command::ComputerUsePermissions { .. }) && crate::cua::status::serves() {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let perms = host.read_computer_use_permissions().await;
        return Ok(CommandValue {
            computer_use_permissions: Some(Box::new(perms)),
            ..CommandValue::default()
        });
    }
    Err(command_error(Reason::InvalidRequest, "not a read command"))
}

/// A start naming this machine's own device id is a local start (kept out of
/// [handle_merge_back_inner]'s frame: its tests run close to the debug stack limit).
pub(super) async fn local_machine_start(host: &Host, frame: &mut Command) {
    let local = crate::mcp::remote_dispatch::local_device_id(host).await;
    if let Command::StartThread { machine, .. } = frame
        && machine.as_ref().map(|m| m.node_id.as_str()) == local.as_deref()
        && local.is_some()
    {
        *machine = None;
    }
}

/// A remote start in flight answers repeats with an unknown outcome until it settles.
#[inline(never)]
pub(super) fn reserve_remote_start(host: &Host, key: &str, args: &serde_json::Value) {
    host.inner.dedupe.lock().expect("dedupe").insert_if_absent(
        key.to_owned(),
        DedupeEntry {
            args: Some(args.clone()),
            rebuilt: None,
            reply: Err(command_error(
                Reason::UnknownOutcome,
                "remote launch is in progress",
            )),
            rerun: true,
        },
    );
}

/// A person's send, stop, answer, read mark, delete or archive naming another mesh machine (kept out of
/// [handle_merge_back_inner]'s frame: its tests run close to the debug stack limit).
#[inline(never)]
pub(super) fn is_remote_control(host: &Host, frame: &Command) -> bool {
    goat2_host_peer::thread_commands::thread_command_machine(frame).is_some_and(|(machine, _)| {
        crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_some()
    })
}

/// Forwards a person's command to the machine it names (see [is_remote_control]).
pub(super) async fn forward_thread_command(
    host: &Host,
    frame: Command,
    from_phone: bool,
) -> CommandReply {
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    remote_control_command(host, frame, from_phone)
        .await
        .map_err(|refusal| refusal.error)
}

pub(super) async fn remote_control_command(
    host: &Host,
    frame: Command,
    from_phone: bool,
) -> Result<crate::api::CommandValue, Refused> {
    let Some(machine) = goat2_host_peer::thread_commands::thread_command_machine(&frame)
        .map(|(machine, _)| machine.clone())
    else {
        return Err(command_error(Reason::InvalidRequest, "not a remote command").into());
    };
    if let Command::SendInput {
        workspace_strategy: Some(s),
        ..
    } = &frame
    {
        goat2_host_ports::mcp::remote_dispatch::reject_forwarded_send_input_strategy(s)
            .map_err(|msg| command_error(Reason::InvalidRequest, msg))?;
    }
    if let Command::RewindBranch {
        restore_checkpoint_turn,
        expected_plan_hash,
        ..
    } = &frame
    {
        goat2_host_ports::core::branch::check_rewind_restore_fields(
            *restore_checkpoint_turn,
            expected_plan_hash.as_deref(),
        )
        .map_err(|msg| command_error(Reason::InvalidRequest, msg))?;
    }
    if let Command::SendInput {
        expected_pool_owner: Some(expected),
        ..
    } = &frame
    {
        send_owner::check_forwarded_owner(host, &machine.node_id, expected)?;
    }
    crate::mcp::remote_dispatch::ui_thread_control(host, &machine, frame, from_phone, None)
        .await
        .map_err(Refused::passing_error)
}

/// A person's side chat start or fork of a thread on another machine
/// (`ui_thread_control.side_chat_fork/1`): the owner creates it next to the thread and keeps the
/// durable receipt and fork admission, so this host forwards it before its own receipts, fork
/// admission and start bookkeeping (none of which can see the owner's thread). Naming this machine
/// is a local fork. Err(frame): not such a frame, or a local one (the caller goes on with it).
#[inline(never)]
pub(super) async fn remote_side_chat_fork(
    host: &Host,
    mut frame: Command,
    from_run: bool,
) -> Result<CommandReply, Command> {
    use goat2_host_peer::thread_commands::{ThreadCommandKind, thread_command_machine};
    let Some((machine, ThreadCommandKind::SideChatFork)) = thread_command_machine(&frame) else {
        return Err(frame);
    };
    let local = crate::mcp::remote_dispatch::local_device_id(host).await;
    if local.as_deref() == Some(machine.node_id.as_str()) {
        goat2_host_peer::thread_commands::clear_thread_command_machine(&mut frame);
        return Err(frame);
    }
    if from_run {
        return Ok(Err(command_error(
            Reason::NotAllowed,
            "a run cannot start side chats or forks on another machine",
        )));
    }
    if crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_none() {
        return Ok(Err(command_error(
            Reason::NotAvailable,
            "That machine is not connected to this one; connect it in Settings and try again",
        )));
    }
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Ok(Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        )));
    }
    Ok(Box::pin(remote_control_command(host, frame, false))
        .await
        .map_err(|refused| refused.error))
}

/// A person's answer to a secret request of a thread on another machine: it goes to that machine
/// only, over the direct peer link (`ui_thread_control.secret_answers/1`), and like a local answer
/// never into this host's dedupe cache, in-flight table, command lock or log (docs/structure/71
/// I-3). The owner runs it through its own secret path. A run never answers for another machine.
#[inline(never)]
pub(super) async fn remote_secret_answer(
    host: &Host,
    frame: Command,
    from_run: bool,
) -> CommandReply {
    if from_run {
        return Err(command_error(
            Reason::NotAllowed,
            "a run cannot answer a secret request of another machine",
        ));
    }
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    Box::pin(remote_control_command(host, frame, false))
        .await
        .map_err(|refused| refused.error)
}

/// A person's MCP app request for a thread on another machine (`ui_thread_control.mcp_apps/1`): it goes to that
/// machine before this host's dedupe cache, which keeps its own receipt under a peer-scoped key. Naming this machine
/// is a local request; a machine this host cannot reach is refused (never answered for a local thread with the same
/// id); a run never uses another machine's app views. Err(frame): not such a frame, or a local one.
#[inline(never)]
pub(super) async fn remote_mcp_app_request(
    host: &Host,
    mut frame: Command,
    from_run: bool,
) -> Result<CommandReply, Command> {
    use goat2_host_peer::thread_commands::{ThreadCommandKind, thread_command_machine};
    let Some((machine, ThreadCommandKind::McpApp)) = thread_command_machine(&frame) else {
        return Err(frame);
    };
    let local = crate::mcp::remote_dispatch::local_device_id(host).await;
    if local.as_deref() == Some(machine.node_id.as_str()) {
        goat2_host_peer::thread_commands::clear_thread_command_machine(&mut frame);
        return Err(frame);
    }
    if from_run {
        return Ok(Err(command_error(
            Reason::NotAllowed,
            "a run cannot use the app views of another machine's threads",
        )));
    }
    if crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_none() {
        return Ok(Err(command_error(
            Reason::NotAvailable,
            "That machine is not connected to this one; connect it in Settings and try again",
        )));
    }
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Ok(Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        )));
    }
    Ok(Box::pin(remote_control_command(host, frame, false))
        .await
        .map_err(|refused| refused.error))
}

#[inline(never)]
pub(super) fn box_remote_mcp_app_request<'a>(
    host: &'a Host,
    frame: Command,
    from_run: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<CommandReply, Command>> + Send + 'a>>
{
    Box::pin(remote_mcp_app_request(host, frame, from_run))
}
