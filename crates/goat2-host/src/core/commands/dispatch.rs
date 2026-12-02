use std::sync::Arc;

use goat2_contracts::ThreadId;

use crate::api::{Command, CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;

use super::dedupe::{
    DedupeEntry, Executed, FinishInFlight, InFlight, REFRESH_ADMISSION, RefreshAdmission,
    dedupe_args, fork_admission, passing_refusal, remember, with_saved_path,
};
use super::merge_back::merge_back;
#[cfg(test)]
use super::merge_back::pause_test_merge;
use super::providers::{execute_6, execute_7};
use super::schedule_exec::execute_12;
use super::settings_exec::{execute_8, execute_9, execute_10, execute_11};
use super::thread_exec::{execute_0, execute_1, execute_3, execute_4, execute_5};
use super::thread_helpers::{CallerRun, execute_send_for};
use super::workspace_exec::{
    execute_2, handoff_take_over, invite_refusal, list_computer_use_apps, list_desktop_apps,
};

pub(crate) async fn handle(host: &Host, frame: Command) -> CommandReply {
    handle_for_connection(host, 0, None, frame).await
}

pub(crate) async fn handle_for_connection(
    host: &Host,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    frame: Command,
) -> CommandReply {
    Box::pin(handle_merge_back_inner(
        host, frame, None, conn_id, conn_alive,
    ))
    .await
}

pub(crate) async fn handle_merge_back_for(
    host: &Host,
    frame: Command,
    caller_run: Option<CallerRun>,
) -> CommandReply {
    // The command future is large (every command's state machine plus CommandValue); boxing it keeps
    // it off the caller's stack, so a caller's own future stays small (C5-36: merge_back tests had
    // reached the 2 MiB test-thread stack on Linux debug builds).
    Box::pin(handle_merge_back_inner(host, frame, caller_run, 0, None)).await
}

async fn handle_merge_back_inner(
    host: &Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
) -> CommandReply {
    // refresh_providers answers within REFRESH_ANSWER_WITHIN of its arrival.
    let arrived = tokio::time::Instant::now();
    // A secret answer bypasses DedupeCache, in_flight, and command_lock completely (docs/structure/71
    // I-3): values are never serialized into dedupe args, logged, written to goat.jsonl, or echoed
    // in replies. Per-request serialization happens inside SecretRequests::answer.
    if let Command::AnswerSecretRequest {
        client_request_id,
        thread_id,
        request_id,
        answer,
        ..
    } = frame
    {
        if client_request_id.is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ));
        }
        return answer_secret_request(host, thread_id, request_id, answer).await;
    }
    let Some(key) = frame.client_request_id().map(str::to_owned) else {
        return Err(command_error(Reason::InvalidRequest, "not a command frame"));
    };
    if key.is_empty() {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    // A status lookup is a read: its key is reserved with its arguments like the files reads (another
    // command or other arguments under it conflict), and each identical use asks again (review P1).
    // C5-39 list_worktrees: a read like the status lookup below (key reserved with its arguments,
    // every identical use scans again).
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
    // C5-47: reserve the read even while the handler is unavailable, so identical requests
    // rerun and a different thread or command cannot reuse the key.
    if let Command::ListComputerUseApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_computer_use_apps(host, thread_id.clone())).await;
    }
    // G37: zero-prompt desktop apps & windows listing for `@` picker (reserved read).
    if let Command::ListDesktopApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_desktop_apps(host, thread_id.clone())).await;
    }
    if let Command::GetThreadWorkspaceStatus { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let status = crate::worktree::restore::get_thread_workspace_status(host, thread_id).await;
        return Ok(CommandValue {
            thread_workspace_status: Some(status),
            ..CommandValue::default()
        });
    }
    // P3-G forge & Git status reads: key reserved with arguments, every identical repeat reads afresh.
    let frame = match crate::forge::ws::take_read_frame(frame) {
        Ok(taken) => {
            crate::api::WsHost::reserve_read(host, &key, taken.args()).await?;
            return crate::forge::ws::execute_read(host, &host.inner.forge, taken.request).await;
        }
        Err(frame) => frame,
    };
    // C5-38: a read (the key is reserved with its arguments as above, and each identical use asks
    // the driver again, so a grant turned on since is never hidden behind a cached answer).
    if matches!(frame, Command::ComputerUsePermissions { .. }) && crate::cua::status::serves() {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let enabled = host.inner.settings.get().computer_use_enabled;
        let busy = crate::cua::driver::is_helper_busy();
        let (launch, diagnostic) =
            crate::cua::status::resolve_launch_for(&host.inner.opts.data_dir, busy).await;
        let mut perms = crate::cua::status::read_with_meta(launch, enabled, diagnostic).await;
        let app_diag = host.screen_app_diagnostic(&ThreadId::new("_host")).await;
        if perms.diagnostic_reason.is_none() && !app_diag.available && !app_diag.message.is_empty()
        {
            perms.diagnostic_reason = Some(app_diag.message);
        }
        return Ok(CommandValue {
            computer_use_permissions: Some(perms),
            ..CommandValue::default()
        });
    }
    if matches!(frame, Command::MergeBack { .. }) {
        let guard = host.inner.command_lock.lock().await;
        let (mut receiver, deduped) = {
            // Lock order: sessions (the shutdown fence) -> REFRESH_ADMISSION -> dedupe ->
            // in_flight. These are synchronous locks and none is held across an await.
            let _sessions = host.inner.sessions.lock().expect("sessions");
            if host.is_shutting_down() {
                return Err(command_error(Reason::NotAvailable, "host is shutting down"));
            }
            let args = dedupe_args(&frame);
            let admission = fork_admission(host, &key, &args, true);
            match admission {
                RefreshAdmission::Reply(reply) => return *reply,
                RefreshAdmission::Wait(receiver) => (receiver, true),
                RefreshAdmission::Run(answered) => {
                    let receiver = answered.subscribe();
                    let owned_host = host.clone();
                    let task = tokio::spawn(async move {
                        let mut finish = FinishInFlight {
                            host: &owned_host,
                            key: &key,
                            answered: Some(answered),
                            unknown_on_drop: true,
                        };
                        #[cfg(test)]
                        if !pause_test_merge(&owned_host, &key).await {
                            return;
                        }
                        let executed = merge_back(&owned_host, frame, caller_run).await;
                        let _guard = owned_host.inner.command_lock.lock().await;
                        // The durable receipt, including its expiry and uncertain states, is the
                        // authority for every completed retry. Keep only the key for conflicts.
                        let preserve = owned_host
                            .inner
                            .dedupe
                            .lock()
                            .expect("dedupe")
                            .contains_key(&key)
                            && executed.as_ref().err().is_some_and(|e| {
                                matches!(
                                    e.error.reason.as_str(),
                                    "idempotency_conflict" | "unknown_outcome"
                                )
                            });
                        let reply = if preserve {
                            executed.map_err(|e| e.error)
                        } else {
                            remember(&owned_host, key.clone(), args, executed, false, true)
                        };
                        finish.answer(reply);
                    });
                    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
                    tasks.retain(|task| !task.is_finished());
                    tasks.push(task);
                    (receiver, false)
                }
            }
        };
        drop(guard);
        let reply = match receiver.wait_for(Option::is_some).await {
            Ok(reply) => reply.clone().expect("checked"),
            Err(_) => Err(command_error(
                Reason::UnknownOutcome,
                "merge-back command stopped",
            )),
        };
        return reply.map(|mut value| {
            if deduped {
                value.deduped = Some(true);
            }
            value
        });
    }
    // refresh_providers has its own path: never the command lock (see refresh_command).
    if matches!(frame, Command::RefreshProviders { .. }) {
        return refresh_command(host, frame, key, arrived).await;
    }
    let mut guard = host.inner.command_lock.lock().await;
    let args = dedupe_args(&frame);
    if matches!(frame, Command::ForkThread { .. }) {
        loop {
            let claim = host
                .inner
                .fork_cleanup_claims
                .lock()
                .expect("fork cleanup claims")
                .get(&key)
                .cloned();
            let Some(mut claim) = claim else { break };
            #[cfg(test)]
            if let Some(ready) = crate::worktree::wiring::test_hooks::CLAIM_WAIT_READY
                .lock()
                .unwrap()
                .remove(&host.inner.opts.data_dir)
            {
                ready.notify_one();
            }
            drop(guard);
            claim.wait_for(|done| *done).await.map_err(|_| {
                command_error(Reason::Internal, "fork cleanup stopped before it finished")
            })?;
            guard = host.inner.command_lock.lock().await;
        }
        // Lock order: command_lock, REFRESH_ADMISSION, then dedupe/in_flight. Refresh never
        // takes command_lock; the synchronous admission drops its mutex before any await.
        let admission = fork_admission(host, &key, &args, false);
        drop(guard);
        let answered = match admission {
            RefreshAdmission::Reply(reply) => return *reply,
            RefreshAdmission::Wait(mut reply) => {
                let reply = match reply.wait_for(Option::is_some).await {
                    Ok(reply) => reply.clone().expect("checked"),
                    Err(_) => Err(command_error(
                        Reason::Internal,
                        "the command did not answer",
                    )),
                };
                return reply.map(|mut value| {
                    value.deduped = Some(true);
                    value
                });
            }
            RefreshAdmission::Run(answered) => answered,
        };
        let mut finish = FinishInFlight {
            host,
            key: &key,
            answered: Some(answered),
            unknown_on_drop: false,
        };
        let executed = execute(host, frame, arrived, conn_id, conn_alive.as_ref()).await;
        let rerun = passing_refusal(&executed)
            || matches!(&executed, Err(refused) if refused.reconcile_fork);
        let reply = executed.map_err(|refused| refused.error);
        let _guard = host.inner.command_lock.lock().await;
        {
            let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
            dedupe.insert(
                key.clone(),
                DedupeEntry {
                    args: Some(args),
                    rebuilt: None,
                    reply: reply.clone(),
                    rerun,
                },
            );
        }
        finish.answer(reply.clone());
        return reply;
    }
    let cached = host.inner.dedupe.lock().expect("dedupe").get(&key);
    if let Some(entry) = cached {
        if !entry.matches(&frame, &args) {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ));
        }
        if !entry.rerun {
            return with_saved_path(entry.reply, &frame).map(|mut v| {
                v.deduped = Some(true);
                v
            });
        }
    }
    // The same key still running without the lock: its reply, once it has one (it is recorded
    // before the lock was let go, so a repeat never runs the command again).
    let running = host
        .inner
        .in_flight
        .lock()
        .expect("in flight")
        .get(&key)
        .map(|f| (f.args.clone(), f.reply.clone()));
    // stop_agents never shares a reply (C5-12): an identical repeat while the first still runs
    // runs too and re-reads; the first keeps the key's reservation until its dedupe entry does.
    let mut alongside = false;
    if let Some((running_args, mut reply)) = running {
        if running_args != args {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ));
        }
        if matches!(frame, Command::StopAgents { .. }) {
            alongside = true;
        } else {
            drop(guard);
            let reply = match reply.wait_for(Option::is_some).await {
                Ok(reply) => reply.clone().expect("checked"),
                Err(_) => Err(command_error(
                    Reason::Internal,
                    "the command did not answer",
                )),
            };
            return reply.map(|mut v| {
                v.deduped = Some(true);
                v
            });
        }
    }
    // A take over is state-free and repeatable (lane P3-V stage 0): the key is reserved with its
    // arguments for conflict checks, but the reply is never replayed, so each call checks the
    // request again (a repeat after it closed says so).
    // create_phone_invite keeps no secret for a replay (lane C P1 on bf038bb): the key is reserved with the fixed
    // invite_already_created refusal BEFORE the invite is made, so a repeat, concurrent or later, gets that refusal
    // and never the QR; only this first call answers the QR. A refusal from making the invite replaces the
    // reservation (passing ones rerun).
    if let (Command::CreatePhoneInvite { .. }, Some(phones)) =
        (&frame, host.inner.phones.get().cloned())
    {
        host.inner.dedupe.lock().expect("dedupe").insert(
            key.clone(),
            DedupeEntry {
                args: Some(args.clone()),
                rebuilt: None,
                reply: Err(command_error(
                    Reason::InviteAlreadyCreated,
                    "an invite was already made for this request",
                )),
                rerun: false,
            },
        );
        drop(guard);
        let refused = match phones.create_invite().await {
            Ok(invite) => {
                tracing::info!(invite = %invite.invite_id, "phone invite made for the local UI");
                return Ok(CommandValue {
                    phone_invite: Some(invite),
                    ..CommandValue::default()
                });
            }
            Err(e) => invite_refusal(e),
        };
        let _guard = host.inner.command_lock.lock().await;
        let reply: CommandReply = Err(refused.error.clone());
        host.inner.dedupe.lock().expect("dedupe").insert(
            key,
            DedupeEntry {
                args: Some(args),
                rebuilt: None,
                reply: reply.clone(),
                rerun: refused.passing,
            },
        );
        return reply;
    }
    if let Command::HandoffTakeOver {
        thread_id,
        request_id,
        ..
    } = &frame
    {
        let reply = handoff_take_over(host, thread_id, request_id);
        let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
        // Only a new reservation may evict: an identical repeat never changes eviction order
        // beyond the LRU touch above.
        dedupe.insert_if_absent(
            key,
            DedupeEntry {
                args: Some(args),
                rebuilt: None,
                reply: reply.clone(),
                rerun: true,
            },
        );
        drop(dedupe);
        drop(guard);
        return reply;
    }
    // External work runs outside the lock so other commands can proceed.
    let unlocked = matches!(
        frame,
        Command::SearchAcpRegistry { .. }
            | Command::PrepareAcpRegistryAgent { .. }
            | Command::RescanGlobalSkills { .. }
            | Command::TerminalOpenTui { .. }
            | Command::WorkspaceWriteFile { .. }
            | Command::GetTurnItem { .. }
            | Command::CreateAssetUrl { .. }
            // Waits up to stop_agents_wait for runs to end: never under the command lock.
            | Command::StopAgents { .. }
            // git, a snapshot and a folder move (P5-W): never under the command lock.
            | Command::RemoveWorktree { .. }
            | Command::RestoreThreadWorkspace { .. }
            | Command::RevertCheckpoint { .. }
            // Local Git commit/push/create-PR & branch ops (P3-G): serialized per-repo, never under the command lock.
            | Command::GitRunAction { .. }
            | Command::GitCreateBranch { .. }
            | Command::GitCheckoutBranch { .. }
            | Command::GitDeleteBranch { .. }
            | Command::RunStorageCleanup { .. }
            | Command::RespondWorktreeCleanupPreview { .. }
            // Pen 2 remote machine open/interest may dial a remote peer: never under the command lock.
            | Command::OpenMachine { .. }
            | Command::SetMachineInterest { .. }
    );
    let (guard, answered) = if alongside {
        // Not registered: the first call's entry stays the one repeats see.
        drop(guard);
        (None, None)
    } else if unlocked {
        let (answered, reply) = tokio::sync::watch::channel(None);
        host.inner.in_flight.lock().expect("in flight").insert(
            key.clone(),
            InFlight {
                args: args.clone(),
                reply,
            },
        );
        drop(guard);
        (None, Some(answered))
    } else {
        (Some(guard), None)
    };
    // Answered even when this caller goes away mid-run, so a waiting repeat never hangs.
    let mut finish = FinishInFlight {
        host,
        key: &key,
        answered,
        unknown_on_drop: matches!(
            frame,
            Command::GitRunAction { .. }
                | Command::GitCreateBranch { .. }
                | Command::GitCheckoutBranch { .. }
                | Command::GitDeleteBranch { .. }
        ),
    };
    // A file save's cached reply keeps no path; a replay rebuilds it from the retry's own arguments
    // (lane C review on be147f7).
    let pathless_cache = matches!(frame, Command::WorkspaceWriteFile { .. });
    // A detail read (get_turn_item) keeps only its key and arguments: its reply can be 256 KiB or
    // more and a later repeat must read again (a session may have started), as handoff_take_over
    // (lane E review on 92d40ef).
    // stop_agents is never replayed either (C5-12): a repeat re-reads the state, and its run
    // fence means it never stops a later run.
    let read_only = matches!(
        frame,
        Command::GetTurnItem { .. } | Command::CreateAssetUrl { .. } | Command::StopAgents { .. }
    );
    // MCP thread.send_attachments: the person's send_input arm, with the calling run checked by the
    // thread's actor when it admits the input (see [send_with_attachments]).
    let executed = match caller_run {
        Some(caller) if matches!(frame, Command::SendInput { .. }) => {
            Box::pin(execute_send_for(host, frame, caller)).await
        }
        _ => execute(host, frame, arrived, conn_id, conn_alive.as_ref()).await,
    };
    let _guard = match guard {
        Some(guard) => guard,
        None => host.inner.command_lock.lock().await,
    };
    let reply = remember(host, key.clone(), args, executed, pathless_cache, read_only);
    finish.answer(reply.clone());
    reply
}

/// Delivers a person's answer to a pending `RequestKind::Secret` through the host-owned
/// `SecretRequests` service (Blocker S6, docs/structure/71 I-3). Never caches in `DedupeCache`, never
/// logs the answer value, and never quotes the value in `CommandValue` or `CommandError`.
async fn answer_secret_request(
    host: &Host,
    thread_id: ThreadId,
    request_id: goat2_contracts::RequestId,
    answer: goat2_contracts::SecretRequestAnswer,
) -> CommandReply {
    if host.is_shutting_down() {
        return Err(command_error(Reason::NotAvailable, "host is shutting down"));
    }
    if host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .get(&thread_id)
        .is_some_and(|rt| rt.fenced.is_some())
    {
        return Err(command_error(
            Reason::RestartRequired,
            "the thread log failed to write; restart the host before answering",
        ));
    }
    let Some(secrets) = host.secret_requests().cloned() else {
        return Err(command_error(
            Reason::NotAvailable,
            "secret store is not available on this host",
        ));
    };
    let _in_flight = host.begin_secret_answer(&thread_id, &request_id);
    secrets
        .answer(goat2_contracts::SecretRequestAnswerInput {
            thread_id,
            request_id,
            answer,
        })
        .await
        .map(|()| CommandValue::default())
        .map_err(crate::core::secret_ledger::secret_request_command_error)
}
/// refresh_providers with the dedupe rules but never the command lock: a command holding that
/// lock while it awaits an actor must not push the refresh past its answer bound (item 3 reviews
/// r3 P1, r5-r7; lane E decision). Its cache and in-flight entries use their own mutexes, so
/// repeats and conflicts work as for any command; a locked command racing a refresh with the
/// same clientRequestId can both run (accepted: a refresh is idempotent), except for forks,
/// whose admission also uses REFRESH_ADMISSION.
#[allow(clippy::result_large_err)]
async fn refresh_command(
    host: &Host,
    frame: Command,
    key: String,
    arrived: tokio::time::Instant,
) -> CommandReply {
    let args = dedupe_args(&frame);
    let conflict = || {
        Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        ))
    };
    let admission = {
        let _admit = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
        let cached = host.inner.dedupe.lock().expect("dedupe").get(&key);
        let mut in_flight = host.inner.in_flight.lock().expect("in flight");
        match (cached, in_flight.get(&key)) {
            (Some(entry), _) if !entry.matches(&frame, &args) => {
                RefreshAdmission::Reply(Box::new(conflict()))
            }
            (Some(entry), _) if !entry.rerun => {
                RefreshAdmission::Reply(Box::new(entry.reply.map(|mut v| {
                    v.deduped = Some(true);
                    v
                })))
            }
            (_, Some(running)) if running.args != args => {
                RefreshAdmission::Reply(Box::new(conflict()))
            }
            (_, Some(running)) => RefreshAdmission::Wait(running.reply.clone()),
            _ => {
                let (answered, reply) = tokio::sync::watch::channel(None);
                in_flight.insert(
                    key.clone(),
                    InFlight {
                        args: args.clone(),
                        reply,
                    },
                );
                RefreshAdmission::Run(answered)
            }
        }
    };
    let answered = match admission {
        RefreshAdmission::Reply(reply) => return *reply,
        RefreshAdmission::Wait(mut reply) => {
            let reply = match reply.wait_for(Option::is_some).await {
                Ok(reply) => reply.clone().expect("checked"),
                Err(_) => Err(command_error(
                    Reason::Internal,
                    "the command did not answer",
                )),
            };
            return reply.map(|mut v| {
                v.deduped = Some(true);
                v
            });
        }
        RefreshAdmission::Run(answered) => answered,
    };
    let mut finish = FinishInFlight {
        host,
        key: &key,
        answered: Some(answered),
        unknown_on_drop: false,
    };
    let executed = execute(host, frame, arrived, 0, None).await;
    let reply = remember(host, key.clone(), args, executed, false, false);
    finish.answer(reply.clone());
    reply
}
/// Runs one command. The arms live in part functions (execute_0 to execute_10), each built in its own frame and
/// boxed ([execute_part]): a debug build keeps every temporary of a function in its stack frame, so the
/// single match these arms were (about 860 KiB of frame, measured) pushed 2 MiB test threads near
/// their limit; now a command pays only its own part's frame. A new Command needs an arm in one
/// execute_N and the same N in [execute_part], which lists every variant (no wildcard), so a new
/// variant is a compile error there until it is placed.
async fn execute(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&Arc<std::sync::atomic::AtomicBool>>,
) -> Executed {
    let part = execute_part(&frame);
    execute_boxed(part, host, frame, arrived, conn_id, conn_alive).await
}

/// The part of [execute] that holds this command's arms.
fn execute_part(frame: &Command) -> u8 {
    match frame {
        Command::ForgetMachine { .. }
        | Command::ForkThread { .. }
        | Command::TrustMachine { .. }
        | Command::WorkspaceWriteFile { .. } => 0,
        Command::OpenMachine { .. }
        | Command::SetMachineInterest { .. }
        | Command::StartThread { .. } => 1,
        Command::AnswerPhonePairing { .. }
        | Command::BrowseDirectory { .. }
        | Command::CancelPhoneInvite { .. }
        | Command::ComputerUsePermissions { .. }
        | Command::ListComputerUseApps { .. }
        | Command::ListDesktopApps { .. }
        | Command::RevokeComputerUseApp { .. }
        | Command::StopComputerUse { .. }
        | Command::ResumeComputerUse { .. }
        | Command::CreateAttachmentUploadUrl { .. }
        | Command::CreatePhoneInvite { .. }
        | Command::GetThreadWorkspaceStatus { .. }
        | Command::ListWorktrees { .. }
        | Command::RemoveWorktree { .. }
        | Command::RemovePhones { .. }
        | Command::RespondWorktreeCleanupPreview { .. }
        | Command::RestoreThreadWorkspace { .. }
        | Command::RevertCheckpoint { .. }
        | Command::RunStorageCleanup { .. }
        | Command::TerminalOpenTui { .. } => 2,
        Command::ResumeQueue { .. }
        | Command::SendInput { .. }
        | Command::StopAgents { .. }
        | Command::StopThread { .. } => 3,
        Command::ArchiveThread { .. }
        | Command::DeleteThread { .. }
        | Command::PinThread { .. }
        | Command::RegenerateThreadTitle { .. }
        | Command::ReorderPinnedThread { .. }
        | Command::ResolveRequest { .. }
        | Command::SetAutoSettle { .. }
        | Command::SettleThread { .. }
        | Command::SnoozeThread { .. }
        | Command::UnpinThread { .. }
        | Command::UnsettleThread { .. }
        | Command::UnsnoozeThread { .. } => 4,
        Command::CancelQueued { .. }
        | Command::ChangeThread { .. }
        | Command::EditQueued { .. }
        | Command::PromoteToSteer { .. }
        | Command::RenameThread { .. }
        | Command::ReorderQueued { .. } => 5,
        Command::ArchiveBot { .. }
        | Command::CreateBot { .. }
        | Command::DeleteBot { .. }
        | Command::DeleteProviderInstance { .. }
        | Command::ListBotNotes { .. }
        | Command::RefreshProviders { .. }
        | Command::RestoreBot { .. }
        | Command::SetProviderInstance { .. }
        | Command::UpdateBot { .. }
        | Command::WriteBotNotes { .. } => 6,
        Command::AcceptAcpRegistryUrlAuth { .. }
        | Command::PrepareAcpRegistryAgent { .. }
        | Command::ProviderAuthCancel { .. }
        | Command::ProviderAuthLogout { .. }
        | Command::ProviderAuthRespond { .. }
        | Command::ProviderAuthStart { .. }
        | Command::ProviderInstallCancel { .. }
        | Command::ProviderInstallStart { .. }
        | Command::SearchAcpRegistry { .. } => 7,
        Command::ChangeThreadWorkspace { .. }
        | Command::CreateAssetUrl { .. }
        | Command::CreateProject { .. }
        | Command::DeleteProject { .. }
        | Command::GetTurnItem { .. }
        | Command::HandoffWorktree { .. }
        | Command::MarkRead { .. }
        | Command::OpenProjectFolder { .. }
        | Command::RetryThread { .. }
        | Command::UpdateProject { .. } => 8,
        Command::RemoveMcpServer { .. }
        | Command::RescanGlobalSkills { .. }
        | Command::UpdateSettings { .. }
        | Command::UpsertMcpServer { .. } => 9,
        Command::RemoveGlobalSkill { .. }
        | Command::SubscribeFleet { .. }
        | Command::SubscribeFleetSummary { .. }
        | Command::SubscribePhones { .. }
        | Command::SubscribeStorageCleanup { .. }
        | Command::SubscribeProviders { .. }
        | Command::SubscribeInbox { .. }
        | Command::SubscribeAttention { .. }
        | Command::SubscribeSettings { .. }
        | Command::SubscribeUsage { .. }
        | Command::QueryUsage { .. }
        | Command::SubscribeProjects { .. }
        | Command::SubscribeHostStatus { .. }
        | Command::SubscribeMemory { .. }
        | Command::AnswerSecretRequest { .. }
        | Command::McpAppRequest { .. }
        | Command::SubscribeCards { .. }
        | Command::SubscribeThread { .. }
        | Command::Unsubscribe { .. }
        | Command::ReadPage { .. }
        | Command::ResyncItem { .. }
        | Command::VcsDiff { .. }
        | Command::VcsPatch { .. }
        | Command::TerminalOpen { .. }
        | Command::TerminalList { .. }
        | Command::TerminalClose { .. }
        | Command::TerminalClear { .. }
        | Command::TerminalRestart { .. }
        | Command::ListRefs { .. }
        | Command::GitStatus { .. }
        | Command::GitRunAction { .. }
        | Command::GitCreateBranch { .. }
        | Command::GitCheckoutBranch { .. }
        | Command::GitDeleteBranch { .. }
        | Command::ForgeProviders { .. }
        | Command::PullRequestGet { .. }
        | Command::ThreadPullRequest { .. }
        | Command::SubscribePullRequest { .. }
        | Command::SearchThreads { .. }
        | Command::SubscribeTerminal { .. }
        | Command::TerminalInput { .. }
        | Command::TerminalResize { .. }
        | Command::WorkspaceListEntries { .. }
        | Command::WorkspaceReadFile { .. }
        | Command::WorkspaceAssetUrl { .. }
        | Command::WorkspaceGitStatus { .. }
        | Command::WorkspaceSearchEntries { .. }
        | Command::WorkspaceSearchContents { .. }
        | Command::SubscribeWorkspace { .. }
        | Command::Pong { .. }
        | Command::MergeBack { .. }
        | Command::HandoffTakeOver { .. }
        | Command::DesktopScreenAttach { .. }
        | Command::ScreenTabReply { .. }
        | Command::PermissionGuideReply { .. }
        | Command::ScreenTabEvent { .. } => 10,
        Command::MemoryListFiles { .. }
        | Command::MemoryReadFile { .. }
        | Command::MemoryWriteFile { .. }
        | Command::MemorySearch { .. }
        | Command::MemoryForget { .. }
        | Command::MemorySyncNow { .. }
        | Command::MemoryCompact { .. }
        | Command::MemoryRebuildIndex { .. } => 11,
        Command::ListScheduledTasks { .. }
        | Command::CreateScheduledTask { .. }
        | Command::UpdateScheduledTask { .. }
        | Command::DeleteScheduledTask { .. }
        | Command::RunScheduledTask { .. } => 12,
    }
}

/// One part of [execute], built in its own frame and boxed.
#[inline(never)]
fn execute_boxed<'a>(
    part: u8,
    host: &'a Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&'a Arc<std::sync::atomic::AtomicBool>>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    match part {
        0 => Box::pin(execute_0(host, frame, arrived)),
        1 => Box::pin(execute_1(host, frame, arrived, conn_id, conn_alive)),
        2 => Box::pin(execute_2(host, frame, arrived)),
        3 => Box::pin(execute_3(host, frame, arrived)),
        4 => Box::pin(execute_4(host, frame, arrived)),
        5 => Box::pin(execute_5(host, frame, arrived)),
        6 => Box::pin(execute_6(host, frame, arrived)),
        7 => Box::pin(execute_7(host, frame, arrived)),
        8 => Box::pin(execute_8(host, frame, arrived)),
        9 => Box::pin(execute_9(host, frame, arrived)),
        11 => Box::pin(execute_11(host, frame)),
        12 => Box::pin(execute_12(host, frame)),
        _ => Box::pin(execute_10(host, frame, arrived)),
    }
}
