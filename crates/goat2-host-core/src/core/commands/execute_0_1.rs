//! Command parts 0 and 1 of `execute_part`, with remote starts.

use super::*;
use goat2_host_ports::core::workspace_files::{self as files, FilesRefusal};

#[allow(clippy::result_large_err)] // reason: Executed's Refused carries a CommandError, as every execute arm returns
fn files_reply(reply: Result<CommandValue, FilesRefusal>) -> Executed {
    reply.map_err(|refusal| match refusal {
        FilesRefusal::Error(error) => error.into(),
        FilesRefusal::Passing(reason, message) => Refused::passing(reason, message),
    })
}

#[allow(unused_variables)]
pub(super) async fn execute_0(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::ForkThread {
            client_request_id,
            thread_id,
            capabilities,
            parent,
            run_id,
            title,
            worktree,
            ..
        } => crate::core::fork::coordinator::fork_thread(
            host,
            crate::core::fork::coordinator::ForkRequest {
                request_id: client_request_id,
                source_id: thread_id,
                parent,
                run_id,
                title,
                worktree,
                requested: capabilities,
            },
        )
        .await
        .map(|id| thread_value(&id)),
        // The Files tab's save and New folder resolve the named thread's workspace on this host (the client's cwd
        // never selects another checkout); Add project's New folder makes one folder under a browsed one.
        Command::WorkspaceWriteFile {
            thread_id,
            relative_path,
            contents,
            expected_version,
            text_format,
            ..
        } => {
            let card = store.card(&thread_id);
            files_reply(
                files::write_in_thread(
                    card,
                    relative_path,
                    contents,
                    expected_version,
                    text_format,
                )
                .await,
            )
        }
        Command::WorkspaceCreateDirectory {
            thread_id,
            relative_path,
            ..
        } => {
            let (card, internal) = (store.card(&thread_id), host.inner.opts.data_dir.clone());
            Ok(
                files::create_directory_in_thread(card, relative_path, internal)
                    .await
                    .map_err(FilesRefusal::into_error)?,
            )
        }
        Command::CreateDirectory {
            parent_path, name, ..
        } => {
            let internal = host.inner.opts.data_dir.clone();
            Ok(files::create_browsed_directory(parent_path, name, internal).await?)
        }
        Command::ForgetMachine { node_id, .. } => {
            let links = host.inner.mesh.pen_links_expect();
            match links {
                None => Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                )),
                Some(links) if links.forget(&node_id) => Ok(CommandValue::default()),
                Some(_) => Err(command_error(
                    Reason::MachineNotFound,
                    "no remote machine is bound to that device id",
                )
                .into()),
            }
        }
        Command::TrustMachine {
            pen_node_id,
            device_id,
            ..
        } => {
            let links = host.inner.mesh.pen_links_expect();
            match links.map(|links| links.trust(&pen_node_id, &device_id)) {
                None => Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                )),
                Some(crate::pen_links::Trust::Done) => Ok(CommandValue::default()),
                Some(crate::pen_links::Trust::NoAlert) => Err(command_error(
                    Reason::MachineNotFound,
                    "no identity alert for that Pen node",
                )
                .into()),
                Some(crate::pen_links::Trust::Changed) => Err(command_error(
                    Reason::IdentityChanged,
                    "the machine's identity changed since it was shown",
                )
                .into()),
            }
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// The remote branch of execute_1's StartThread (person-origin start on another machine).
#[inline(never)]
pub(super) async fn execute_remote_start(host: &Host, frame: Command) -> Executed {
    let Command::StartThread {
        machine: Some(machine),
        additional_workspace_roots,
        client_request_id,
        kind,
        title,
        bot_id,
        parent,
        side_chat_of,
        model_selection,
        runtime_mode,
        interaction_mode,
        cwd,
        text,
        attachments,
        mode,
        workspace_strategy,
        project_id,
        ..
    } = frame
    else {
        return Err(command_error(Reason::InvalidRequest, "not a remote thread start").into());
    };
    if additional_workspace_roots
        .as_ref()
        .is_some_and(|roots| !roots.is_empty())
    {
        return Err(command_error(
            Reason::InvalidRequest,
            "Additional workspace folders require a local chat",
        )
        .into());
    }
    if kind != ThreadKind::User
        || bot_id.is_some()
        || parent.is_some()
        || side_chat_of.is_some()
        || mode.is_some()
    {
        return Err(
            command_error(Reason::InvalidRequest, "unsupported remote start options").into(),
        );
    }
    let model_selection = model_selection
        .ok_or_else(|| command_error(Reason::InvalidRequest, "modelSelection is required"))?;
    if runtime_mode
        .as_ref()
        .is_some_and(|m| crate::bot::routing::exceeds(&RuntimeMode::FullAccess, m))
    {
        return Err(command_error(Reason::NotAllowed, "unsupported runtime mode").into());
    }
    Box::pin(crate::mcp::remote_dispatch::ui_start_remote(
        host,
        &machine,
        crate::mcp::remote_dispatch::UiStartRequest {
            client_request_id,
            title,
            model_selection,
            runtime_mode,
            interaction_mode,
            cwd,
            text,
            workspace_strategy,
            project_id,
            attachments: attachments.filter(|a| !a.is_empty()),
        },
    ))
    .await
}

#[allow(unused_variables)]
pub(super) async fn execute_1(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&Arc<std::sync::atomic::AtomicBool>>,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::RetryMachine { machine, .. } => {
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "the local machine cannot be retried",
                )
                .into());
            }
            let links = host.inner.mesh.pen_links_expect();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links.retry_machine(&machine.node_id) {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineOpError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::IdentityMismatch) => Err(command_error(
                    Reason::IdentityChanged,
                    "the remote machine failed Pen 2 identity verification",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::VersionMismatch) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine runs an incompatible mesh protocol version",
                )),
                Err(
                    crate::pen_links::MachineOpError::Unreachable
                    | crate::pen_links::MachineOpError::InvalidInterest
                    | crate::pen_links::MachineOpError::StatusUnavailable,
                ) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine cannot be retried",
                )),
            }
        }
        Command::SetMachineEnabled {
            machine, enabled, ..
        } => {
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "the local machine cannot be switched off here",
                )
                .into());
            }
            let links = host.inner.mesh.pen_links_expect();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links.set_machine_enabled(&machine.node_id, enabled) {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineEnableError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineEnableError::Persist(_)) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the machine setting could not be saved",
                )),
            }
        }
        Command::OpenMachine { machine, .. } => {
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Ok(CommandValue::default());
            }
            let links = host.inner.mesh.pen_links_expect();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links
                .open_machine(conn_id, conn_alive, &machine.node_id)
                .await
            {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineOpError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::IdentityMismatch) => Err(command_error(
                    Reason::IdentityChanged,
                    "the remote machine failed Pen 2 identity verification",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::VersionMismatch) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine runs an incompatible mesh protocol version",
                )),
                Err(crate::pen_links::MachineOpError::Unreachable) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine could not be reached over Pen 2",
                )),
                Err(crate::pen_links::MachineOpError::StatusUnavailable) => {
                    Err(Refused::passing_error(open_machine_status_unavailable()))
                }
                Err(crate::pen_links::MachineOpError::InvalidInterest) => Err(command_error(
                    Reason::InvalidRequest,
                    "invalid machine interest level",
                )
                .into()),
            }
        }
        Command::SetMachineInterest { machine, level, .. } => {
            if matches!(level, goat2_contracts::MachineInterest::Unknown(_)) {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "unsupported machine interest level",
                )
                .into());
            }
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Ok(CommandValue::default());
            }
            let links = host.inner.mesh.pen_links_expect();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links.set_machine_interest(conn_id, conn_alive, &machine.node_id, level) {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineOpError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::InvalidInterest) => Err(command_error(
                    Reason::InvalidRequest,
                    "unsupported machine interest level",
                )
                .into()),
                Err(_) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machine interest could not be updated",
                )),
            }
        }
        frame @ Command::StartThread {
            machine: Some(_), ..
        } => {
            // Own boxed frame: this arm's locals would otherwise sit in execute_1's debug poll frame on
            // every StartThread, and core::commands dedupe_tests merge_back_* overflowed the 2 MiB
            // test-thread stack after the remote start landed (28c6dc57b6).
            Box::pin(execute_remote_start(host, frame)).await
        }
        Command::StartThread {
            client_request_id,
            kind,
            title,
            bot_id,
            parent,
            side_chat_of,
            model_selection,
            runtime_mode,
            interaction_mode,
            cwd,
            text,
            workspace_strategy,
            project_id,
            attachments,
            context_records,
            additional_workspace_roots,
            ..
        } => {
            // S4-03: validate structured composer context records before creating the thread or
            // resolving attachments.
            let context_records = context_records.unwrap_or_default();
            if let Err(msg) = goat2_contracts::validate_composer_context_records(&context_records) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            // C5-36: the first message's attachments are draft uploads no thread bound yet,
            // checked before the thread is made; bound to it right before its first input.
            let mut attachments = attachments.unwrap_or_default();
            let resolved_drafts = check_draft_attachments(host, &attachments).map_err(|r| *r)?;
            // C5-22: a thread in a project (v1 thread.create projectId): unknown -> project_not_found,
            // archived -> project_archived; it starts in the project's folder unless `cwd` is given.
            let project = match &project_id {
                None => None,
                Some(pid) => {
                    let projects = host
                        .inner
                        .forge
                        .projects()
                        .as_ref()
                        .map_err(|why| command_error(Reason::NotAvailable, why.clone()))?
                        .clone();
                    let found = crate::projects::frames::project_for_new_thread(&projects, pid)
                        .map_err(|e| Refused::from(*e))?;
                    Some((projects, found))
                }
            };
            let main = match &side_chat_of {
                Some(id) => {
                    if kind != ThreadKind::User || parent.is_some() || bot_id.is_some() {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "a side chat must be an independent user thread",
                        )
                        .into());
                    }
                    let card = store.card(id).ok_or_else(|| {
                        command_error(Reason::ThreadNotFound, "main thread not found")
                    })?;
                    if card.side_chat_of.is_some() {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "a side chat cannot have a side chat (depth 1)",
                        )
                        .into());
                    }
                    if card.archived_at.is_some() {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "unarchive the main thread before opening a new side chat",
                        )
                        .into());
                    }
                    Some(card)
                }
                None => None,
            };
            let title = title.unwrap_or_else(|| match &main {
                Some(card) => format!("Side chat: {}", card.title),
                None => goat2_host_kit::media_turn::first_line_or_media_title(
                    text.as_deref().unwrap_or(""),
                    &resolved_drafts,
                ),
            });
            let (workspace_strategy, managed_repo_cwd) =
                goat2_host_ports::mcp::remote_dispatch::resolve_start_thread_repo_strategy(
                    &host.inner.opts.data_dir,
                    workspace_strategy,
                    project_id.as_ref(),
                    cwd.as_deref(),
                    side_chat_of.is_some(),
                )
                .map_err(|msg| command_error(Reason::InvalidRequest, msg))?;
            let cwd = managed_repo_cwd
                .or(cwd)
                .or_else(|| {
                    project
                        .as_ref()
                        .map(|(_, p)| p.workspace_root.as_str().to_owned())
                })
                .unwrap_or_else(|| {
                    main.as_ref().map_or_else(
                        || host.inner.opts.default_cwd.clone(),
                        |card| card.resolved_cwd().to_owned(),
                    )
                });
            let workspace_root = std::path::PathBuf::from(&cwd);
            let mut engine = match (model_selection, main.as_ref()) {
                (Some(selection), _) => engine_config(&selection, DEFAULT_RUNTIME_MODE, cwd),
                (None, Some(card)) => EngineConfig {
                    cwd,
                    additional_workspace_roots: None,
                    model_selection: card.engine.model_selection.without_persistence(),
                    ..card.engine.clone()
                },
                (None, None) => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "modelSelection is required",
                    )
                    .into());
                }
            };
            goat2_host_ports::control::settings::check_provider_allowed_cmd(
                &host.inner.providers,
                engine.provider_instance_id.as_str(),
            )?;
            crate::bot::models::validate_persistence(
                host.inner.providers.current().as_deref(),
                &engine.model_selection,
            )
            .map_err(|reason| command_error(Reason::InvalidRequest, reason))?;
            if let Some(roots) = additional_workspace_roots.filter(|paths| !paths.is_empty()) {
                if kind != ThreadKind::User
                    || side_chat_of.is_some()
                    || parent.is_some()
                    || bot_id.is_some()
                {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "Additional workspace folders require a user chat",
                    )
                    .into());
                }
                if !host
                    .inner
                    .providers
                    .instance(engine.provider_instance_id.as_str())
                    .is_some_and(|instance| {
                        matches!(instance.driver.as_str(), "codex" | "claudeAgent")
                    })
                {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "Additional workspace folders require Codex or Claude",
                    )
                    .into());
                }
                let primary = match workspace_strategy.as_ref() {
                    Some(goat2_contracts::WorkspaceStrategy::ExistingWorktree {
                        worktree_path,
                        ..
                    }) => Some(std::path::Path::new(worktree_path)),
                    Some(strategy) if strategy.makes_worktree() => None,
                    _ => Some(workspace_root.as_path()),
                };
                engine.additional_workspace_roots =
                    goat2_host_worktree::folder_access::additional_workspace_roots(primary, roots)
                        .await
                        .map_err(|err| {
                            Refused::passing(
                                if err.kind() == std::io::ErrorKind::TimedOut {
                                    Reason::WorkspaceNotResponding
                                } else {
                                    Reason::InvalidRequest
                                },
                                err.to_string(),
                            )
                        })?;
            }
            let mut inherited_plan = false;
            let mut reservation = None;
            let mut parent_mode = main.map(|card| card.engine.runtime_mode);
            if host.hub_managed()
                && (bot_id
                    .as_ref()
                    .is_some_and(|id| host.roster_bot(id).is_none())
                    || parent
                        .as_ref()
                        .and_then(|id| crate::bot::registry::bot_of_thread(host, id))
                        .is_some_and(|b| host.roster_bot(&b.bot_id).is_none()))
            {
                return Err(command_error(Reason::BotNotFound, "bot not found").into());
            }
            if let Some(ref bid) = bot_id
                && host.bot(bid).is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before starting a thread",
                )
                .into());
            }
            if let Some(ref parent_id) = parent
                && crate::bot::registry::bot_of_thread(host, parent_id)
                    .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before starting a worker thread",
                )
                .into());
            }
            let parent_ref = match (kind.clone(), parent) {
                (ThreadKind::Worker, Some(parent)) => {
                    let (parent_ref, parent_card, guard) =
                        admit_child(host, parent, &client_request_id)?;
                    parent_mode = Some(parent_card.engine.runtime_mode.clone());
                    inherited_plan = host.is_thread_in_plan_mode(&parent_card.id);
                    reservation = Some(guard);
                    Some(parent_ref)
                }
                (ThreadKind::Worker, None) => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "a worker thread needs a parent",
                    )
                    .into());
                }
                (ThreadKind::Bot, _) if bot_id.as_ref().and_then(|b| host.bot(b)).is_none() => {
                    return Err(command_error(Reason::BotNotFound, "bot not found").into());
                }
                _ => None,
            };
            engine.runtime_mode = start_runtime_mode(runtime_mode, parent_mode.as_ref());
            if inherited_plan
                && matches!(
                    interaction_mode,
                    Some(goat2_contracts::ProviderInteractionMode::Default)
                )
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "a Plan parent cannot start a Default child",
                )
                .into());
            }
            engine.interaction_mode = Some(interaction_mode.unwrap_or(if inherited_plan {
                goat2_contracts::ProviderInteractionMode::Plan
            } else {
                goat2_contracts::ProviderInteractionMode::Default
            }));
            if engine.interaction_mode != Some(goat2_contracts::ProviderInteractionMode::Default) {
                let support = host.inner.providers.instance_plan_mode_now(
                    &engine.provider_instance_id,
                    host.inner.opts.plan_mode_enabled,
                );
                if !support.supported {
                    return Err(command_error(
                        Reason::NotAllowed,
                        support
                            .reason
                            .as_deref()
                            .unwrap_or("the selected provider does not support Plan mode"),
                    )
                    .into());
                }
            }
            let new_thread = NewThread {
                kind,
                title,
                bot_id,
                parent: parent_ref.clone(),
                launched_by: None,
                side_chat_of,
                engine,
                project_id: project.as_ref().map(|(_, p)| p.id.clone()),
                bot_work_kind: None,
            };
            // In a project, created while the project is live, so it cannot interleave with that
            // project's delete (projects/service.rs while_live). Stage the workspace strategy on
            // the initial card so the first published card already carries `Preparing` (never
            // advertising workspace.root as effective_cwd) and a failed launch save creates no
            // orphan thread.
            let card = match &project {
                None => create_thread_with_workspace(
                    host,
                    None,
                    new_thread,
                    workspace_strategy.map(|s| (workspace_root.as_path(), s)),
                )
                .map_err(store_error)?,
                Some((projects, p)) => projects
                    .while_live(&p.id, |_| {
                        create_thread_with_workspace(
                            host,
                            None,
                            new_thread,
                            workspace_strategy.map(|s| (workspace_root.as_path(), s)),
                        )
                    })
                    .map_err(|e| Refused::from(crate::projects::frames::project_error(e)))?
                    .map_err(store_error)?,
            };
            if let Some(parent) = &parent_ref {
                let task = goat2_host_kit::media_turn::effective_turn_summary(
                    text.as_deref().unwrap_or(""),
                    &resolved_drafts,
                );
                record_child_started(host, parent, &card.id, task)?;
            }
            // A first message is its text, its attachments, its context records, or any combination.
            let text = match text {
                Some(text)
                    if !text.trim().is_empty()
                        || !attachments.is_empty()
                        || !context_records.is_empty() =>
                {
                    Some(text)
                }
                None if !attachments.is_empty() || !context_records.is_empty() => {
                    Some(String::new())
                }
                _ => None,
            };
            let mut bound = (Vec::new(), 0);
            // A new thread has no uploads of its own to mark, only drafts to bind.
            let mut marked = (Vec::new(), 0);
            if text.is_some()
                && let Some(refused) = resolve_attachments_in_place(
                    host,
                    &card.id,
                    &mut attachments,
                    &mut bound,
                    &mut marked,
                    &client_request_id,
                )
            {
                return Err(Refused::cached(*refused));
            }
            let key = (!bound.0.is_empty()).then(|| client_request_id.clone());
            let reply = match text {
                // The thread exists (and a child's start is in its parent's log) before this
                // send, so any refusal of it is replayed: a repeat must not start another thread
                // (P3-T review P2: a new actor checks the terminal UI hold first).
                Some(text) => send_input(
                    host,
                    &card.id,
                    NewInput {
                        caller_run: None,
                        from: InputSource::User,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        text,
                        attachments,
                        context_records,
                        mode: None,
                        client_request_id,
                        model_override: None,
                        quoted_message: None,
                    },
                    None,
                )
                .await
                .map_err(Refused::cached),
                None => Ok(thread_value(&card.id)),
            };
            // Drafts this first input bound are settled with it (C5-36 review r1 P1 on
            // f4a969b03e): a refused start leaves its drafts free for the next one.
            if let Some(key) = key {
                settle_binding(host, &card.id, &bound, &key, reply.is_ok());
            }
            // The child slot stays reserved until its first input made it busy.
            drop(reservation);
            // P5-T: the first message's automatic title is requested in its own append by the
            // actor (actor.rs accept_with), for this first message and for one sent later.
            reply
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// `open_machine` brought the link up but could not read the machine's status: refused, and worth retrying.
fn open_machine_status_unavailable() -> CommandError {
    let mut error = command_error(
        Reason::NotAvailable,
        "connected to the remote machine, but its status could not be read",
    );
    error.retryable = true;
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_machine_status_unavailable_is_a_retryable_passing_not_available_refusal() {
        let refused = Refused::passing_error(open_machine_status_unavailable());
        assert!(
            refused.passing,
            "the refusal must not be cached by the dedupe"
        );
        assert_eq!(refused.error.reason, Reason::NotAvailable.as_str());
        assert_eq!(refused.error.code, Reason::NotAvailable.code());
        assert!(refused.error.retryable, "a later open may read the status");
        assert!(refused.error.message.contains("status could not be read"));
    }
}
