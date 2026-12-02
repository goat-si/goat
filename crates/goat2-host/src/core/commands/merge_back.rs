use goat2_contracts::{InputSource, ThreadId};
use tokio::sync::oneshot;

use crate::api::{Command, CommandError, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{Msg, NewInput};

use super::dedupe::{Executed, Refused};
use super::thread_helpers::CallerRun;

#[cfg(test)]
pub(super) static MERGE_TEST_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
pub(super) static MERGE_TEST_ADMIT_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
pub(super) static MERGE_TEST_FAIL_SETTLEMENT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

#[cfg(test)]
pub(super) struct MergeTestPause {
    pub(super) entered: tokio::sync::oneshot::Sender<()>,
    pub(super) release: tokio::sync::oneshot::Receiver<()>,
}

#[cfg(test)]
pub(super) async fn pause_test_merge(host: &Host, key: &str) -> bool {
    let pause = {
        let mut slot = MERGE_TEST_PAUSE.lock().unwrap();
        slot.remove(key)
    };
    if let Some(pause) = pause {
        let shutdown = host.inner.merge_shutdown.notified();
        tokio::pin!(shutdown);
        shutdown.as_mut().enable();
        let _ = pause.entered.send(());
        if host.is_shutting_down() {
            return false;
        }
        tokio::select! {
            _ = pause.release => {},
            _ = shutdown => return false,
        }
    }
    true
}
fn merge_rejection(code: crate::mcp::key_domains::merge_back::Rejection) -> CommandError {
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
    #[cfg(test)]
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
        mode: Some(InputMode::Followup),
        client_request_id: client_request_id.clone(),
        kind: Some(InputKind::MergeBack),
        source: Some(selected),
        request_hash: Some(digest),
        target_boundary: Some(cursor),
        caller_run,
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
            #[cfg(test)]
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
        Ok(Err(refusal)) if refusal.passing => {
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
