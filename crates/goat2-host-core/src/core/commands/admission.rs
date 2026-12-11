//! Admitting a command under the command lock: dedupe, in-flight joins and detached starts.

use super::*;

pub(super) async fn locked_admission<'a>(
    host: &'a Host,
    passed: Box<PreLockCommand>,
    rest: &mut Option<LockedRest<'a>>,
) -> CommandReply {
    let PreLockCommand {
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
        command_label,
        arrived,
        key,
    } = *passed;
    // Probe before taking either command fence or the global lock.
    if matches!(
        frame,
        Command::ChangeThread { .. } | Command::SendInput { .. }
    ) {
        warm_plan_probe(host, &frame).await;
    }
    // Serialize ChangeThread operations per thread without making other threads wait.
    let change_thread = match &frame {
        Command::ChangeThread { thread_id, .. } => Some(thread_id),
        Command::ResolveRequest {
            thread_id,
            request_id,
            ..
        } if crate::bot::escalation::is_request(request_id) => Some(thread_id),
        _ => None,
    };
    let change_fence = if let Some(thread_id) = change_thread {
        let lock = change_fence(host, thread_id);
        Some(lock.lock_owned().await)
    } else {
        None
    };
    crate::send_trace::mark("command_lock_wait");
    crate::send_trace::lock_holder_at_wait(host.inner.command_lock.holder());
    let mut guard = if crate::send_trace::current().is_some() {
        let waiting = host.inner.command_lock.lock(command_label);
        tokio::pin!(waiting);
        tokio::select! {
            guard = &mut waiting => guard,
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {
                crate::send_trace::slow_lock_holder(host.inner.command_lock.holder_snapshot());
                waiting.await
            }
        }
    } else {
        host.inner.command_lock.lock(command_label).await
    };
    crate::send_trace::mark("command_lock_acquired");
    let args = dedupe_args(&frame);
    // An approval is a one-shot decision, even if a client repeats the same command key. Check
    // the durable request before the generic command cache can replay a prior success.
    if let Command::ResolveRequest {
        thread_id,
        request_id,
        ..
    } = &frame
        && crate::bot::escalation::is_request(request_id)
        && !host.inner.store.fold(thread_id).is_some_and(|fold| {
            fold.open_requests
                .iter()
                .any(|request| request.request_id == *request_id)
        })
    {
        return Err(command_error(
            Reason::NotAllowed,
            "this approval is no longer open",
        ));
    }
    // Cached acknowledgements are valid only while the settings file still matches the host.
    if matches!(frame, Command::ClientSettingsUpdate { .. }) {
        host.inner
            .appearance
            .verify_client_disk()
            .map_err(|e| command_error(Reason::NotAvailable, e))?;
    }
    // execute_part is an exhaustive match and assigns every memory command to part 11.
    // Keep admission and completion serialized with other request IDs, but never hold the
    // global command lock while memory work runs. Detached execution keeps the reservation
    // alive when a client disconnects or times out during a spawn_blocking operation.
    if execute_part(&frame) == 11 {
        let fresh_read = matches!(frame, Command::MemoryTurnReceipt { .. });
        let admission = {
            let _sessions = host.inner.sessions.lock().expect("sessions");
            if host.is_shutting_down() {
                return Err(command_error(Reason::NotAvailable, "host is shutting down"));
            }
            match fork_admission(host, &key, &args, false) {
                RefreshAdmission::Reply(reply) => return *reply,
                RefreshAdmission::Wait(receiver) => (receiver, true),
                RefreshAdmission::Run(answered) => {
                    let receiver = answered.subscribe();
                    let task = spawn_memory_command_task(
                        host.clone(),
                        key.clone(),
                        args.clone(),
                        frame,
                        command_label,
                        fresh_read,
                        answered,
                    );
                    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
                    tasks.retain(|task| !task.is_finished());
                    tasks.push(task);
                    (receiver, false)
                }
            }
        };
        drop(guard);
        let (mut receiver, deduped) = admission;
        let reply = match receiver.wait_for(Option::is_some).await {
            Ok(reply) => reply.clone().expect("checked"),
            Err(_) => Err(command_error(
                Reason::UnknownOutcome,
                "memory command stopped",
            )),
        };
        return reply.map(|mut value| {
            if deduped {
                value.deduped = Some(true);
            }
            value
        });
    }
    let pull_receipt = matches!(&frame, Command::GitPull { .. });
    let checkout_receipt = matches!(&frame, Command::GitPreparePullRequestThread { .. });
    let git_receipt = checkout_receipt || pull_receipt;
    let client_settings_receipt = matches!(&frame, Command::ClientSettingsUpdate { .. });
    let pr_write = crate::core::command_receipts::is_pr_write(&frame);
    let durable = crate::core::command_receipts::is_durable_receipt_command(&frame);
    // Stop must remain usable even if the durable key store is unavailable (fall back to memory
    // DedupeCache instead of disabling the Stop button).
    let receipt_best_effort = matches!(frame, Command::StopThread { .. });
    let fork_worktree = match &frame {
        Command::ForkThread { worktree, .. } => Some(worktree.is_some()),
        _ => None,
    };
    let checkout_running = git_receipt
        && host
            .inner
            .in_flight
            .lock()
            .expect("in flight")
            .contains_key(&key);
    if durable
        && !checkout_running
        && !(pr_write
            && host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .contains_key(&key))
        && let Some(reply) =
            box_find_command_receipt(host, &key, &args, receipt_best_effort, fork_worktree).await
    {
        if client_settings_receipt {
            return replay_client_settings(host, *reply);
        }
        return *reply;
    }
    // Remote starts remain caller-owned so cancelling the caller drops the dial and releases
    // its in-flight entry. Local starts must continue after disconnect once a card may exist.
    if matches!(frame, Command::StartThread { machine: None, .. }) {
        let admission = {
            let _sessions = host.inner.sessions.lock().expect("sessions");
            let _admit = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
            let cached = host.inner.dedupe.lock().expect("dedupe").get(&key);
            let mut in_flight = host.inner.in_flight.lock().expect("in flight");
            if host.is_shutting_down()
                && !in_flight.contains_key(&key)
                && cached.as_ref().is_none_or(|entry| entry.rerun)
            {
                // Use the ordinary serialized command path without a detached reservation.
                // The engine admission fence still leaves the new card pending.
                None
            } else {
                Some(if let Some(running) = in_flight.get(&key) {
                    if running.args != args {
                        return Err(command_error(
                            Reason::IdempotencyConflict,
                            "clientRequestId was already used with different arguments",
                        ));
                    }
                    (running.reply.clone(), true)
                } else if let Some(entry) = cached {
                    if !entry.matches(&frame, &args) {
                        return Err(command_error(
                            Reason::IdempotencyConflict,
                            "clientRequestId was already used with different arguments",
                        ));
                    }
                    if !entry.rerun {
                        return entry.reply.map(|mut value| {
                            value.deduped = Some(true);
                            value
                        });
                    }
                    if let Some((until, _)) = host
                        .inner
                        .dedupe
                        .lock()
                        .expect("dedupe")
                        .starts
                        .get_mut(&key)
                    {
                        *until = None;
                    }
                    let (answered, receiver) = tokio::sync::watch::channel(None);
                    in_flight.insert(
                        key.clone(),
                        InFlight {
                            args: args.clone(),
                            reply: receiver.clone(),
                        },
                    );
                    spawn_detached_start(
                        host,
                        DetachedStart {
                            key: key.clone(),
                            args: args.clone(),
                            frame: frame.clone(),
                            arrived,
                            conn_id,
                            conn_alive: conn_alive.clone(),
                            answered,
                        },
                    );
                    (receiver, false)
                } else {
                    if !host
                        .inner
                        .dedupe
                        .lock()
                        .expect("dedupe")
                        .reserve_start(key.clone(), args.clone())
                    {
                        return Err(command_error(
                            Reason::NotAvailable,
                            "start reconciliation capacity is full",
                        ));
                    }
                    let (answered, receiver) = tokio::sync::watch::channel(None);
                    in_flight.insert(
                        key.clone(),
                        InFlight {
                            args: args.clone(),
                            reply: receiver.clone(),
                        },
                    );
                    spawn_detached_start(
                        host,
                        DetachedStart {
                            key: key.clone(),
                            args: args.clone(),
                            frame: frame.clone(),
                            arrived,
                            conn_id,
                            conn_alive: conn_alive.clone(),
                            answered,
                        },
                    );
                    (receiver, false)
                })
            }
        };
        if let Some((mut receiver, deduped)) = admission {
            drop(guard);
            let reply = match receiver.wait_for(Option::is_some).await {
                Ok(reply) => reply.clone().expect("checked"),
                Err(_) => Err(command_error(
                    Reason::UnknownOutcome,
                    "start command stopped",
                )),
            };
            return reply.map(|mut value| {
                if deduped {
                    value.deduped = Some(true);
                }
                value
            });
        }
    }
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
            guard = host.inner.command_lock.lock(command_label).await;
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
        return *hand_on(
            rest,
            Box::pin(async move {
                let mut finish = FinishInFlight {
                    host,
                    key: &key,
                    answered: Some(answered),
                    issue_write: false,
                    persist_unknown_on_drop: false,
                    unknown_on_drop: false,
                };
                let executed = box_execute(
                    host,
                    frame,
                    arrived,
                    conn_id,
                    conn_alive.as_ref(),
                    restrict_workspace,
                )
                .await;
                let rerun = passing_refusal(&executed)
                    || matches!(&executed, Err(refused) if refused.reconcile_fork);
                let mut reply = executed.map_err(|refused| refused.error);
                let _guard = host.inner.command_lock.lock(command_label).await;
                if !rerun
                    && box_record_command_receipt(host, &key, &args, reply.as_ref(), false)
                        .await
                        .is_err()
                {
                    reply = Err(command_error(
                        Reason::UnknownOutcome,
                        "command completed but its receipt could not be stored",
                    ));
                }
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
                reply
            }),
        );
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
            if client_settings_receipt {
                return replay_client_settings(host, entry.reply);
            }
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
    // Poll these commands while holding admission so their actor message is enqueued in
    // command order. Once the actor is waiting, other threads must not wait for it.
    if matches!(
        frame,
        Command::ChangeThread { .. } | Command::SendInput { .. }
    ) && !is_remote_control(host, &frame)
    {
        return *hand_on(
            rest,
            Box::pin(async move {
                let (answered, mut receiver) = tokio::sync::watch::channel(None);
                host.inner.in_flight.lock().expect("in flight").insert(
                    key.clone(),
                    InFlight {
                        args: args.clone(),
                        reply: receiver.clone(),
                    },
                );
                let mut task = build_change_or_send_task(
                    host.clone(),
                    frame,
                    caller_run,
                    arrived,
                    conn_id,
                    conn_alive.clone(),
                    restrict_workspace,
                );
                let first = futures_util::poll!(task.as_mut());
                if let std::task::Poll::Ready(executed) = first {
                    let reply = remember(host, key.clone(), args, executed, false, false);
                    let mut finish = FinishInFlight {
                        host,
                        key: &key,
                        answered: Some(answered),
                        issue_write: false,
                        persist_unknown_on_drop: false,
                        unknown_on_drop: true,
                    };
                    finish.answer(reply.clone());
                    return reply;
                }
                let owned_host = host.clone();
                let task_key = key.clone();
                {
                    let _sessions = host.inner.sessions.lock().expect("sessions");
                    if host.is_shutting_down() {
                        let mut finish = FinishInFlight {
                            host,
                            key: &key,
                            answered: Some(answered),
                            issue_write: false,
                            persist_unknown_on_drop: false,
                            unknown_on_drop: true,
                        };
                        let reply = Err(command_error(
                            Reason::UnknownOutcome,
                            "host is shutting down",
                        ));
                        finish.answer(reply.clone());
                        return reply;
                    }
                    let task = spawn_change_or_send_task(
                        owned_host,
                        task_key,
                        args,
                        command_label,
                        change_fence,
                        answered,
                        task,
                    );
                    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
                    tasks.retain(|task| !task.is_finished());
                    tasks.push(task);
                }
                drop(guard);
                match receiver.wait_for(Option::is_some).await {
                    Ok(reply) => reply.clone().expect("checked"),
                    Err(_) => Err(command_error(
                        Reason::UnknownOutcome,
                        "thread command stopped",
                    )),
                }
            }),
        );
    }
    // A take over is state-free and repeatable (lane P3-V stage 0): the key is reserved with its
    // arguments for conflict checks, but the reply is never replayed, so each call checks the
    // request again (a repeat after it closed says so).
    // create_phone_invite keeps no secret for a replay (lane C P1 on bf038bb): the key is reserved with the fixed
    // invite_already_created refusal BEFORE the invite is made, so a repeat, concurrent or later, gets that refusal
    // and never the QR; only this first call answers the QR. A refusal from making the invite replaces the
    // reservation (passing ones rerun).
    let invite_early = matches!(frame, Command::MachineInviteCreate { .. })
        || (matches!(frame, Command::CreatePhoneInvite { .. })
            && host.inner.mesh.phones().get().is_some());
    if invite_early {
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
        let refused = match frame {
            Command::CreatePhoneInvite { .. } => {
                if let Some(phones) = host.inner.mesh.phones().get().cloned() {
                    match phones.create_invite().await {
                        Ok(invite) => {
                            tracing::info!(invite = %invite.invite_id, "phone invite made for the local UI");
                            return Ok(CommandValue {
                                phone_invite: Some(invite),
                                ..CommandValue::default()
                            });
                        }
                        Err(e) => invite_refusal(e),
                    }
                } else {
                    Refused::passing(
                        Reason::NotAvailable,
                        "phones are not available on this host",
                    )
                }
            }
            Command::MachineInviteCreate { .. } => {
                match crate::machine_invite::create_invite(&host.inner.opts.data_dir).await {
                    Ok(invite) => {
                        return Ok(CommandValue {
                            machine_invite: Some(Box::new(invite)),
                            ..CommandValue::default()
                        });
                    }
                    Err(crate::machine_invite::MachineInviteError::Unavailable(m)) => {
                        Refused::passing(Reason::NotAvailable, m)
                    }
                    Err(crate::machine_invite::MachineInviteError::Refused(m)) => {
                        command_error(Reason::InvalidRequest, m).into()
                    }
                }
            }
            _ => unreachable!(),
        };
        let _guard = host.inner.command_lock.lock(command_label).await;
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
        let thread_id = thread_id.clone();
        let request_id = request_id.clone();
        {
            let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
            // Only a new reservation may evict: an identical repeat never changes eviction order
            // beyond the LRU touch above. Reserve before releasing command_lock so a concurrent
            // call with the same key and different arguments is still refused as a conflict.
            dedupe.insert_if_absent(
                key,
                DedupeEntry {
                    args: Some(args),
                    rebuilt: None,
                    reply: Err(command_error(
                        Reason::NotAvailable,
                        "handoff take over reservation",
                    )),
                    rerun: true,
                },
            );
        }
        drop(guard);
        return handoff_take_over(host, &thread_id, &request_id).await;
    }
    // Reserve uncertain outcomes durably before any Git or forge mutation.
    if git_receipt || pr_write || client_settings_receipt {
        let key_host = host.clone();
        let keys = tokio::task::spawn_blocking(move || key_host.keys())
            .await
            .map_err(|_| {
                command_error(Reason::NotAvailable, "command receipt store unavailable")
            })?;
        if git_receipt || client_settings_receipt {
            let reserved = if client_settings_receipt {
                crate::core::command_receipts::reserve_client_settings(&keys, &key, &args).await
            } else if pull_receipt {
                crate::core::command_receipts::reserve_git_pull(&keys, &key, &args).await
            } else {
                crate::core::command_receipts::reserve_checkout(&keys, &key, &args).await
            };
            match reserved.map_err(|_| {
                command_error(Reason::NotAvailable, "command receipt store unavailable")
            })? {
                crate::core::command_receipts::CheckoutReservation::Fresh => {}
                crate::core::command_receipts::CheckoutReservation::Conflict => {
                    return Err(command_error(
                        Reason::IdempotencyConflict,
                        "clientRequestId was already used with different arguments",
                    ));
                }
                crate::core::command_receipts::CheckoutReservation::Replay(reply) => return *reply,
            }
        } else {
            match crate::core::command_receipts::reserve_pr_write(&keys, &key, &args).await {
                Ok(None) => {}
                Ok(Some(crate::core::command_receipts::Found::Conflict)) => {
                    return Err(command_error(
                        Reason::IdempotencyConflict,
                        "clientRequestId was already used with different arguments",
                    ));
                }
                Ok(Some(crate::core::command_receipts::Found::Replay(reply))) => return *reply,
                Err(()) => {
                    return Err(command_error(
                        Reason::NotAvailable,
                        "command receipt store unavailable",
                    ));
                }
            }
        }
    }
    // External work runs outside the lock so other commands can proceed.
    if matches!(frame, Command::GitRunAction { .. })
        && !crate::forge::git_actions::progress::admission_allowed()
    {
        return Err(command_error(
            Reason::NotAllowed,
            "peer authorization revoked before command admission",
        ));
    }
    let remote_control = is_remote_control(host, &frame);
    let unlocked = remote_control
        || matches!(
            frame,
            Command::FleetUpdateCheck { .. }
            | Command::IdentityRead { .. }
            | Command::IdentitySet { .. }
            // Commits through the Pool record's leader (a quorum round trip): never under the command lock.
            | Command::PoolPrimarySet { .. }
            // Reads Tailscale, Pen (up to 5 s) and probes devices (1.5 s each): never under the command lock.
            | Command::TailnetPeersList { .. }
            // A code join waits on another machine and its person (up to 10 minutes): never under the command lock.
            | Command::CodeJoinStart { .. }
            | Command::CodeJoinFinish { .. }
            | Command::CodeJoinAnswer { .. }
            | Command::AccountJoinAnswer { .. }
            | Command::MachineJoinInvite { .. }
            // Waits minutes on OpenCodex Children (P1-03.1); FleetUpdater runs one sync at a time itself.
            // lan_lease changes the in-memory switch only (docs/design/pen-lan-off.md rule 4 B).
            | Command::LanLease { .. }
            | Command::OpencodexSync { .. }
            | Command::SearchAcpRegistry { .. }
            | Command::PrepareAcpRegistryAgent { .. }
            // Starts the agent and waits up to 25 s for its session/list: never under the command lock.
            | Command::ListAcpRegistrySessions { .. }
            | Command::RescanGlobalSkills { .. }
            | Command::TerminalOpenTui { .. }
            | Command::WorkspaceWriteFile { .. }
            | Command::GetTurnItem { .. }
            | Command::CreateAssetUrl { .. }
            // Waits up to stop_agents_wait for runs to end: never under the command lock.
            | Command::StopAgents { .. }
            // git, a snapshot and a folder move (P5-W): never under the command lock.
            | Command::RemoveWorktree { .. }
            | Command::CleanWorktreeBuildArtifacts { .. }
            | Command::RestoreThreadWorkspace { .. }
            | Command::HandoffWorktree { .. }
            | Command::ChangeThreadWorkspace { .. }
            | Command::RevertCheckpoint { .. }
            // Local Git commit/push/create-PR & branch ops (P3-G): serialized per-repo, never under the command lock.
            | Command::GitRunAction { .. }
            | Command::GitPull { .. }
            | Command::IssueWrite { .. }
            | Command::PullRequestRunAction { .. }
            | Command::PullRequestUpdate { .. }
            | Command::PullRequestComment { .. }
            | Command::PullRequestUpdateComment { .. }
            | Command::PullRequestSubmitReview { .. }
            | Command::PullRequestReplyThread { .. }
            | Command::PullRequestSetThreadResolution { .. }
            | Command::PullRequestSetReaction { .. }
            | Command::PullRequestSetFileViewed { .. }
            | Command::PullRequestRequestReviewers { .. }
            | Command::PullRequestSetLabels { .. }
            | Command::PullRequestSetMilestone { .. }
            | Command::PullRequestSetAssignees { .. }
            | Command::GitCreateBranch { .. }
            | Command::GitCheckoutBranch { .. }
            | Command::GitPreparePullRequestThread { .. }
            | Command::GitInit { .. }
            | Command::GitApplyPatch { .. }
            | Command::PublishRepository { .. }
            | Command::GitDeleteBranch { .. }
            | Command::LinkThreadPullRequest { .. }
            | Command::UnlinkThreadPullRequest { .. }
            | Command::WatchThreadPullRequest { .. }
            | Command::RunStorageCleanup { .. }
            | Command::RespondWorktreeCleanupPreview { .. }
            // Downloads and verifies the pinned driver (up to minutes on a slow link); the install
            // runs one at a time on its own lock, never under the command lock.
            | Command::ComputerUseInstallDriver { .. }
            // Pen 2 remote machine open/interest may dial a remote peer: never under the command lock.
            | Command::OpenMachine { .. }
            | Command::RetryMachine { .. }
            | Command::SetMachineInterest { .. }
            | Command::SetMachineEnabled { .. }
            | Command::StartThread { machine: Some(_), .. }
        );
    let (guard, answered) = if alongside {
        // Not registered: the first call's entry stays the one repeats see.
        drop(guard);
        (None, None)
    } else if unlocked {
        if matches!(
            frame,
            Command::StartThread {
                machine: Some(_),
                ..
            }
        ) {
            reserve_remote_start(host, &key, &args);
        }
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
    *hand_on(
        rest,
        Box::pin(async move {
            let _change_fence = change_fence;
            // Answered even when this caller goes away mid-run, so a waiting repeat never hangs.
            let issue_mutation =
                matches!(&frame, Command::IssueWrite { input, .. } if input.is_mutation());
            let mut finish = FinishInFlight {
                host,
                key: &key,
                answered,
                issue_write: issue_mutation,
                persist_unknown_on_drop: issue_mutation
                    || matches!(
                        &frame,
                        Command::PullRequestRunAction { .. }
                            // A dropped caller leaves the removal running under its lease (P5-09).
                            | Command::CleanWorktreeBuildArtifacts { .. }
                            | Command::PullRequestUpdate { .. }
                            | Command::PullRequestComment { .. }
                            | Command::PullRequestUpdateComment { .. }
                            | Command::PullRequestSubmitReview { .. }
                            | Command::PullRequestReplyThread { .. }
                            | Command::PullRequestSetThreadResolution { .. }
                            | Command::PullRequestSetReaction { .. }
                            | Command::PullRequestSetFileViewed { .. }
                            | Command::PullRequestRequestReviewers { .. }
                            | Command::PullRequestSetLabels { .. }
                            | Command::PullRequestSetMilestone { .. }
                            | Command::PullRequestSetAssignees { .. }
                    ),
                unknown_on_drop: remote_control
                    || issue_mutation
                    || matches!(
                        frame,
                        Command::GitRunAction { .. }
                            | Command::PullRequestRunAction { .. }
                            | Command::PullRequestUpdate { .. }
                            | Command::PullRequestComment { .. }
                            | Command::PullRequestUpdateComment { .. }
                            | Command::PullRequestSubmitReview { .. }
                            | Command::PullRequestReplyThread { .. }
                            | Command::PullRequestSetThreadResolution { .. }
                            | Command::PullRequestSetReaction { .. }
                            | Command::PullRequestSetFileViewed { .. }
                            | Command::PullRequestRequestReviewers { .. }
                            | Command::PullRequestSetLabels { .. }
                            | Command::PullRequestSetMilestone { .. }
                            | Command::PullRequestSetAssignees { .. }
                            | Command::GitPull { .. }
                            | Command::GitCreateBranch { .. }
                            | Command::GitCheckoutBranch { .. }
                            | Command::GitPreparePullRequestThread { .. }
                            | Command::GitInit { .. }
                            | Command::GitApplyPatch { .. }
                            | Command::PublishRepository { .. }
                            | Command::GitDeleteBranch { .. }
                            | Command::StartThread {
                                machine: Some(_),
                                ..
                            }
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
                Command::GetTurnItem { .. }
            | Command::CreateAssetUrl { .. }
            | Command::StopAgents { .. }
            | Command::BrowseDirectory { .. }
            | Command::ListBotNotes { .. }
            | Command::ListBotProposals { .. }
            | Command::ListBotWork { .. }
            | Command::SearchAcpRegistry { .. }
            | Command::ComputerUsePermissions { .. }
            // ssh_hosts_list reads ~/.ssh again on every call (lane goat2_ssh_fleet_connect review R1 P2).
            | Command::SshHostsList { .. }
            // identity_read reads Pen and Tailscale again on every call (first run polls it after a save).
            | Command::IdentityRead { .. }
            // tailnet_peers_list reads Tailscale and asks the devices again on every call.
            | Command::TailnetPeersList { .. }
            // A code join is a live session with Pen: a repeat starts or ends that session again, never a replay.
            | Command::CodeJoinStart { .. }
            | Command::CodeJoinFinish { .. }
            // Joining with an invite token talks to Pen directly: never replay a stale result.
            | Command::MachineJoinInvite { .. }
            // A lease renewal is a fresh lease each time (rule 4 B), never a replay.
            | Command::LanLease { .. }
            );
            // MCP thread.send_attachments: the person's send_input arm, with the calling run checked by the
            // thread's actor when it admits the input (see [send_with_attachments]).
            #[cfg(any(test, feature = "test-support"))]
            if matches!(frame, Command::FleetUpdateCheck { .. }) {
                pause_test_memory(&key).await;
            }
            let executed = if remote_control && caller_run.is_none() {
                box_remote_control_command(host, frame, false).await
            } else {
                match caller_run {
                    Some(caller) if matches!(frame, Command::SendInput { .. }) => {
                        box_execute_send_for(host, frame, caller).await
                    }
                    _ => {
                        box_execute(
                            host,
                            frame,
                            arrived,
                            conn_id,
                            conn_alive.as_ref(),
                            restrict_workspace,
                        )
                        .await
                    }
                }
            };
            let _guard = match guard {
                Some(guard) => guard,
                None => host.inner.command_lock.lock(command_label).await,
            };
            let executed = if git_receipt || client_settings_receipt {
                let reply_ref = match &executed {
                    Ok(v) => Ok(v),
                    Err(r) => Err(&r.error),
                };
                let key_host = host.clone();
                let keys = tokio::task::spawn_blocking(move || key_host.keys()).await;
                let stored = match keys {
                    Ok(keys) => {
                        if client_settings_receipt {
                            crate::core::command_receipts::finish_client_settings(
                                &keys, &key, &args, reply_ref,
                            )
                            .await
                        } else if pull_receipt {
                            crate::core::command_receipts::finish_git_pull(
                                &keys, &key, &args, reply_ref,
                            )
                            .await
                        } else {
                            crate::core::command_receipts::finish_checkout(
                                &keys, &key, &args, reply_ref,
                            )
                            .await
                        }
                    }
                    Err(_) => Err(()),
                };
                if stored.is_err() {
                    Err(command_error(Reason::UnknownOutcome, if client_settings_receipt {
                "Client settings may have changed; the outcome could not be recorded. Check settings before using a new request."
            } else {
                "The Git operation may have changed the repository; its outcome could not be recorded. Check the repository before using a new request."
            }).into())
                } else {
                    executed.map_err(Refused::cached)
                }
            } else if durable && !passing_refusal(&executed) {
                let reply_ref = match &executed {
                    Ok(v) => Ok(v),
                    Err(r) => Err(&r.error),
                };
                let recorded = if pr_write {
                    let key_host = host.clone();
                    match tokio::task::spawn_blocking(move || key_host.keys()).await {
                        Ok(keys) => {
                            crate::core::command_receipts::finish_pr_write(
                                &keys, &key, &args, reply_ref,
                            )
                            .await
                        }
                        Err(_) => Err(()),
                    }
                } else {
                    box_record_command_receipt(host, &key, &args, reply_ref, receipt_best_effort)
                        .await
                };
                if recorded.is_err() {
                    Err(command_error(
                Reason::UnknownOutcome,
                if args.get("type").and_then(Value::as_str) == Some("issue_write") {
                    "The change may have been applied. Check the issue before trying again."
                } else if pr_write {
                    "The change may have been applied. Check the pull request before trying again."
                } else {
                    "command completed but its receipt could not be stored"
                },
            )
            .into())
                } else {
                    executed
                }
            } else {
                executed
            };
            let reply = remember(host, key.clone(), args, executed, pathless_cache, read_only);
            finish.answer(reply.clone());
            reply
        }),
    )
}
