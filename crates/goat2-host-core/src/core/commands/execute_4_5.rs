//! Command parts 4 and 5 of `execute_part`, with escalation requests.

use super::*;

#[inline(never)]
pub(super) async fn retire_stale_escalation(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &RequestId,
) -> Result<(), Refused> {
    let expired = host.inner.store.fold(thread_id).is_some_and(|fold| {
        fold.open_requests
            .iter()
            .any(|request| request.request_id == *request_id && crate::bot::asks::expired(request))
    });
    let resolution = Resolution {
        request_id: request_id.clone(),
        outcome: if expired {
            goat2_contracts::RequestOutcome::Expired
        } else {
            goat2_contracts::RequestOutcome::Cancel
        },
        option_id: None,
        text: Some("The message policy changed or the approval expired.".into()),
        answers: None,
        answered_by: None,
    };
    ask(host, thread_id, |tx| Msg::ResolveEscalation(resolution, tx)).await?;
    if let Ok(pending) = crate::bot::escalation::load(host, request_id) {
        host.bot_runtime().approval_refused(host, &pending.digest);
    }
    crate::bot::escalation::remove(host, request_id)
        .map_err(|_| command_error(Reason::Internal, "could not remove stale approval"))?;
    Ok(())
}

#[inline(never)]
pub(super) async fn resolve_escalation_request(
    host: &Host,
    thread_id: ThreadId,
    resolution: Resolution,
    local_person: bool,
) -> Executed {
    if !local_person {
        return Err(command_error(
            Reason::NotAllowed,
            "this approval requires a person in the local app",
        )
        .into());
    }
    let _approval_lock = crate::bot::escalation::transaction().await;
    let request_id = resolution.request_id.clone();
    let pending = crate::bot::escalation::load(host, &request_id).map_err(|_| {
        command_error(
            Reason::NotAllowed,
            "the pending escalation is unavailable or has expired",
        )
    })?;
    if pending.sender != thread_id {
        return Err(command_error(Reason::NotAllowed, "approval belongs to another thread").into());
    }
    if !matches!(
        resolution.outcome,
        goat2_contracts::RequestOutcome::Accept
            | goat2_contracts::RequestOutcome::Decline
            | goat2_contracts::RequestOutcome::Cancel
    ) {
        return Err(command_error(
            Reason::InvalidRequest,
            "choose approve or decline for this message",
        )
        .into());
    }
    let open = host.inner.store.fold(&thread_id).is_some_and(|fold| {
        fold.open_requests.iter().any(|request| {
            request.request_id == request_id
                && request.kind == goat2_contracts::RequestKind::Approval
                && request.origin == Some(goat2_contracts::RequestOrigin::Engine)
        })
    });
    if !open {
        return Err(command_error(Reason::NotAllowed, "this approval is no longer open").into());
    }
    if resolution.outcome == goat2_contracts::RequestOutcome::Accept {
        if !crate::bot::escalation::valid_now(host, &pending) {
            Box::pin(retire_stale_escalation(host, &thread_id, &request_id)).await?;
            return Err(command_error(
                Reason::NotAllowed,
                "the approved policy changed or the request expired; a new approval is required",
            )
            .into());
        }
        let input = crate::core::actor::NewInput {
            caller_run: None,
            from: goat2_contracts::InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(pending.sender.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            text: pending.text.clone(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: crate::core::actor::agent_send_mode(pending.mode.clone()),
            client_request_id: format!("approved-escalation:{}", pending.digest),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        };
        // Between bots it takes its place in their exchange, which may have reached a limit or been stopped since.
        let ticket = match host.bot_runtime().approved_hand_off(host, &pending) {
            Ok(ticket) => ticket,
            Err(refusal) => {
                let why = match refusal {
                    crate::api::SurfaceResult::Error { error } => error.message,
                    _ => "the message cannot be sent".to_owned(),
                };
                return Err(command_error(Reason::NotAllowed, why).into());
            }
        };
        let grant = crate::bot::escalation::grant(&pending.digest);
        let admitted = ask(host, &pending.recipient, |tx| {
            Msg::ApprovedInput(
                Box::new(crate::core::actor::ApprovedDelivery {
                    input,
                    pending: Box::new(pending.clone()),
                    grant,
                }),
                tx,
            )
        })
        .await;
        if let (Ok(ack), Some(ticket)) = (&admitted, ticket) {
            ticket.sent(&ack.input_id);
        }
        if let Err(error) = admitted {
            if !crate::bot::escalation::valid_now(host, &pending) {
                Box::pin(retire_stale_escalation(host, &thread_id, &request_id)).await?;
                return Err(command_error(Reason::NotAllowed, "the approved policy changed or the request expired; a new approval is required").into());
            }
            return Err(error.into());
        }
    }
    let refused = resolution.outcome != goat2_contracts::RequestOutcome::Accept;
    ask(host, &thread_id, |tx| {
        Msg::ResolveEscalation(resolution, tx)
    })
    .await?;
    if refused {
        host.bot_runtime().approval_refused(host, &pending.digest);
    }
    crate::bot::escalation::remove(host, &request_id).map_err(|_| {
        command_error(
            Reason::Internal,
            "approval resolved but pending message cleanup failed",
        )
    })?;
    Ok(CommandValue {
        request_id: Some(request_id),
        ..thread_value(&thread_id)
    })
}

#[allow(unused_variables)]
pub(super) async fn execute_4(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    local_person: bool,
    phone_person: bool,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // Lane W2-B12: a typed "yes"/"no" answers the one approval card the person sees.
        Command::SendChatApproval {
            thread_id,
            text,
            chat_approval_binding: binding,
            ..
        } => {
            let request_id = Some(binding.request_id.clone());
            let cmd = goat2_host_ports::core::chat_approval::command(
                text,
                binding,
                local_person,
                phone_person,
            );
            ask(host, &thread_id, |tx| Msg::ChatApproval(Box::new(cmd), tx)).await?;
            Ok(CommandValue {
                request_id,
                ..thread_value(&thread_id)
            })
        }
        Command::ResolveRequest {
            thread_id,
            request_id,
            outcome,
            text,
            answers,
            option_id,
            ..
        } => {
            if crate::bot::escalation::is_request(&request_id) {
                let resolution = Resolution {
                    request_id,
                    outcome,
                    option_id,
                    text,
                    answers,
                    answered_by: None,
                };
                return Box::pin(resolve_escalation_request(
                    host,
                    thread_id,
                    resolution,
                    local_person,
                ))
                .await;
            }
            let resolution = Resolution {
                request_id: request_id.clone(),
                outcome,
                option_id,
                text,
                answers,
                answered_by: None,
            };
            // A phone authentication wait answered here acts on the phone as the Device panel does.
            // Resume acts first and refuses while it cannot apply, so the request stays visible.
            let phone = store.fold(&thread_id).and_then(|fold| {
                fold.open_requests
                    .iter()
                    .find(|r| r.request_id == request_id)
                    .and_then(crate::core::phone_wait_auth::phone_device)
                    .map(str::to_owned)
            });
            let answered = resolution.outcome.clone();
            if let Some(device_id) = &phone {
                crate::core::phone_wait_auth::before_person_resolves(
                    host, &thread_id, device_id, &answered,
                )
                .await
                .map_err(|message| command_error(Reason::NotAllowed, message))?;
            }
            match ask(host, &thread_id, |tx| Msg::Resolve(resolution, tx)).await {
                Ok(()) => {}
                // The resume just ended the wait and the host closed the request first: done.
                Err(refusal)
                    if phone.is_some()
                        && answered == goat2_contracts::RequestOutcome::Accept
                        && refusal.code == Reason::RequestNotFound => {}
                Err(refusal) => return Err(refusal.into()),
            }
            if let Some(device_id) = phone {
                crate::core::phone_wait_auth::after_person_resolved(
                    host, &thread_id, &device_id, &answered,
                )
                .await;
            }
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
            let receipt = host
                .delete_idle_thread_maybe_receipt(&thread_id, Default::default())
                .await?;
            Ok(CommandValue {
                thread_id: Some(thread_id),
                delete_receipt: receipt.map(|r| Box::new(r.to_wire())),
                ..CommandValue::default()
            })
        }
        Command::ListDeleteReceipts { .. } => {
            let receipts = host.list_active_delete_receipts().await?;
            Ok(CommandValue {
                delete_receipts: Some(Box::new(
                    receipts.into_iter().map(|r| r.to_wire()).collect(),
                )),
                ..CommandValue::default()
            })
        }
        Command::RestoreDeletedThread { receipt_id, .. } => {
            let card = host.restore_deleted_thread(&receipt_id).await?;
            Ok(thread_value(&card.id))
        }
        Command::PurgeDeleteReceipt { receipt_id, .. } => {
            host.purge_delete_receipt(&receipt_id).await?;
            Ok(CommandValue {
                purged_delete_receipt_id: Some(Box::new(receipt_id)),
                ..CommandValue::default()
            })
        }
        Command::SetThreadParent {
            thread_id,
            parent_thread_id,
            detach,
            ..
        } => {
            if detach == Some(true) {
                if parent_thread_id.is_some() {
                    let why = "detach takes a null parentThreadId";
                    return Err(command_error(Reason::InvalidRequest, why).into());
                }
                host.detach_thread(&thread_id, None).await?;
            } else {
                host.commit_display_parent(&thread_id, parent_thread_id.as_ref(), None, None)?;
            }
            Ok(thread_value(&thread_id))
        }
        Command::SetThreadProject {
            thread_id,
            project_id,
            ..
        } => {
            Box::pin(host.set_thread_project(&thread_id, project_id.as_ref(), None)).await?;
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
            interaction_mode,
            follow_up_mode,
            ..
        } => {
            if let Some(sel) = &model_selection {
                goat2_host_ports::control::settings::check_provider_allowed_cmd(
                    &host.inner.providers,
                    sel.instance_id.as_str(),
                )?;
            }
            let plan_requested = matches!(
                interaction_mode,
                Some(goat2_contracts::ProviderInteractionMode::Plan)
            );
            if host.inner.opts.plan_mode_enabled
                && (plan_requested
                    || (model_selection.is_some()
                        && interaction_mode.is_none()
                        && host.is_thread_in_plan_mode(&thread_id)))
            {
                let provider = model_selection
                    .as_ref()
                    .map(|s| s.instance_id.clone())
                    .or_else(|| {
                        store
                            .card(&thread_id)
                            .map(|card| card.engine.provider_instance_id)
                    });
                let support = provider.as_ref().map(|id| {
                    host.inner
                        .providers
                        .instance_plan_mode_now(id, host.inner.opts.plan_mode_enabled)
                });
                if support.as_ref().is_none_or(|support| !support.supported) {
                    return Err(command_error(
                        Reason::NotAllowed,
                        support
                            .as_ref()
                            .and_then(|support| support.reason.as_deref())
                            .unwrap_or("the selected provider does not support Plan mode"),
                    )
                    .into());
                }
            }
            // Validate and sanitize against one catalog snapshot before any writes.
            let model_selection = match (model_selection, store.card(&thread_id)) {
                (Some(selection), Some(card)) => Some(
                    crate::bot::model_policy::explicit_pick(
                        host,
                        &selection,
                        selection.instance_id != card.engine.provider_instance_id,
                    )
                    .map_err(|unavailable| {
                        Refused::passing_error(crate::bot::model_policy::command_refusal(
                            &unavailable,
                        ))
                    })?,
                ),
                (selection, _) => selection,
            };
            // Bot threads share one unified cross-provider switching path with `update_bot`
            // (unstarted move, idle handoff, deferred switch while running, option sanitization).
            // A bot's chat tab (#4246) keeps its own provider and model: it takes the thread path
            // below and never changes the bot's default, but an archived bot refuses it too.
            if crate::bot::registry::bot_of_thread(host, &thread_id)
                .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before changing its settings",
                )
                .into());
            }
            if let Some(bot) = crate::bot::registry::primary_bot_of_thread(host, &thread_id) {
                if bot.archived_at.is_some() {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "this bot is archived; restore it before changing its settings",
                    )
                    .into());
                }
                // The bot's backup models must still fit its new model (consent is per provider),
                // checked before anything is written.
                if let Some(selection) = &model_selection
                    && let Err(why) = goat2_contracts::validate_approved_fallbacks(
                        selection,
                        &bot.approved_fallbacks,
                    )
                {
                    return Err(Refused::passing_error(command_error(
                        Reason::InvalidRequest,
                        crate::bot::commands::backups_refused(&why),
                    )));
                }
                if interaction_mode.is_some() {
                    change(
                        host,
                        &thread_id,
                        ThreadChanged {
                            interaction_mode: interaction_mode.clone(),
                            ..Default::default()
                        },
                    )?;
                    if let Some(desk) = host.cua_desk() {
                        desk.bump_live_frames();
                    }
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
                    crate::bot::commands::check_bot_runtime_mode(runtime_mode.as_ref())
                        .map_err(Refused::from)?;
                    let picked = runtime_mode.is_some();
                    let runtime_changed = runtime_mode.is_some();
                    change_maybe_serialized(
                        host,
                        &thread_id,
                        ThreadChanged {
                            runtime_mode,
                            follow_up_mode,
                            ..Default::default()
                        },
                    )
                    .await?;
                    if runtime_changed && let Some(desk) = host.cua_desk() {
                        desk.bump_live_frames();
                    }
                    // The bot chat's runtime mode picker sets the bot's own default too, as its
                    // model picker does (#4407), so Settings and the profile show what the thread runs.
                    if picked {
                        crate::bot::registry::update_bot(host, &bot.bot_id, |b| {
                            b.runtime_mode = crate::bot::commands::thread_runtime_mode(
                                host,
                                &b.session_thread_id,
                            )
                        })
                        .map_err(store_error)?;
                    }
                }
                if let Some(selection) = applied {
                    #[cfg(any(test, feature = "test-support"))]
                    pause_test_memory(&format!("bot-profile-pause:{thread_id}")).await;
                    // The person's pick, even when it equals the host's own (no silent move).
                    crate::bot::registry::update_bot_selecting(host, &bot.bot_id, true, |b| {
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
                if interaction_mode.is_some() {
                    change(
                        host,
                        &thread_id,
                        ThreadChanged {
                            interaction_mode: interaction_mode.clone(),
                            ..Default::default()
                        },
                    )?;
                    if let Some(desk) = host.cua_desk() {
                        desk.bump_live_frames();
                    }
                }
                let runtime_changed = runtime_mode.is_some();
                ask(host, &thread_id, |reply| Msg::SwitchProvider {
                    selection: selection.clone(),
                    defer_if_busy: false,
                    runtime_mode,
                    follow_up_mode,
                    reply,
                })
                .await?;
                if runtime_changed && let Some(desk) = host.cua_desk() {
                    desk.bump_live_frames();
                }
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
            let mode_changed = runtime_mode.is_some() || interaction_mode.is_some();
            let reply = change_maybe_serialized(
                host,
                &thread_id,
                ThreadChanged {
                    model_selection: model_selection.clone(),
                    provider_instance_id,
                    runtime_mode,
                    interaction_mode,
                    follow_up_mode,
                    ..Default::default()
                },
            )
            .await;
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
            if mode_changed && let Some(desk) = host.cua_desk() {
                desk.bump_live_frames();
            }
            // The bot settings model picker changes the bot's own thread (provider wire, lane
            // P2-M): the profile's default model follows it.
            if let (Some(selection), Some(bot)) = (
                model_selection,
                crate::bot::registry::primary_bot_of_thread(host, &thread_id),
            ) {
                // The person's pick, even when it equals the host's own (no silent move).
                crate::bot::registry::update_bot_selecting(host, &bot.bot_id, true, |b| {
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
            expected_queue_revision,
            ..
        } => {
            queue(
                host,
                &thread_id,
                QueueEdit::Edit {
                    input_id,
                    text,
                    expected_queue_revision,
                },
            )
            .await
        }
        Command::CancelQueued {
            thread_id,
            input_id,
            expected_queue_revision,
            ..
        } => {
            queue(
                host,
                &thread_id,
                QueueEdit::Cancel {
                    input_id,
                    expected_queue_revision,
                },
            )
            .await
        }
        Command::ReorderQueued {
            thread_id,
            input_ids,
            expected_queue_revision,
            ..
        } => {
            queue(
                host,
                &thread_id,
                QueueEdit::Reorder {
                    input_ids,
                    expected_queue_revision,
                },
            )
            .await
        }
        Command::HoldQueue {
            thread_id,
            held,
            expected_queue_revision,
            ..
        } => {
            let held = held.unwrap_or(true);
            if !held && let Some(why) = queue_closed(host, &thread_id) {
                return Err(command_error(Reason::NotAllowed, why).into());
            }
            ask(host, &thread_id, |reply| Msg::HoldQueue {
                held,
                expected_queue_revision,
                reply,
            })
            .await?;
            Ok(queue_command_value(host, &thread_id))
        }
        Command::ListQueued { thread_id, .. } => {
            if store.card(&thread_id).is_none() {
                return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
            }
            Ok(queue_command_value(host, &thread_id))
        }
        Command::CreateSideChat {
            thread_id,
            title,
            prompt,
            model_selection,
            context_records,
            client_request_id,
            ..
        } => {
            execute_create_side_chat(
                host,
                thread_id,
                title,
                prompt,
                model_selection,
                context_records.unwrap_or_default(),
                client_request_id,
            )
            .await
        }
        Command::PreCompactFork {
            thread_id,
            title,
            force,
            client_request_id,
            ..
        } => {
            execute_pre_compact_fork(
                host,
                thread_id,
                title,
                force.unwrap_or(false),
                client_request_id,
            )
            .await
        }
        Command::PromoteToSteer {
            thread_id,
            input_id,
            ..
        } => queue(host, &thread_id, QueueEdit::PromoteToSteer { input_id }).await,
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}
