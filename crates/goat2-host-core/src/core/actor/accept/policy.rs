//! Actor methods: Input admission policy validation, approved delivery, and durable log writes.

use super::super::resolve::err_refusal;
use super::*;
use crate::bot::{capabilities::EscalationVerdict, escalation};
use goat2_host_kit::media_turn::input_summary;
use goat2_host_ports::thread_rules::accepted_input;

pub(super) fn push_accepted_events(
    events: &mut Vec<LogEvent>,
    card: &ThreadCard,
    automatic: bool,
    accepted: InputAccepted,
) {
    if let Some(change) =
        crate::thread_actions::on_input_accepted(card, automatic, crate::thread_actions::now_ms())
    {
        events.push(LogEvent::ThreadChanged(Box::new(change)));
    }
    events.push(LogEvent::InputAccepted(accepted));
}

impl Actor {
    pub(in crate::core::actor) fn prior_input(
        &self,
        key: &str,
    ) -> Result<Option<InputAccepted>, Refusal> {
        let lines = self
            .host
            .store()
            .read_after(&self.id, 0)
            .map_err(|_| Refusal::new(Reason::Internal, "cannot verify input history"))?;
        Ok(accepted_input(lines, |i| i.client_request_id == key))
    }

    #[inline(never)]
    pub(in crate::core::actor) async fn accept_approved(
        &mut self,
        delivery: Box<ApprovedDelivery>,
    ) -> Result<InputAck, Refusal> {
        let ApprovedDelivery {
            input,
            pending,
            grant,
        } = *delivery;
        if !escalation::consume_grant(&grant, &pending.digest) {
            return err_refusal(
                Reason::NotAllowed,
                "the approval grant is invalid or already consumed",
            );
        }
        if let Some(prior) = self.prior_input(&input.client_request_id)? {
            return Ok(InputAck::prior(prior.input_id));
        }
        self.check_tui_free().await?;
        self.accept_with_ceiling(
            input,
            Vec::new(),
            false,
            Some(pending.recipient_mode()),
            None,
            Some(pending.as_ref()),
        )
        .await
    }

    #[inline(never)]
    pub(in crate::core::actor) fn validate_message_policy(
        &self,
        input: &NewInput,
        card: &ThreadCard,
        sender_id: &ThreadId,
        approved: Option<&crate::bot::escalation::Pending>,
        verified_non_scheduled_run: Option<&RunId>,
    ) -> Result<(), Refusal> {
        let sender = self
            .host
            .inner
            .store
            .card(sender_id)
            .ok_or_else(|| Refusal::new(Reason::NotAllowed, "calling thread not found"))?;
        let real_run_id = input
            .caller_run
            .as_ref()
            .map(|run| run.run_id.clone())
            .or_else(|| self.host.runtime_of(sender_id).and_then(|rt| rt.active_run));
        let mut sender_caps =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, sender_id);
        if approved.is_none()
            && sender_caps != goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES
            && let (Some(actual), Some(verified)) =
                (real_run_id.as_ref(), verified_non_scheduled_run)
            && actual == verified
            && crate::bot::capabilities::owner_interactive_remote_launch_cross_thread_sync(
                &self.host, sender_id, actual, true,
            )
        {
            sender_caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
        }
        let recipient_caps =
            crate::bot::capabilities::effective_thread_capabilities(&self.host, &self.id);
        let sender_bot = resolve_owning_bot(&self.host, &sender);
        let recipient_bot = resolve_owning_bot(&self.host, card);
        let run_id = approved
            .map(|p| p.run.clone())
            .or(real_run_id)
            .unwrap_or_else(|| RunId::new("admission"));
        let verdict = crate::bot::capabilities::evaluate_message_escalation(
            &sender,
            card,
            &run_id,
            &input.text,
            sender_caps,
            recipient_caps,
            sender_bot.as_ref(),
            recipient_bot.as_ref(),
            self.host.supplied_card_in_plan_mode(&sender),
            approved.is_some(),
        );
        let runtime_escalated =
            crate::bot::routing::exceeds(&sender.engine.runtime_mode, &card.engine.runtime_mode);
        if approved.is_some_and(|pending| {
            !escalation::approval_matches(
                &self.host,
                pending,
                sender_id,
                &self.id,
                &input.text,
                &verdict,
            )
        }) {
            return err_refusal(Reason::NotAllowed, "approved message or policy has changed");
        }
        if runtime_escalated && approved.is_none() {
            return err_refusal(
                Reason::RuntimeModeEscalationDenied,
                "recipient runtime mode exceeds the sender's current mode",
            );
        }
        match verdict {
            EscalationVerdict::Allow => {}
            EscalationVerdict::HardBlock { reason, message } => {
                let code = if reason == "read_only_worker_parent_only" {
                    Reason::ReadOnlyWorkerParentOnly
                } else {
                    Reason::CrossContextCapabilityDenied
                };
                return err_refusal(code, message);
            }
            EscalationVerdict::NeedsHumanApproval(_) if approved.is_some() => {}
            EscalationVerdict::NeedsHumanApproval(_) => {
                return err_refusal(
                    Reason::CrossContextCapabilityDenied,
                    "message escalation requires human approval",
                );
            }
        }
        let direct_parent = sender.kind == ThreadKind::Worker
            && sender
                .parent
                .as_ref()
                .is_some_and(|parent| parent.thread_id == card.id);
        if !sender_caps.chats && !direct_parent {
            return err_refusal(
                Reason::CapabilityDenied,
                "message capability was denied at admission",
            );
        }
        Ok(())
    }

    pub(in crate::core::actor) async fn write_accepted_async(
        &self,
        pre: &[LogEvent],
        accepted: &InputAccepted,
        automatic: bool,
        title_candidate: bool,
        runtime_mode_ceiling: Option<&goat2_contracts::RuntimeMode>,
        on_refused: OnRefused,
    ) -> Result<u64, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let pr_watch = automatic && accepted.client_request_id.starts_with("pr-watch:");
        // Lock DAG: pr_watch_lock -> async_publish_order(id) -> title_running -> publish_order(id).
        let _watch_guard =
            if pr_watch {
                Some(
                    self.host.inner.forge.try_lock_pr_watch().map_err(|_| {
                        Refusal::new(Reason::NotAvailable, crate::core::pr_watch::BUSY)
                    })?,
                )
            } else {
                None
            };
        let title_request = title_candidate.then(|| {
            (
                RequestId::new(format!("title_{}", uuid::Uuid::new_v4().simple())),
                crate::thread_actions::format_ms(crate::thread_actions::now_ms()),
            )
        });
        let guard = self.host.async_publish_order(&self.id).lock_owned().await;
        let (host, id, pre, accepted_owned) = (
            self.host.clone(),
            self.id.clone(),
            pre.to_vec(),
            accepted.clone(),
        );
        let (ceiling, title_req) = (runtime_mode_ceiling.cloned(), title_request.clone());
        let bot_chat = self.bot_conversation;
        let outcome = goat2_host_ports::core::queue_revision::run_blocking_with_deadline(
            guard,
            "write_accepted",
            move || {
                if pr_watch {
                    match crate::core::pr_watch::pending_wake(
                        &host,
                        &id,
                        &accepted_owned.client_request_id,
                    ) {
                        Ok(true) => {}
                        Ok(false) => {
                            return Ok(Err(Refusal::new(
                                Reason::NotAllowed,
                                "pull request watch has ended",
                            )));
                        }
                        Err(_) => {
                            return Ok(Err(Refusal::new(
                                Reason::Internal,
                                "could not read pull request watches",
                            )));
                        }
                    }
                }
                let mut title_jobs = title_req
                    .as_ref()
                    .filter(|_| {
                        if !bot_chat {
                            return true;
                        }
                        // Hub imports keep the name but lose its source, even for an unused tab.
                        let dir = host.board().threads_root().join(id.as_str());
                        let marker = dir.join(hub_files::HUB_SOURCE_MARKER).symlink_metadata();
                        matches!(marker, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                    })
                    .map(|_| {
                        host.inner
                            .text_jobs
                            .title_running
                            .lock()
                            .expect("title jobs")
                    })
                    .filter(|running| !running.contains(&id));
                let (
                    mut title_started,
                    mut refused_watch,
                    mut refused_archived,
                    mut refused_request_closed,
                ) = (None, false, false, false);
                let mut refused_ceiling: Option<goat2_contracts::RuntimeMode> = None;
                let appended = host.append_decided_blocking(&id, |card| {
                    if let Some(c) = &ceiling
                        && crate::bot::routing::exceeds(c, &card.engine.runtime_mode)
                    {
                        refused_ceiling = Some(card.engine.runtime_mode.clone());
                        return Vec::new();
                    }
                    if ceiling.is_some() && card.archived_at.is_some() {
                        refused_archived = true;
                        return Vec::new();
                    }
                    if pr_watch && !crate::core::pr_watch::eligible(Some(card)) {
                        refused_watch = true;
                        return Vec::new();
                    }
                    // Re-verify under the thread's write lock that any request resolved in `pre`
                    // is still open (closes the reverse TOCTOU race against `handoff.withdraw`).
                    if pre
                        .iter()
                        .any(|e| matches!(e, LogEvent::RequestResolved(_)))
                        && !host.inner.store.fold(&id).is_some_and(|fold| {
                            pre.iter().all(|e| match e {
                                LogEvent::RequestResolved(r) => fold
                                    .open_requests
                                    .iter()
                                    .any(|o| o.request_id == r.request_id),
                                _ => true,
                            })
                        })
                    {
                        refused_request_closed = true;
                        return Vec::new();
                    }
                    let mut events = pre.clone();
                    push_accepted_events(&mut events, card, automatic, accepted_owned.clone());
                    title_started = None;
                    if let (Some(_), Some((request_id, now))) = (&title_jobs, &title_req)
                        && let Some(change) = crate::thread_actions::title::initial_title_request(
                            card,
                            &accepted_owned,
                            request_id,
                            now,
                        )
                    {
                        title_started = change
                            .title_regeneration
                            .is_some()
                            .then(|| card.title.clone());
                        events.push(LogEvent::ThreadChanged(Box::new(change)));
                    }
                    events
                })?;
                let Some(appended) = appended else {
                    let refusal = if let Some(actual) = refused_ceiling {
                        super::super::resolve::runtime_mode_ceiling_refusal(
                            &id,
                            &actual,
                            ceiling.as_ref(),
                        )
                    } else if refused_archived {
                        Refusal::new(Reason::NotAllowed, "the thread is archived")
                    } else if refused_watch {
                        Refusal::new(
                            Reason::NotAllowed,
                            "pull request watch target is archived or done",
                        )
                    } else if refused_request_closed {
                        Refusal::new(Reason::RequestNotFound, "request is not open")
                    } else {
                        Refusal::new(Reason::Internal, "nothing to write")
                    };
                    return Ok(Err(refusal));
                };
                let spawned = match (title_jobs.take(), title_started) {
                    (Some(mut running), Some(start_title)) => {
                        running.insert(id.clone());
                        Some(start_title)
                    }
                    _ => None,
                };
                Ok(Ok((appended, spawned)))
            },
        )
        .await;
        let (appended, spawned_title) = match outcome {
            Ok(Ok(ok)) => ok,
            Ok(Err(refusal)) => return Err(refusal),
            Err(err) => return Err(self.write_failed(&err, on_refused)),
        };
        if let (Some((request_id, _)), Some(start_title)) = (title_request, spawned_title) {
            let start_seq = appended.lines.last().map_or(0, |l| l.seq);
            self.host.spawn_initial_title(
                &self.id,
                request_id,
                start_title,
                input_summary(accepted),
                start_seq,
            );
        }
        Ok(input_seq(&appended))
    }
}

/// Where an input stands in the log, by the batch that wrote it.
pub(super) fn input_seq(appended: &crate::store::Appended) -> u64 {
    let mut lines = appended.lines.iter();
    let input = lines.find(|line| matches!(line.event, LogEvent::InputAccepted(_)));
    input.map_or(u64::MAX, |line| line.seq)
}
