use std::sync::Arc;

use goat2_contracts::{EngineConfig, InputSource, LogEvent, ThreadChanged, ThreadKind};

use crate::api::{Command, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{Msg, NewInput, QueueEdit, Resolution};
use crate::thread_actions::OrganizeOp;

use super::attachments::{
    check_draft_attachments, resolve_attachments_in_place, settle_binding, store_error,
};
use super::dedupe::{Executed, Refused};
use super::thread_helpers::{
    DEFAULT_RUNTIME_MODE, NewThread, admit_child, archive_thread, ask, change, change_on_card,
    create_thread, engine_config, first_line_title, organize, provider_change, provider_switch,
    queue, record_child_started, send_input, send_with_attachments, start_runtime_mode,
    thread_value,
};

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
            parent,
            run_id,
            title,
            worktree,
            ..
        } => crate::core::fork::coordinator::fork_thread(
            host,
            client_request_id,
            thread_id,
            parent,
            run_id,
            title,
            worktree,
        )
        .await
        .map(|id| thread_value(&id)),
        // Lane P3-F: a Files tab save, on a blocking thread. Only into a workspace a thread here
        // uses (v1 `knownWorkspaces.assertContains`, KnownWorkspaces.ts: a project, a managed
        // worktree or a thread's worktree; GOAT 2 has no project registry yet, so a thread's root or
        // worktree).
        Command::WorkspaceWriteFile {
            cwd,
            relative_path,
            contents,
            expected_version,
            text_format,
            ..
        } => {
            // Every thread's workspace root and worktree; a plain working folder only for a thread a
            // person started (a bot runs from the host's default folder, often home, and a worker's
            // folder is an agent's choice: neither may open that folder to saves).
            let known: Vec<std::path::PathBuf> = store
                .cards()
                .into_iter()
                .flat_map(|card| {
                    let person = card.kind == goat2_contracts::ThreadKind::User;
                    let workspace = card
                        .workspace
                        .map(|w| std::iter::once(w.root).chain(w.worktree_path));
                    person
                        .then_some(card.engine.cwd)
                        .into_iter()
                        .chain(workspace.into_iter().flatten())
                })
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from)
                .collect();
            let written = tokio::task::spawn_blocking(move || {
                if !crate::files::file_io::known_workspace(cwd.as_str(), &known) {
                    return Err(crate::files::file_io::FileFailure::WorkspacePathOutsideRoot);
                }
                let written = crate::files::file_io::write(
                    cwd.as_str(),
                    &relative_path,
                    &contents,
                    expected_version.as_deref(),
                    text_format.as_ref(),
                );
                if written.is_ok() {
                    crate::files::FilesService::shared().search_written(cwd.as_str());
                }
                written
            })
            .await
            .map_err(|_| command_error(Reason::Internal, "the file save did not finish"))?;
            match written {
                Ok(written) => Ok(CommandValue {
                    workspace_file_written: Some(written),
                    ..Default::default()
                }),
                Err(failure) => Err(failure.to_command_error().into()),
            }
        }
        Command::ForgetMachine { node_id, .. } => {
            let links = host.inner.pen_links.lock().expect("pen links").clone();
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
            let links = host.inner.pen_links.lock().expect("pen links").clone();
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
        Command::OpenMachine { machine, .. } => {
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Ok(CommandValue::default());
            }
            let links = host.inner.pen_links.lock().expect("pen links").clone();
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
            let links = host.inner.pen_links.lock().expect("pen links").clone();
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
        Command::StartThread {
            machine: Some(_), ..
        } => Err(Refused::passing(
            Reason::NotAvailable,
            "remote machines are not available yet",
        )),
        Command::StartThread {
            client_request_id,
            kind,
            title,
            bot_id,
            parent,
            side_chat_of,
            model_selection,
            runtime_mode,
            cwd,
            text,
            workspace_strategy,
            project_id,
            attachments,
            ..
        } => {
            // C5-36: the first message's attachments are draft uploads no thread bound yet,
            // checked before the thread is made; bound to it right before its first input.
            let mut attachments = attachments.unwrap_or_default();
            if let Some(refused) = check_draft_attachments(host, &attachments) {
                return Err(*refused);
            }
            // C5-22: a thread in a project (v1 thread.create projectId): unknown -> project_not_found,
            // archived -> project_archived; it starts in the project's folder unless `cwd` is given.
            let project = match &project_id {
                None => None,
                Some(pid) => {
                    let projects = host
                        .inner
                        .projects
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
                None => first_line_title(text.as_deref().unwrap_or("")),
            });
            let cwd = cwd
                .or_else(|| {
                    project
                        .as_ref()
                        .map(|(_, p)| p.workspace_root.as_str().to_owned())
                })
                .unwrap_or_else(|| {
                    main.as_ref().map_or_else(
                        || host.inner.opts.default_cwd.clone(),
                        |card| card.engine.cwd.clone(),
                    )
                });
            let mut engine = match (model_selection, main.as_ref()) {
                (Some(selection), _) => engine_config(&selection, DEFAULT_RUNTIME_MODE, cwd),
                (None, Some(card)) => EngineConfig {
                    cwd,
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
            let mut reservation = None;
            let mut parent_mode = main.map(|card| card.engine.runtime_mode);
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
            let new_thread = NewThread {
                kind,
                title,
                bot_id,
                parent: parent_ref.clone(),
                launched_by: None,
                side_chat_of,
                engine,
                project_id: project.as_ref().map(|(_, p)| p.id.clone()),
            };
            // In a project, created while the project is live, so it cannot interleave with that
            // project's delete (projects/service.rs while_live).
            let card = match &project {
                None => create_thread(host, None, new_thread).map_err(store_error)?,
                Some((projects, p)) => projects
                    .while_live(&p.id, |_| create_thread(host, None, new_thread))
                    .map_err(|e| Refused::from(crate::projects::frames::project_error(e)))?
                    .map_err(store_error)?,
            };
            // P5-W: the workspace is recorded before the first input, so the actor prepares it
            // before its first run.
            if let Some(strategy) = workspace_strategy {
                crate::worktree::wiring::record_workspace(host, &card, strategy)
                    .map_err(store_error)?;
            }
            if let Some(parent) = &parent_ref {
                record_child_started(host, parent, &card.id, text.clone().unwrap_or_default())?;
            }
            // A first message is its text, its attachments or both.
            let text = match text {
                Some(text) if !text.trim().is_empty() || !attachments.is_empty() => Some(text),
                None if !attachments.is_empty() => Some(String::new()),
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
                        mode: None,
                        client_request_id,
                    },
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
#[allow(unused_variables)]
pub(super) async fn execute_3(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::SendInput {
            client_request_id,
            thread_id,
            text,
            mode,
            attachments,
            workspace_strategy,
            ..
        } => {
            if crate::bot::registry::bot_of_thread(host, &thread_id)
                .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before sending messages",
                )
                .into());
            }
            // P5-W: a strategy on a send chooses the workspace of a thread that has none and
            // no message yet (v1 message.dispatch defer_start: the workspace is prepared before
            // the run this message starts, Orchestrator.ts:6321). GOAT 2's workspace belongs to
            // the thread, so a later send cannot change it (change_thread_workspace does).
            if let Some(strategy) = workspace_strategy {
                let card = host
                    .inner
                    .store
                    .card(&thread_id)
                    .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
                let has_message = host
                    .inner
                    .store
                    .read_after(&thread_id, 0)
                    .map_err(store_error)?
                    .iter()
                    .any(|l| matches!(l.event, LogEvent::InputAccepted(_)));
                // A first send refused after its workspace was recorded (a hold, a fence) leaves
                // the workspace and no message: the same strategy again is that retry.
                let same_again = !has_message
                    && card.workspace.is_some()
                    && match crate::worktree::wiring::load_launch(
                        &host.inner.opts.data_dir,
                        &thread_id,
                    ) {
                        Ok(Some(launch)) => launch.strategy == strategy,
                        _ => {
                            card.workspace
                                == Some(crate::worktree::prepare::initial_workspace(
                                    std::path::Path::new(&card.engine.cwd),
                                    &strategy,
                                ))
                        }
                    };
                if (has_message || card.workspace.is_some()) && !same_again {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "The workspace is chosen with a thread's first message; this thread already has one.",
                    )
                    .into());
                }
                if !same_again {
                    crate::worktree::wiring::record_workspace(host, &card, strategy)
                        .map_err(store_error)?;
                }
            }
            // (A refusal in here after the workspace was recorded is the case the same-strategy
            // retry above covers.)
            send_with_attachments(
                host,
                thread_id,
                text,
                mode,
                attachments.unwrap_or_default(),
                client_request_id,
                None,
            )
            .await
        }
        Command::StopThread { thread_id, .. } => {
            let run_id = ask(host, &thread_id, |tx| Msg::Stop {
                hold: true,
                reply: Some(tx),
            })
            .await?;
            Ok(CommandValue {
                run_id,
                ..thread_value(&thread_id)
            })
        }
        // C5-12: each target fenced by its run; waits up to stop_agents_wait for the runs to end.
        Command::StopAgents {
            thread_id, targets, ..
        } => {
            let results = crate::core::stop_agents::stop_agents(host, &thread_id, targets).await?;
            Ok(CommandValue {
                stop_agents: Some(results),
                ..thread_value(&thread_id)
            })
        }
        Command::ResumeQueue { thread_id, .. } => {
            if crate::bot::registry::bot_of_thread(host, &thread_id)
                .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before resuming its queue",
                )
                .into());
            }
            ask(host, &thread_id, Msg::ResumeQueue).await?;
            Ok(thread_value(&thread_id))
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
pub(super) async fn execute_4(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::ResolveRequest {
            thread_id,
            request_id,
            outcome,
            text,
            answers,
            option_id,
            ..
        } => {
            let resolution = Resolution {
                request_id: request_id.clone(),
                outcome,
                option_id,
                text,
                answers,
                answered_by: None,
            };
            ask(host, &thread_id, |tx| Msg::Resolve(resolution, tx)).await?;
            Ok(CommandValue {
                request_id: Some(request_id),
                ..thread_value(&thread_id)
            })
        }
        // P5-T: the settle / snooze frames (lane C C5-2c, v1 orchestrationV2.ts:2955-2993) run as
        // thread actions in the thread's actor.
        Command::SettleThread {
            thread_id,
            expected_latest_run_id,
            ..
        } => {
            organize(
                host,
                &thread_id,
                OrganizeOp::Settle {
                    settled_at: None,
                    expected_latest_run_id,
                },
            )
            .await
        }
        Command::UnsettleThread { thread_id, .. } => {
            organize(host, &thread_id, OrganizeOp::Unsettle).await
        }
        Command::SnoozeThread {
            thread_id,
            snoozed_until,
            ..
        } => organize(host, &thread_id, OrganizeOp::Snooze { snoozed_until }).await,
        Command::UnsnoozeThread { thread_id, .. } => {
            organize(host, &thread_id, OrganizeOp::Unsnooze).await
        }
        Command::SetAutoSettle {
            thread_id, enabled, ..
        } => organize(host, &thread_id, OrganizeOp::SetAutoSettle { enabled }).await,
        // P5-T: lane C C5-4 delete_thread, a person's delete (v1 thread.delete, ThreadDeletion.ts).
        Command::DeleteThread { thread_id, .. } => {
            host.delete_thread(&thread_id).await?;
            Ok(thread_value(&thread_id))
        }
        Command::PinThread {
            thread_id,
            order_key,
            ..
        } => {
            // v1 thread.pin also brings a settled thread back and ends a snooze (P5-T), decided
            // on the card it commits on (the auto-settle sweep may settle in between).
            change_on_card(host, &thread_id, |card| {
                // v1 Orchestrator.ts:2709-2727 refuses thread.pin on an archived thread.
                if card.archived_at.is_some() {
                    return Err(format!("Thread {} is archived.", card.id));
                }
                Ok(crate::thread_actions::pin_change(
                    card,
                    order_key.clone(),
                    crate::thread_actions::now_ms(),
                ))
            })
            .map_err(Refused::from)
        }
        Command::UnpinThread { thread_id, .. } => {
            let card = host
                .inner
                .store
                .card(&thread_id)
                .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
            // v1 Orchestrator.ts:3142-3148 clears both; a key set by a reorder while unpinned is
            // cleared too, so only a thread with neither is a no-op.
            if card.pinned_at.is_none() && card.pin_order_key.is_none() {
                Ok(thread_value(&thread_id))
            } else {
                change(
                    host,
                    &thread_id,
                    ThreadChanged {
                        pinned_at: Some(None),
                        pin_order_key: Some(None),
                        ..Default::default()
                    },
                )
                .map_err(Refused::from)
            }
        }
        Command::ReorderPinnedThread {
            thread_id,
            order_key,
            ..
        } => change(
            host,
            &thread_id,
            ThreadChanged {
                pin_order_key: Some(Some(order_key)),
                ..Default::default()
            },
        )
        .map_err(Refused::from),
        Command::ArchiveThread {
            thread_id,
            archived,
            ..
        } => archive_thread(host, &thread_id, archived).map_err(Refused::from),
        // P5-T: v1 thread.title.regenerate; the answer records the request (lane C C5-7).
        Command::RegenerateThreadTitle { thread_id, .. } => {
            host.regenerate_thread_title(&thread_id).await?;
            Ok(thread_value(&thread_id))
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
pub(super) async fn execute_5(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::RenameThread {
            thread_id, title, ..
        } => change(
            host,
            &thread_id,
            ThreadChanged {
                title: Some(goat2_contracts::text::clamp_chars(
                    &title,
                    goat2_contracts::limits::CARD_TITLE_MAX_CHARS,
                )),
                // v1 titleRenamed: a person's title, which the automatic title never replaces.
                title_source: Some(Some(goat2_contracts::TitleSource::Person)),
                ..Default::default()
            },
        )
        .map_err(Refused::from),
        Command::ChangeThread {
            thread_id,
            model_selection,
            runtime_mode,
            follow_up_mode,
            ..
        } => {
            // Bot threads share one unified cross-provider switching path with `update_bot`
            // (unstarted move, idle handoff, deferred switch while running, option sanitization).
            if let Some(bot) = crate::bot::registry::bot_of_thread(host, &thread_id) {
                if bot.archived_at.is_some() {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "this bot is archived; restore it before changing its settings",
                    )
                    .into());
                }
                let applied = match &model_selection {
                    Some(selection) => Some(
                        crate::bot::commands::apply_bot_model_selection(
                            host, &thread_id, selection,
                        )
                        .await
                        .map_err(Refused::from)?,
                    ),
                    None => None,
                };
                if runtime_mode.is_some() || follow_up_mode.is_some() {
                    change(
                        host,
                        &thread_id,
                        ThreadChanged {
                            runtime_mode,
                            follow_up_mode,
                            ..Default::default()
                        },
                    )?;
                }
                if let Some(selection) = applied {
                    crate::bot::registry::update_bot(host, &bot.bot_id, |b| {
                        b.default_model_selection = selection
                    })
                    .map_err(store_error)?;
                }
                return Ok(thread_value(&thread_id));
            }
            // G16: on a started thread, another instance's model is a provider move through a
            // context handoff, when both drivers support it; the thread's actor handles idle,
            // consecutive, and active-run switches and applies any accompanying runtime/follow-up
            // mode atomically before starting queued work.
            if let Some(selection) = &model_selection
                && provider_switch(host, &thread_id, selection)?
            {
                let selection = selection.clone();
                ask(host, &thread_id, |reply| Msg::SwitchProvider {
                    selection: selection.clone(),
                    defer_if_busy: false,
                    runtime_mode,
                    follow_up_mode,
                    reply,
                })
                .await?;
                return Ok(thread_value(&thread_id));
            }
            let provider_instance_id = match &model_selection {
                Some(selection) => provider_change(host, &thread_id, selection)?,
                None => None,
            };
            let moving = provider_instance_id
                .is_some()
                .then(|| model_selection.clone())
                .flatten();
            let reply = change(
                host,
                &thread_id,
                ThreadChanged {
                    model_selection: model_selection.clone(),
                    provider_instance_id,
                    runtime_mode,
                    follow_up_mode,
                    ..Default::default()
                },
            );
            let reply = match (reply, moving) {
                // The store refuses a move once the thread has an input or a run: one landed
                // between the check above and this append. Answer as for a started thread.
                (Err(err), Some(selection)) => {
                    match provider_change(host, &thread_id, &selection) {
                        Err(refusal) => Err(refusal),
                        Ok(_) => Err(err),
                    }
                }
                (reply, _) => reply,
            }?;
            // The bot settings model picker changes the bot's own thread (provider wire, lane
            // P2-M): the profile's default model follows it.
            if let (Some(selection), Some(bot)) = (
                model_selection,
                crate::bot::registry::bot_of_thread(host, &thread_id),
            ) {
                crate::bot::registry::update_bot(host, &bot.bot_id, |b| {
                    b.default_model_selection = selection
                })
                .map_err(store_error)?;
            }
            Ok(reply)
        }
        Command::EditQueued {
            thread_id,
            input_id,
            text,
            ..
        } => queue(host, &thread_id, QueueEdit::Edit { input_id, text }).await,
        Command::CancelQueued {
            thread_id,
            input_id,
            ..
        } => queue(host, &thread_id, QueueEdit::Cancel { input_id }).await,
        Command::ReorderQueued {
            thread_id,
            input_ids,
            ..
        } => queue(host, &thread_id, QueueEdit::Reorder { input_ids }).await,
        Command::PromoteToSteer {
            thread_id,
            input_id,
            ..
        } => queue(host, &thread_id, QueueEdit::PromoteToSteer { input_id }).await,
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}
