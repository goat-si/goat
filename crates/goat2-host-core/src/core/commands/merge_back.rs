//! Merge back: admission, the pre-lock stage and the merge itself (the locked stage stays in
//! `commands.rs`).

use super::*;

// Keep the merge-back admission future out of the common command handler's stack frame.
#[inline(never)]
pub(super) fn box_merge_back_admission<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    key: String,
    command_label: &'static str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(async move {
        let guard = host.inner.command_lock.lock(command_label).await;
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
                            persist_unknown_on_drop: false,
                            unknown_on_drop: true,
                        };
                        #[cfg(any(test, feature = "test-support"))]
                        if !pause_test_merge(&owned_host, &key).await {
                            return;
                        }
                        let executed = merge_back(&owned_host, frame, caller_run).await;
                        let _guard = owned_host.inner.command_lock.lock(command_label).await;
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
        reply.map(|mut value| {
            if deduped {
                value.deduped = Some(true);
            }
            value
        })
    })
}

#[inline(never)]
pub(super) fn box_handle_merge_back_locked<'a>(
    host: &'a Host,
    passed: Box<PreLockCommand>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(handle_merge_back_locked(host, passed))
}

pub(super) async fn handle_merge_back_inner(
    host: &Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> CommandReply {
    // Like the locked stage, a command the pre-lock stage hands on runs after its frame is gone.
    let mut rest = None;
    let pre_lock = box_handle_merge_back_pre_lock(
        host,
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
        &mut rest,
    )
    .await;
    match pre_lock {
        Ok(reply) => match rest {
            Some(rest) => rest.await,
            None => *reply,
        },
        Err(passed) => box_handle_merge_back_locked(host, passed).await,
    }
}

/// Pre-lock fast paths and guards split out from [`handle_merge_back_locked`] so commands that
/// never enter the serialized lock path (e.g. `RefreshProviders`, `MergeBack`, reads, secrets)
/// do not pay the locked path's debug stack frame.
pub(super) async fn handle_merge_back_pre_lock<'a>(
    host: &'a Host,
    mut frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
    rest: &mut Option<LockedRest<'a>>,
) -> PreLockOutcome {
    // This path does not know the sender (commands/secret_intake.rs has its own way in).
    if matches!(
        frame,
        Command::OpenSecretIntake { .. }
            | Command::AnswerSecretEnvelope { .. }
            | Command::RemoteVault { .. }
            | Command::MachineCheck { .. }
    ) || frame.is_vault()
    {
        return Ok(Box::new(Err(command_error(
            Reason::NotAvailable,
            "Secret intake is not available",
        ))));
    }
    let command_label = crate::core::command_lock::command_label(&frame);
    if caller_run.is_none()
        && let Err(error) = require_local_thread_for_command(host, &frame)
    {
        let Some(key) = frame.client_request_id() else {
            return Ok(Box::new(Err(command_error(
                Reason::InvalidRequest,
                "not a command frame",
            ))));
        };
        if key.is_empty() {
            return Ok(Box::new(Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ))));
        }
        if is_reserved_read_command(&frame)
            || matches!(
                frame,
                Command::GitStatus { .. } | Command::ThreadPullRequest { .. }
            )
        {
            if let Err(err) = host.reserve_read(key, args_of(&frame)).await {
                return Ok(Box::new(Err(err)));
            }
        } else {
            let args = dedupe_args(&frame);
            let _guard = host.inner.command_lock.lock(command_label).await;
            let conflict = || {
                command_error(
                    Reason::IdempotencyConflict,
                    "clientRequestId was already used with different arguments",
                )
            };
            if host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .get(key)
                .is_some_and(|entry| entry.args != args)
            {
                return Ok(Box::new(Err(conflict())));
            }
            let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
            if let Some(entry) = dedupe.get(key) {
                if !entry.matches(&frame, &args) {
                    return Ok(Box::new(Err(conflict())));
                }
            } else {
                dedupe.insert(
                    key.to_owned(),
                    DedupeEntry {
                        args: Some(args),
                        rebuilt: None,
                        reply: Err(error.clone()),
                        rerun: true,
                    },
                );
            }
        }
        return Ok(Box::new(Err(error)));
    }
    // refresh_providers answers within REFRESH_ANSWER_WITHIN of its arrival.
    let arrived = tokio::time::Instant::now();
    if matches!(
        frame,
        Command::StartThread {
            machine: Some(_),
            ..
        }
    ) {
        box_local_machine_start(host, &mut frame).await;
    }
    // Plan off (HostOptions::plan_mode_enabled): refuse Plan from any client; an explicit default is what every
    // current client sends and stays accepted.
    let plan_requested = match &frame {
        Command::StartThread {
            interaction_mode, ..
        }
        | Command::ChangeThread {
            interaction_mode, ..
        } => interaction_mode
            .as_ref()
            .is_some_and(|mode| !matches!(mode, goat2_contracts::ProviderInteractionMode::Default)),
        _ => false,
    };
    if plan_requested && !host.inner.opts.plan_mode_enabled {
        return Ok(Box::new(Err(command_error(
            Reason::NotAllowed,
            "Plan mode is not enabled",
        ))));
    }
    // A secret answer bypasses DedupeCache, in_flight, and command_lock completely (docs/structure/71
    // I-3): values are never serialized into dedupe args, logged, written to goat.jsonl, or echoed
    // in replies. Per-request serialization happens inside SecretRequests::answer.
    if matches!(frame, Command::AnswerSecretRequest { .. }) && is_remote_control(host, &frame) {
        return Ok(hand_on(
            rest,
            box_remote_secret_answer(host, frame, caller_run.is_some()),
        ));
    }
    frame = match box_remote_side_chat_fork(host, frame, caller_run.is_some()).await {
        Ok(reply) => return Ok(Box::new(reply)),
        Err(frame) => frame,
    };
    // ui_thread_control.mcp_apps/1: a remote thread's app request goes to its machine before the dedupe cache.
    frame = match box_remote_mcp_app_request(host, frame, caller_run.is_some()).await {
        Ok(reply) => return Ok(Box::new(reply)),
        Err(frame) => frame,
    };
    // A file of a thread on another machine (H3): that machine mints its URL, this host serves it.
    if let Command::CreateAssetUrl {
        machine: Some(machine),
        ..
    } = &frame
        && crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_some()
    {
        if caller_run.is_some() {
            return Ok(Box::new(Err(command_error(
                Reason::NotAllowed,
                "a run cannot open files of another machine",
            ))));
        }
        let machine = machine.clone();
        return Ok(Box::new(box_ui_asset_url(host, &machine, frame).await));
    }
    if let Command::AnswerSecretRequest {
        client_request_id,
        thread_id,
        request_id,
        answer,
        ..
    } = frame
    {
        let person = match secrets::NotFromRun::check(caller_run.as_ref()) {
            Ok(person) => person,
            Err(refused) => return Ok(Box::new(Err(refused))),
        };
        if client_request_id.is_empty() {
            return Ok(Box::new(Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ))));
        }
        return Ok(hand_on(
            rest,
            box_answer_secret_request(host, person, thread_id, request_id, answer),
        ));
    }
    let Some(key) = frame.client_request_id().map(str::to_owned) else {
        return Ok(Box::new(Err(command_error(
            Reason::InvalidRequest,
            "not a command frame",
        ))));
    };
    if key.is_empty() {
        return Ok(Box::new(Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ))));
    }
    if is_reserved_read_command(&frame) {
        return Ok(hand_on(rest, box_handle_read_command(host, key, frame)));
    }
    // P3-G forge & Git status reads: key reserved with arguments, every identical repeat reads afresh.
    let frame = match crate::forge::ws::take_read_frame(frame) {
        Ok(taken) => {
            if let Err(err) = crate::api::WsHost::reserve_read(host, &key, taken.args()).await {
                return Ok(Box::new(Err(err)));
            }
            return Ok(hand_on(rest, box_forge_execute_read(host, taken.request)));
        }
        Err(frame) => frame,
    };
    if matches!(frame, Command::MergeBack { .. }) {
        return Ok(hand_on(
            rest,
            box_merge_back_admission(host, frame, caller_run, key, command_label),
        ));
    }
    // refresh_providers has its own path: never the command lock (see refresh_command).
    if matches!(frame, Command::RefreshProviders { .. }) {
        return Ok(hand_on(
            rest,
            box_refresh_command(host, frame, key, arrived),
        ));
    }
    Err(Box::new(PreLockCommand {
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
        command_label,
        arrived,
        key,
    }))
}

pub(super) fn merge_rejection(
    code: crate::mcp::key_domains::merge_back::Rejection,
) -> CommandError {
    use crate::mcp::key_domains::merge_back::Rejection;
    let (reason, message) = match code {
        Rejection::InvalidSource => (Reason::ThreadNotFound, "merge source not found"),
        Rejection::InvalidTarget => (Reason::ThreadNotFound, "merge target not found"),
        Rejection::InvalidLineage => (
            Reason::NotAllowed,
            "merge source lineage does not match target",
        ),
        Rejection::InvalidRun => (Reason::StaleRun, "merge source run is stale"),
        Rejection::RunNotFound => (Reason::RunNotFound, "merge source run not found"),
        Rejection::ArchivedTarget => (Reason::NotAllowed, "merge target is archived"),
        Rejection::AdmissionRefused => (Reason::NotAllowed, "merge admission refused"),
    };
    command_error(reason, message)
}

pub(super) async fn merge_back(
    host: &Host,
    frame: Command,
    caller_run: Option<CallerRun>,
) -> Executed {
    use crate::core::fork::{merge, merge_receipt as receipt, source};
    use crate::mcp::key_domains::merge_back::{self as domain, Rejection};
    use goat2_contracts::{InputId, InputKind, InputMode, MergeBackSource};
    enum PreparationError {
        Existing(Option<Rejection>),
        Refusal(Box<CommandError>),
    }
    impl From<Option<Rejection>> for PreparationError {
        fn from(value: Option<Rejection>) -> Self {
            Self::Existing(value)
        }
    }
    let Command::MergeBack {
        client_request_id,
        thread_id,
        target_thread_id,
        run_id,
        ..
    } = frame
    else {
        unreachable!()
    };
    let unknown = || command_error(Reason::UnknownOutcome, "merge-back outcome is unknown");
    let key_host = host.clone();
    let keys = tokio::task::spawn_blocking(move || key_host.keys())
        .await
        .map_err(|_| Refused::from(unknown()))?;
    receipt::reconcile_retry(
        &keys,
        host.inner.store.clone(),
        client_request_id.clone(),
        thread_id.to_string(),
        target_thread_id.to_string(),
        run_id.as_ref().map(ToString::to_string),
        crate::thread_actions::now_ms(),
    )
    .await
    .map_err(|_| Refused::from(unknown()))?;
    let reserved = match receipt::reserve(
        &keys,
        client_request_id.clone(),
        thread_id.to_string(),
        target_thread_id.to_string(),
        run_id.as_ref().map(ToString::to_string),
        crate::thread_actions::now_ms(),
    )
    .await
    {
        Ok(receipt::ReserveResult::Fresh(row)) => row,
        Ok(receipt::ReserveResult::Conflict) => {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            )
            .into());
        }
        Ok(receipt::ReserveResult::Unknown) | Err(_) => return Err(unknown().into()),
        Ok(receipt::ReserveResult::Replay(receipt::Replay::Rejected { code })) => {
            return Err(merge_rejection(code).into());
        }
        Ok(receipt::ReserveResult::Replay(receipt::Replay::Accepted {
            target_id,
            input_id,
        })) => {
            return Ok(CommandValue {
                thread_id: Some(ThreadId::new(target_id)),
                input_id: Some(InputId::new(input_id)),
                deduped: Some(true),
                ..Default::default()
            });
        }
    };
    let store = host.inner.store.clone();
    let src = thread_id.clone();
    let dst = target_thread_id.clone();
    let run = run_id.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        let source_card = store
            .card_checked(&src)
            .map_err(|_| None)?
            .ok_or(Some(Rejection::InvalidSource))?;
        let target_card = store
            .card_checked(&dst)
            .map_err(|_| None)?
            .ok_or(Some(Rejection::InvalidTarget))?;
        if target_card.archived_at.is_some() {
            return Err(Some(Rejection::ArchivedTarget).into());
        }
        merge::validate_lineage(&source_card, &target_card)
            .map_err(|_| Some(Rejection::InvalidLineage))?;
        let source_before = store.recovery_boundary(&src).map_err(|_| None)?;
        if source_before.epoch != source_card.epoch {
            return Err(None.into());
        }
        let lines = source::read_source_lines(store.as_ref(), &src).map_err(|_| None)?;
        let source_after = store.recovery_boundary(&src).map_err(|_| None)?;
        if source_after.epoch != source_before.epoch || source_after.seq < source_before.seq {
            return Err(None.into());
        }
        let (selected, summary) = merge::prepare(
            store.as_ref(),
            &source_card,
            &target_card,
            &lines,
            run.as_ref(),
        )
        .map_err(|err| {
            if err.reason == "run_not_found" {
                PreparationError::Existing(Some(Rejection::RunNotFound))
            } else if matches!(err.reason.as_str(), "stale_run" | "not_available") {
                PreparationError::Existing(Some(Rejection::InvalidRun))
            } else if matches!(
                err.code,
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied
                    | goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition
                    | goat2_contracts::AgentSurfaceErrorCode::NotFound
                    | goat2_contracts::AgentSurfaceErrorCode::InvalidRequest
            ) {
                PreparationError::Refusal(err)
            } else {
                PreparationError::Existing(None)
            }
        })?;
        let selected = MergeBackSource {
            thread_id: selected.thread_id,
            epoch: selected.epoch.ok_or(None)?,
            seq: selected.seq,
            run_id: selected.run_id,
        };
        let cursor = store.recovery_boundary(&dst).map_err(|_| None)?;
        let boundary = merge::admission_boundary(&target_card, &cursor).map_err(|_| None)?;
        Ok::<_, PreparationError>((selected, summary, cursor, boundary))
    })
    .await;
    let (selected, summary, cursor, boundary) = match prepared {
        Ok(Ok(value)) => value,
        Ok(Err(PreparationError::Existing(Some(code)))) => {
            let error = merge_rejection(code.clone());
            if receipt::reject_reserved(&keys, reserved, code, crate::thread_actions::now_ms())
                .await
                .is_err()
            {
                return Err(unknown().into());
            }
            return Err(error.into());
        }
        Ok(Err(PreparationError::Refusal(error))) => {
            if receipt::release(&keys, reserved).await.is_err() {
                return Err(unknown().into());
            }
            return Err((*error).into());
        }
        _ => {
            // Preparation cannot send to the actor. Only this attempt's exact Reserved row
            // may be released; a failed or stale CAS leaves the outcome conservative.
            if receipt::release(&keys, reserved).await.is_err() {
                return Err(unknown().into());
            }
            return Err(
                command_error(Reason::NotAvailable, "merge preparation failed; retry").into(),
            );
        }
    };
    let Some(key_store) = keys.durable() else {
        return Err(unknown().into());
    };
    let digest = domain::digest(
        key_store,
        thread_id.as_str(),
        target_thread_id.as_str(),
        run_id.as_ref().map(|id| id.as_str()),
    );
    let admitting = receipt::admit(&keys, reserved, boundary)
        .await
        .map_err(|_| Refused::from(unknown()))?;
    #[cfg(any(test, feature = "test-support"))]
    {
        let pause = MERGE_TEST_ADMIT_PAUSE
            .lock()
            .unwrap()
            .remove(&client_request_id);
        if let Some(pause) = pause {
            let _ = pause.entered.send(());
            let _ = pause.release.await;
        }
    }
    let input = NewInput {
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: summary,
        attachments: vec![],
        context_records: vec![],
        mode: Some(InputMode::Followup),
        client_request_id: client_request_id.clone(),
        kind: Some(InputKind::MergeBack),
        source: Some(selected),
        request_hash: Some(digest),
        target_boundary: Some(cursor),
        caller_run,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    let (tx, rx) = oneshot::channel();
    if !host.send(&target_thread_id, Msg::Input(input, tx)) {
        let code = Rejection::AdmissionRefused;
        if receipt::reject_admitting(
            &keys,
            admitting,
            code.clone(),
            crate::thread_actions::now_ms(),
        )
        .await
        .is_err()
        {
            return Err(unknown().into());
        }
        return Err(merge_rejection(code).into());
    }
    match rx.await {
        Ok(Ok(ack)) => {
            #[cfg(any(test, feature = "test-support"))]
            {
                let mut fail = MERGE_TEST_FAIL_SETTLEMENT.lock().unwrap();
                if fail.remove(&client_request_id) {
                    return Err(unknown().into());
                }
            }
            receipt::accept(
                &keys,
                admitting,
                target_thread_id.to_string(),
                ack.input_id.to_string(),
                crate::thread_actions::now_ms(),
            )
            .await
            .map_err(|_| Refused::from(unknown()))?;
            Ok(CommandValue {
                thread_id: Some(target_thread_id),
                input_id: Some(ack.input_id),
                run_id: ack.run_id,
                ..Default::default()
            })
        }
        Ok(Err(refusal)) if refusal.nothing_written() => {
            if receipt::release_admitting(&keys, admitting).await.is_err() {
                return Err(unknown().into());
            }
            Err(refusal.into())
        }
        Ok(Err(refusal)) if refusal.code == Reason::NotAllowed => {
            let code = Rejection::AdmissionRefused;
            if receipt::reject_admitting(
                &keys,
                admitting,
                code.clone(),
                crate::thread_actions::now_ms(),
            )
            .await
            .is_err()
            {
                return Err(unknown().into());
            }
            Err(merge_rejection(code).into())
        }
        _ => {
            let _ = receipt::unresolved(&keys, admitting).await;
            Err(unknown().into())
        }
    }
}
