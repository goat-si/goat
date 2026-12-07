//! Host methods for replies, fork, organize and resend targets and outside client organize.

use super::*;

impl Host {
    /// `thread.send {waitForReply}`: the send's result plus `reply` for its own input, or
    /// `replyUnavailable` saying why there is none. The send stands whatever the wait does.
    pub(super) async fn attach_reply(
        &self,
        caller: &Caller,
        host: Option<String>,
        timeout_ms: Option<u64>,
        mut sent: SurfaceResult,
    ) -> SurfaceResult {
        let SurfaceResult::Ok { value, .. } = &mut sent else {
            return sent;
        };
        let thread_id = value["threadId"].as_str().map(ThreadId::new);
        let input_id = value["inputId"].as_str().map(goat2_contracts::InputId::new);
        let baseline = value["baselineSeq"].as_u64();
        let (Some(thread_id), Some(input_id), Some(baseline)) = (thread_id, input_id, baseline)
        else {
            let why = match value["baselineUnavailable"].as_str() {
                Some(reason) => format!(
                    "The message was sent, but its log position could not be read ({reason}), so there is no reply wait: read the thread with thread.read."
                ),
                None => "The machine that took the message did not return baselineSeq (it runs an older GOAT 2), so there is no reply wait: read the thread with thread.read.".to_owned(),
            };
            value["reply"] = serde_json::Value::Null;
            value["replyUnavailable"] = json!(why);
            return sent;
        };
        let wait = ThreadWaitArgs {
            thread_id,
            timeout_ms,
            host,
            run_id: None,
            until_delegated_work_settled: None,
            after_seq: Some(baseline),
            input_id: Some(input_id),
            return_reply: Some(true),
        };
        match self.thread_wait_reply(caller, wait).await {
            SurfaceResult::Ok { value: reply, .. } => value["reply"] = reply,
            SurfaceResult::Error { error } => {
                value["reply"] = serde_json::Value::Null;
                value["replyUnavailable"] = json!(error.message);
            }
            SurfaceResult::NeedsHuman { .. } => {
                value["reply"] = serde_json::Value::Null;
                value["replyUnavailable"] =
                    json!("The reply wait needs a person first: read the thread with thread.read.");
            }
        }
        sent
    }

    pub(super) fn mcp_fork_target(
        &self,
        caller: &Caller,
        id: Option<&ThreadId>,
    ) -> Result<(), Box<SurfaceError>> {
        if let Some(id) = id
            && id != &caller.thread_id
        {
            self.own_child(caller, id)
                .map_err(|r| Box::new(refusal(r)))?;
        }
        Ok(())
    }

    pub(super) fn organize_target(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(ThreadId, bool), Box<SurfaceResult>> {
        use goat2_contracts::ThreadOrganizeInput as In;
        let target = match args {
            In::Pin { thread_id, .. }
            | In::Unpin { thread_id, .. }
            | In::Snooze { thread_id, .. }
            | In::Unsnooze { thread_id, .. }
            | In::Settle { thread_id, .. }
            | In::Unsettle { thread_id, .. }
            | In::Archive { thread_id, .. }
            | In::Unarchive { thread_id, .. }
            | In::MarkUnread { thread_id, .. } => thread_id.as_ref(),
        };
        if let Some(client) = outside_client_for_caller(caller) {
            let Some(id) = target else {
                return Err(Box::new(err(
                    ErrorCode::InvalidRequest,
                    "target_required",
                    "Pass threadId: this MCP client is not running inside a GOAT thread.",
                )));
            };
            let card = self.readable_local_thread(id)?;
            if client.runtime_mode_ceiling().is_none_or(|ceiling| {
                crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode)
            }) {
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above this client token's {} mode.",
                        card.id,
                        card.engine.runtime_mode.as_str(),
                        client.mode.as_str()
                    ),
                    false,
                )));
            }
            return Ok((card.id, false));
        }
        match target {
            None => Ok((caller.thread_id.clone(), true)),
            Some(id) if *id == caller.thread_id => Ok((id.clone(), true)),
            // Its children and the threads it launched here (thread.launch), as for
            // thread.interrupt: a coordinator archives the lanes it launched.
            Some(id) => self
                .own_child_or_launch(caller, id)
                .map(|card| (card.id, false)),
        }
    }

    /// The thread a local `thread.resend` answers and the runtime mode it runs under: for an
    /// outside MCP client its token's ceiling; for a thread, any other thread on this machine
    /// whose runtime mode is not above the caller's (the local `thread.send` rule,
    /// docs/lanes/MCP-T3.md section 1).
    pub(super) fn resend_target(
        &self,
        caller: &Caller,
        target: &ThreadId,
    ) -> Result<(ThreadCard, goat2_contracts::RuntimeMode), Box<SurfaceResult>> {
        let card = self.readable_local_thread(target)?;
        let ceiling = if let Some(client) = outside_client_for_caller(caller) {
            client.runtime_mode_ceiling().ok_or_else(|| {
                Box::new(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "This tool changes the environment, and this MCP client was approved for read-only access.",
                    false,
                ))
            })?
        } else {
            if card.id == caller.thread_id {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_allowed",
                    "a thread cannot answer its own Retry or drop",
                )));
            }
            self.inner
                .store
                .card(&caller.thread_id)
                .map(|c| c.engine.runtime_mode)
                .ok_or_else(|| {
                    Box::new(err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        "caller thread not found",
                    ))
                })?
        };
        if crate::bot::routing::exceeds(&ceiling, &card.engine.runtime_mode) {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "runtime_mode_escalation_denied",
                format!(
                    "Thread {} runs in {} mode, above the caller's {} mode; nothing was changed.",
                    card.id,
                    card.engine.runtime_mode.as_str(),
                    ceiling.as_str()
                ),
                false,
            )));
        }
        Ok((card, ceiling))
    }

    /// Answers thread `id`'s pending "The engine could not start. Retry or drop?" with `choice`
    /// as `answered_by`, never when the thread runs above `ceiling` (checked in its actor). Only
    /// that hold: nothing reached the engine, so a resend is safe. A "Not sure a message reached
    /// the agent" hold stays with the person (a resend could do the work twice). Local and peer
    /// `thread.resend` both end here.
    pub(crate) async fn apply_thread_resend(
        &self,
        id: &ThreadId,
        choice: crate::api::ResendChoice,
        ceiling: goat2_contracts::RuntimeMode,
        answered_by: String,
    ) -> SurfaceResult {
        use goat2_contracts::{RequestKind, RequestOutcome};
        let Some(fold) = self.inner.store.fold(id) else {
            return err(ErrorCode::NotFound, "thread_not_found", "thread not found");
        };
        let resends: Vec<_> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .collect();
        let Some(hold) = resends
            .iter()
            .find(|r| r.summary == crate::core::actor::START_FAILED_SUMMARY)
        else {
            if !resends.is_empty() {
                return err(
                    ErrorCode::PermissionDenied,
                    "human_required",
                    format!(
                        "Thread {id} asks whether to resend a message that may already have reached its agent; only the person resends or drops that."
                    ),
                );
            }
            return err(
                ErrorCode::FailedPrecondition,
                "no_pending_resend",
                format!(
                    "Thread {id} has no pending \"The engine could not start. Retry or drop?\"; nothing was changed."
                ),
            );
        };
        let request_id = hold.request_id.clone();
        let run_id = hold.run_id.clone();
        let resolution = crate::core::actor::Resolution {
            request_id: request_id.clone(),
            outcome: match choice {
                crate::api::ResendChoice::Resend => RequestOutcome::Resend,
                crate::api::ResendChoice::Drop => RequestOutcome::Dropped,
            },
            option_id: None,
            text: Some(clamp_chars(
                &format!("{} by {answered_by}", choice.as_str()),
                goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
            )),
            answers: None,
            answered_by: Some(answered_by),
        };
        match ask(self, id, |tx| {
            Msg::ResolveWithCeiling(resolution, ceiling, tx)
        })
        .await
        {
            Ok(()) => SurfaceResult::ok(json!({
                "threadId": id,
                "choice": choice.as_str(),
                "requestId": request_id,
                "runId": run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }

    /// An archived thread asks nobody to resend any more: every open Retry or drop of thread `id`
    /// is dropped (its held messages are discarded), recorded as dropped by `by`, each only
    /// while the thread's runtime mode is within `ceiling` (checked in its actor, as the archive
    /// was): a raise between the archive and the drop leaves the hold for the person.
    pub(crate) async fn drop_resends_on_archive(
        &self,
        id: &ThreadId,
        by: &str,
        ceiling: goat2_contracts::RuntimeMode,
    ) {
        use goat2_contracts::{RequestKind, RequestOutcome};
        // The side chats the archive took along are archived too.
        let mut threads = vec![id.clone()];
        threads.extend(
            self.inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id) && side.archived_at.is_some())
                .map(|side| side.id),
        );
        for thread in threads {
            let Some(fold) = self.inner.store.fold(&thread) else {
                continue;
            };
            for hold in fold
                .open_requests
                .into_iter()
                .filter(|r| r.kind == RequestKind::Resend)
            {
                let resolution = crate::core::actor::Resolution {
                    request_id: hold.request_id,
                    outcome: RequestOutcome::Dropped,
                    option_id: None,
                    text: Some(clamp_chars(
                        &format!("dropped: the thread was archived by {by}"),
                        goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS,
                    )),
                    answers: None,
                    answered_by: Some(by.to_owned()),
                };
                if let Err(refusal) = ask(self, &thread, |tx| {
                    Msg::ResolveWithCeiling(resolution, ceiling.clone(), tx)
                })
                .await
                {
                    tracing::warn!(target: "goat2_host_core::core::mcp_ops", thread = %thread, reason = %refusal.message, "an archived thread's Retry or drop stayed open");
                }
            }
        }
    }

    /// Who a thread's MCP call acts as, in the words the thread's log keeps.
    pub(crate) fn caller_label(&self, caller: &Caller) -> String {
        if outside_client_for_caller(caller).is_some() {
            return "an MCP client".to_owned();
        }
        self.inner
            .store
            .card(&caller.thread_id)
            .map(|c| format!("thread \"{}\" ({})", c.title, c.id))
            .unwrap_or_else(|| format!("thread {}", caller.thread_id))
    }

    /// Atomically applies an outside client's `pin` / `unpin` / `archive` / `unarchive` action
    /// under the target thread's card write lock (`append_decided`) so a concurrent runtime-mode
    /// raise can never race past the client's ceiling. A peer's `thread.organize` with `host`
    /// runs here too, under the caller's ceiling (remote_dispatch `handle_remote_organize`).
    pub(crate) fn apply_outside_client_organize(
        &self,
        id: &ThreadId,
        action: goat2_contracts::ThreadOrganizeInput,
        ceiling: &goat2_contracts::RuntimeMode,
    ) -> SurfaceResult {
        use goat2_contracts::ThreadOrganizeInput as In;
        let is_unarchive = matches!(action, In::Unarchive { .. });
        if is_unarchive
            && crate::bot::registry::bot_of_thread(self, id)
                .is_some_and(|b| b.archived_at.is_some())
        {
            return err(
                ErrorCode::PermissionDenied,
                "not_allowed",
                "restore the bot before unarchiving its session thread",
            );
        }
        // An archive or unarchive of a main thread also changes its side chats, which are threads
        // with their own runtime mode: each one the cascade would change must be within the ceiling
        // too, or nothing is changed. The cascade checks each again under its own card lock.
        if matches!(action, In::Archive { .. } | In::Unarchive { .. })
            && let Some(main) = self.inner.store.card(id)
            && main.side_chat_of.is_none()
        {
            let archiving = matches!(action, In::Archive { .. });
            if let Some(side) = self.inner.store.cards().into_iter().find(|side| {
                side.side_chat_of.as_ref() == Some(id)
                    && if archiving {
                        side.archived_at.is_none()
                    } else {
                        main.archived_at.is_some() && side.archived_at == main.archived_at
                    }
                    && crate::bot::routing::exceeds(ceiling, &side.engine.runtime_mode)
            }) {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Side chat {} of thread {} runs in {} mode, above caller ceiling {}; nothing was changed.",
                        side.id,
                        id,
                        side.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                    false,
                );
            }
        }
        let mut refused: Option<SurfaceResult> = None;
        let mut noop = false;
        let mut archive_side_chats: Option<(bool, Option<String>)> = None;
        let written = self.append_decided(id, |card| {
            if crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode) {
                refused = Some(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "runtime_mode_escalation_denied",
                    format!(
                        "Thread {} runs in {} mode, above caller ceiling {}.",
                        card.id,
                        card.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                    false,
                ));
                return Vec::new();
            }
            match &action {
                In::Pin { .. } => {
                    if card.archived_at.is_some() {
                        refused = Some(err(
                            ErrorCode::InvalidRequest,
                            "invalid_request",
                            format!("Thread {} is archived.", card.id),
                        ));
                        return Vec::new();
                    }
                    match crate::thread_actions::pin_change(
                        card,
                        None,
                        crate::thread_actions::now_ms(),
                    ) {
                        Some(change) => vec![LogEvent::ThreadChanged(Box::new(change))],
                        None => {
                            noop = true;
                            Vec::new()
                        }
                    }
                }
                In::Unpin { .. } => {
                    if card.pinned_at.is_none() && card.pin_order_key.is_none() {
                        noop = true;
                        return Vec::new();
                    }
                    vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            pinned_at: Some(None),
                            pin_order_key: Some(None),
                            ..Default::default()
                        },
                    ))]
                }
                In::Archive { .. } | In::Unarchive { .. } => {
                    let archived = matches!(action, In::Archive { .. });
                    if card.archived_at.is_some() == archived {
                        noop = true;
                        return Vec::new();
                    }
                    let stamp = if archived {
                        if card.side_chat_of.is_some() {
                            Some(crate::util::now_rfc3339())
                        } else {
                            let at = chrono::Utc::now()
                                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
                            archive_side_chats = Some((true, Some(at.clone())));
                            Some(at)
                        }
                    } else {
                        if card.side_chat_of.is_none() {
                            archive_side_chats = Some((false, card.archived_at.clone()));
                        }
                        None
                    };
                    vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            archived_at: Some(stamp),
                            ..Default::default()
                        },
                    ))]
                }
                _ => unreachable!(
                    "only Pin/Unpin/Archive/Unarchive reach apply_outside_client_organize"
                ),
            }
        });
        if let Some(error) = refused {
            return error;
        }
        if let Err(error) = written {
            return internal(error);
        }
        // An archive closes the thread's terminals and releases its devices, as a person's archive
        // does (commands `archive_thread`); a cascade closes its side chats' too.
        let mut closed: Vec<ThreadId> = Vec::new();
        if !noop && matches!(action, In::Archive { .. }) {
            closed.push(id.clone());
        }
        if !noop && let Some((archived, stamp)) = archive_side_chats {
            let sides: Vec<ThreadCard> = self
                .inner
                .store
                .cards()
                .into_iter()
                .filter(|side| side.side_chat_of.as_ref() == Some(id))
                .collect();
            if archived {
                if let Some(at) = stamp {
                    for side in sides {
                        // A side chat raised above the ceiling since the check is left alone.
                        let appended = self.append_decided(&side.id, |card| {
                            if card.archived_at.is_some()
                                || crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                            {
                                return Vec::new();
                            }
                            vec![LogEvent::ThreadChanged(Box::new(
                                goat2_contracts::ThreadChanged {
                                    archived_at: Some(Some(at.clone())),
                                    ..Default::default()
                                },
                            ))]
                        });
                        if matches!(appended, Ok(Some(_))) {
                            closed.push(side.id);
                        }
                    }
                }
            } else if let Some(at) = stamp {
                for side in sides {
                    let _ = self.append_decided(&side.id, |card| {
                        if card.archived_at.as_ref() != Some(&at)
                            || crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode)
                        {
                            return Vec::new();
                        }
                        vec![LogEvent::ThreadChanged(Box::new(
                            goat2_contracts::ThreadChanged {
                                archived_at: Some(None),
                                ..Default::default()
                            },
                        ))]
                    });
                }
            }
        }
        crate::core::commands::spawn_release_thread_devices(self, closed.clone());
        crate::core::commands::spawn_close_thread_terminals(self, closed);
        match self.inner.store.card(id) {
            Some(card) => SurfaceResult::ok(json!({ "sequence": card.applied_seq })),
            None => err(ErrorCode::NotFound, "thread_not_found", "thread not found"),
        }
    }
}
