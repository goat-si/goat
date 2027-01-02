//! Webhook intake of the scheduled task service: the accept path that records a delivery and fires
//! the task ([super::webhook_consumer] feeds it). Split out of scheduled_tasks/runner.rs (Wave F).

use super::*;

use goat2_contracts::NotifiedWebhook;
use goat2_host_channels::provenance::{TriggerSource, trigger_note};
use goat2_host_ports::scheduled_tasks::semantic_filter;
use goat2_host_ports::scheduled_tasks::webhook_routing::StoredWebhookDeliveryMode;
use goat2_host_ports::scheduled_tasks::webhook_template;

/// What the consumer knows about a delivery besides the request.
#[derive(Default)]
pub(super) struct Intake<'a> {
    /// A signature scheme verified the sender (a URL token alone does not).
    pub(super) signature_verified: bool,
    /// The burst this run stands for.
    pub(super) burst: Option<&'a super::webhook_ledger::Window>,
}

impl Runner {
    #[cfg(test)]
    pub(crate) async fn accept_webhook(
        &self,
        host: &Host,
        delivery: &crate::gateway::store::PendingWebhook,
    ) -> Result<(), ScheduleError> {
        self.admit_webhook(host, delivery, &Intake::default()).await
    }

    /// Records a delivery and, unless a filter or a check holds it back, runs or posts it. Safe to
    /// repeat after an error or a restart.
    pub(super) async fn admit_webhook(
        &self,
        host: &Host,
        delivery: &crate::gateway::store::PendingWebhook,
        intake: &Intake<'_>,
    ) -> Result<(), ScheduleError> {
        // The task and its routing are read under one store lock: a concurrent edit can never
        // pair the task as it was with routing as it is (or the other way round).
        let (task_read, routing_read) = {
            let store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            (
                store.get_task(&delivery.webhook_id),
                store.webhook_routing(&delivery.webhook_id),
            )
        };
        let task = task_read?;
        // Before the first reader: filters, the classifier, email, prompts, posts and the stored request.
        let delivery = &self.scrub_delivery(task.as_ref(), delivery);
        // An endpoint that is not a webhook routine may feed email or GitHub app event routines
        // (their connectionId is this endpoint id).
        if !task.as_ref().is_some_and(|t| t.schedule.is_webhook())
            && self.accept_app_event_delivery(delivery)?
        {
            return Ok(());
        }
        let Some(mut task) = task else {
            self.store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .fail_orphan_webhook(&delivery.delivery_id, &delivery.webhook_id)?;
            tracing::warn!(task_id = %delivery.webhook_id, "webhook delivery refused: scheduled task not found");
            return Ok(());
        };
        let received_at_ms = i64::try_from(delivery.received_at_ms)
            .map_err(|_| ScheduleError::Internal("invalid webhook timestamp".into()))?;
        let record = pending_record(delivery, received_at_ms, intake.signature_verified);
        let (state, target) = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .intake_webhook(&record)?;
        // A host that stopped after begin_webhook_post and before the post was finished must not
        // post again. The write may or may not have landed; say so instead of retrying it.
        if state == "posting" {
            self.finish_webhook_delivery(
                &delivery.delivery_id,
                false,
                Some("host restarted while posting; the post may be missing"),
            )?;
            return Ok(());
        }
        if state != "pending" {
            return Ok(());
        }
        if !task.live_at(self.now_ms()) || !task.schedule.is_webhook() {
            return self.refuse_webhook(
                host,
                delivery,
                intake.signature_verified,
                "scheduled webhook task disabled or invalid",
            );
        }
        // A delivery whose input a previous pass already admitted (the host stopped before
        // recording it) is settled from the target log first: it is never classified, posted or
        // admitted again, whatever the routing says now.
        if let Some(target) = target.as_deref()
            && self.settle_prior_admission(host, &task, delivery, target, received_at_ms)?
        {
            return Ok(());
        }
        let Ok(routing) = routing_read.map(Option::unwrap_or_default) else {
            return self.refuse_webhook(
                host,
                delivery,
                intake.signature_verified,
                "webhook routing unreadable",
            );
        };
        if goat2_host_ports::scheduled_tasks::edit::is_team_routine_prompt(&task.prompt) {
            self.finish_webhook_delivery(
                &delivery.delivery_id,
                false,
                Some("team routines cannot be triggered by webhooks yet"),
            )?;
            return Ok(());
        }
        let filters = match &task.schedule {
            StoredSchedule::Webhook { filters, .. } => filters.as_deref().unwrap_or(&[]),
            _ => unreachable!(),
        };
        let filter_reason = crate::webhook_filter::first_failure(filters, delivery);
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let is_email = crate::email_trigger::is_email_webhook_delivery(delivery);
        let post = routing.delivery_mode == StoredWebhookDeliveryMode::Post;
        // Capture mode keeps the first fresh request received after it was armed as a sample, never
        // runs, classifies or posts it (0 LLM) and switches itself off. A request queued before
        // arming, or one already admitted before a restart, takes the normal path.
        if target.is_none() && self.captures(&task, received_at_ms)? {
            // The sample previews what this task would deliver: the bounded post for `post`.
            let (rendered, missing) = if post {
                webhook_template::render_post(&task.prompt, delivery)
            } else {
                run_prompt(&task, delivery, &nonce, intake.signature_verified)
            };
            let log = goat2_host_ports::scheduled_tasks::WebhookRequestLog::from_pending(
                delivery,
                Some(&rendered),
            );
            let now = self.now_ms();
            let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            store.capture_webhook(
                &delivery.delivery_id,
                &task.id,
                &log,
                &missing,
                delivery.headers.get("content-type").map(String::as_str),
                now,
            )?;
            store.prune_deliveries(&task.id)?;
            return Ok(());
        }
        // One renderer per delivery: a post never builds the (unbounded) framed run prompt.
        let (mut prompt, missing) = if is_email {
            match crate::email_trigger::adapt_email_webhook_delivery(
                &host.options().data_dir,
                &task,
                delivery,
                &nonce,
            ) {
                crate::email_trigger::EmailWebhookOutcome::Admitted { framed_block } => {
                    (format!("{}\n\n{framed_block}", task.prompt), Vec::new())
                }
                crate::email_trigger::EmailWebhookOutcome::Rejected { reason } => {
                    self.finish_webhook_delivery(&delivery.delivery_id, false, Some(&reason))?;
                    return Ok(());
                }
            }
        } else if post {
            webhook_template::render_post(&task.prompt, delivery)
        } else {
            run_prompt(&task, delivery, &nonce, intake.signature_verified)
        };
        if let Some(burst) = intake.burst
            && !post
        {
            prompt = format!("{prompt}\n\n{}", burst.prompt_note(&nonce));
        }
        let classify = routing
            .semantic_filter
            .as_ref()
            .filter(|_| filter_reason.is_none());
        if classify.is_some() && !post {
            // A delivery that waits would ask the model again with every try.
            self.refuse_held(host, &task, true, self.now_ms(), false)
                .await?;
        }
        let semantic_reason = match classify {
            None => None,
            Some(filter) => {
                // The classifier is a model call: no store lock is held across it.
                let classifier = host.scheduled_tasks().event_classifier_or_default(
                    host.providers_service(),
                    host.settings_store(),
                    &host.options().data_dir,
                    crate::core::instructions::extract_reasoning_effort,
                );
                let decision =
                    semantic_filter::evaluate(classifier.as_ref(), filter, delivery, &nonce).await;
                // The task may have been deleted, disabled or edited while the model answered.
                if let Some(reason) = self.changed_while_classifying(&task, &routing)? {
                    self.finish_webhook_delivery(&delivery.delivery_id, false, Some(reason))?;
                    return Ok(());
                }
                (!decision.passed).then(|| {
                    decision
                        .filtered_reason()
                        .unwrap_or_else(|| "semantic filter rejected the event".to_owned())
                })
            }
        };
        let held_back = filter_reason.or(semantic_reason);
        let filtered = held_back.is_some();
        {
            let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            let log = goat2_host_ports::scheduled_tasks::WebhookRequestLog::from_pending(
                delivery,
                (!filtered).then_some(prompt.as_str()),
            );
            store.record_webhook_request(&delivery.delivery_id, &log)?;
            store.prepare_webhook(
                &delivery.delivery_id,
                &missing,
                filtered,
                delivery.headers.get("content-type").map(String::as_str),
            )?;
            if let Some(reason) = held_back.as_deref() {
                store.record_webhook_filter_reason(&delivery.delivery_id, reason)?;
            }
            store.prune_deliveries(&task.id)?;
        }
        if filtered {
            return Ok(());
        }
        if post {
            let note = intake
                .burst
                .map(|burst| format!("\n\n{}", burst.post_note()))
                .unwrap_or_default();
            let room = webhook_template::MAX_POST_TEXT_CHARS - note.chars().count();
            let text = format!("{}{note}", clamp_chars(&prompt, room));
            let origin = NotifiedWebhook {
                webhook_id: delivery.webhook_id.clone(),
                delivery_id: delivery.delivery_id.clone(),
                verified_service: verified_service(&task, intake.signature_verified)
                    .map(str::to_owned),
            };
            return self
                .deliver_webhook_post(host, &task, &routing, origin, &text)
                .await;
        }
        // What this delivery was decided with; dispatch re-checks it after its bot checks.
        let snapshot = task.clone();
        task.prompt = prompt;
        if let Some(target) = target {
            if host.store().card(&ThreadId::new(target.clone())).is_some() {
                task.bound_thread_id = Some(target);
            } else if task.bound_thread_id.is_some() {
                self.finish_webhook_delivery(
                    &delivery.delivery_id,
                    false,
                    Some("webhook target is unavailable"),
                )?;
                return Ok(());
            }
        } else if task.bound_thread_id.is_none() {
            // The target id is deterministic and committed before creation, closing the crash
            // window between a new thread's durable creation and recording its identity.
            let target = format!("thr-{}", delivery.delivery_id);
            self.store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .webhook_target(&delivery.delivery_id, &target)?;
            if host.store().card(&ThreadId::new(target.clone())).is_some() {
                task.bound_thread_id = Some(target);
            }
        }
        let result = self
            .dispatch_task_inner(
                host,
                task,
                self.now_ms(),
                Some(super::dispatch::WebhookFiring {
                    delivery_id: &delivery.delivery_id,
                    snapshot: &snapshot,
                    routing: &routing,
                }),
                false,
            )
            .await;
        match result {
            Ok(_) => self.finish_webhook_delivery(&delivery.delivery_id, true, None)?,
            Err(ScheduleError::Conflict(_)) => {
                return Err(ScheduleError::Conflict("webhook task dispatch busy".into()));
            }
            Err(held @ ScheduleError::Held(_)) => return Err(held),
            Err(err) => {
                // Internal failures may follow actor admission, including a scheduler DB error.
                // Retry reconciliation against the persisted target log instead of marking failure.
                if matches!(&err, ScheduleError::Internal(_)) {
                    return Err(err);
                }
                self.refuse_webhook(
                    host,
                    delivery,
                    intake.signature_verified,
                    "scheduled webhook dispatch refused or failed",
                )?;
            }
        }
        Ok(())
    }

    /// Whether capture mode keeps a request received at received_at_ms as its sample: it was armed
    /// before (the durable arming time; updated_at_ms only for a capture armed by an older host).
    pub(super) fn captures(
        &self,
        task: &TaskRecord,
        received_at_ms: i64,
    ) -> Result<bool, ScheduleError> {
        if !task.schedule.capture_armed() {
            return Ok(false);
        }
        let armed_at = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .capture_armed_at(&task.id)?;
        Ok(received_at_ms >= armed_at.unwrap_or(task.updated_at_ms))
    }

    /// The maxDeliveryAgeMinutes of webhook task id, if it has one.
    pub(super) fn max_delivery_age(&self, id: &str) -> Result<Option<u32>, ScheduleError> {
        Ok(match self.get_task(id)?.map(|task| task.schedule) {
            Some(StoredSchedule::Webhook {
                max_delivery_age_minutes,
                ..
            }) => max_delivery_age_minutes,
            _ => None,
        })
    }

    /// Whether delivery id ended without starting anything, so its sender may send it again.
    pub(super) fn webhook_start_failed(
        &self,
        task_id: &str,
        id: &str,
    ) -> Result<bool, ScheduleError> {
        let store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        Ok(store
            .get_delivery(task_id, id)?
            .is_some_and(|record| record.outcome == "dispatch_failed"))
    }

    /// Says on a verified delivery's log row that it ran with the unsigned request of latest, which
    /// joined its burst.
    pub(super) fn note_unsigned_request(
        &self,
        holder: &crate::gateway::store::PendingWebhook,
        latest: &str,
    ) -> Result<(), ScheduleError> {
        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        let id = &holder.delivery_id;
        if store
            .get_delivery(&holder.webhook_id, id)?
            .is_some_and(|record| record.outcome == "accepted" && record.error.is_none())
        {
            let note = format!(
                "ran with the request of delivery {latest}, which had no verified signature"
            );
            store.record_webhook_filter_reason(id, &note)?;
        }
        Ok(())
    }

    /// Ends a delivery that will not be tried again and records why. One whose input already reached
    /// its thread is recorded as accepted instead, and a recorded outcome is never replaced.
    pub(super) fn refuse_webhook(
        &self,
        host: &Host,
        delivery: &crate::gateway::store::PendingWebhook,
        signature_verified: bool,
        reason: &str,
    ) -> Result<(), ScheduleError> {
        let received_at_ms = i64::try_from(delivery.received_at_ms).unwrap_or(i64::MAX);
        let task = self.get_task(&delivery.webhook_id);
        if matches!(task, Ok(None)) {
            return self
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .fail_orphan_webhook(&delivery.delivery_id, &delivery.webhook_id);
        }
        // An unreadable task still has its row, so the delivery can be logged under it.
        let (state, target) = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .intake_webhook(&pending_record(
                delivery,
                received_at_ms,
                signature_verified,
            ))?;
        if state != "pending" && state != "posting" {
            return Ok(());
        }
        if let Ok(Some(task)) = &task
            && let Some(target) = target.as_ref().or(task.bound_thread_id.as_ref())
            && self.settle_prior_admission(host, task, delivery, target, received_at_ms)?
        {
            return Ok(());
        }
        self.finish_webhook_delivery(&delivery.delivery_id, false, Some(reason))
    }

    /// Settles a delivery whose input is already in the target thread's log (a previous pass
    /// admitted it and the host stopped before recording that). Returns whether it was settled.
    fn settle_prior_admission(
        &self,
        host: &Host,
        task: &TaskRecord,
        delivery: &crate::gateway::store::PendingWebhook,
        target: &str,
        received_at_ms: i64,
    ) -> Result<bool, ScheduleError> {
        let tid = ThreadId::new(target.to_owned());
        if host.store().card(&tid).is_none() {
            return Ok(false);
        }
        let lines = host.store().read_after(&tid, 0).map_err(|_| {
            ScheduleError::Internal("cannot inspect prior webhook admission".into())
        })?;
        let admitted = lines.iter().any(|line| {
            matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id == delivery.delivery_id)
        });
        if !admitted {
            return Ok(false);
        }
        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        let current = store.get_task(&task.id)?;
        if current.as_ref().is_some_and(|current| {
            !current
                .recent_runs
                .iter()
                .any(|run| run.firing_id == delivery.delivery_id)
        }) {
            let now = self.now_ms();
            let recovered = LastRunRecord {
                firing_id: delivery.delivery_id.clone(),
                run_id: None,
                thread_id: Some(target.to_owned()),
                status: "failed".into(),
                dispatch_status: "accepted".into(),
                requested_at: format_rfc3339_ms(received_at_ms),
                dispatched_at: Some(format_rfc3339_ms(now)),
                completed_at: Some(format_rfc3339_ms(now)),
                error: Some("host restarted after input admission; turn outcome is unknown".into()),
                notification_suppressed: None,
                nothing_to_do: None,
            };
            store.record_restart_interrupted_firing(
                &task.id,
                now,
                recovered,
                "host restarted after input admission; turn outcome is unknown",
            )?;
        }
        store.finish_webhook(&delivery.delivery_id, true, None)?;
        Ok(true)
    }

    /// Why the delivery must not go on after a classifier call: the task was deleted, disabled,
    /// or changed what or where it delivers while the model answered. Fail closed: the verdict
    /// was for the task as it was.
    fn changed_while_classifying(
        &self,
        task: &TaskRecord,
        routing: &goat2_host_ports::scheduled_tasks::StoredWebhookRouting,
    ) -> Result<Option<&'static str>, ScheduleError> {
        let store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        Self::snapshot_drift(&store, task, routing, self.now_ms())
    }

    /// Why the task as stored no longer matches the snapshot this delivery was decided with:
    /// deleted, disabled, or any setting that shapes what runs or where it lands (prompt,
    /// trigger, binding, session, notifications, creator model/mode/folder, gate script) or the
    /// routing changed. Called with the store lock held.
    pub(super) fn snapshot_drift(
        store: &goat2_host_ports::scheduled_tasks::ScheduleStore,
        task: &TaskRecord,
        routing: &goat2_host_ports::scheduled_tasks::StoredWebhookRouting,
        now_ms: i64,
    ) -> Result<Option<&'static str>, ScheduleError> {
        let Some(current) = store.get_task(&task.id)? else {
            return Ok(Some(
                "scheduled task was deleted while the event was classified",
            ));
        };
        // App event batches carry the same snapshot; the schedule comparison below still refuses
        // a routine that switched between the two trigger kinds.
        if !current.live_at(now_ms) || !current.schedule.is_event_driven() {
            return Ok(Some("scheduled webhook task disabled or invalid"));
        }
        // An unreadable routing never stands in for the default: refuse.
        let Ok(current_routing) = store
            .webhook_routing(&task.id)
            .map(Option::unwrap_or_default)
        else {
            return Ok(Some("webhook routing unreadable"));
        };
        let settings_changed = current.project_id != task.project_id
            || current.prompt != task.prompt
            || current.schedule != task.schedule
            || current.bound_thread_id != task.bound_thread_id
            || current.fresh_session != task.fresh_session
            || current.notification_policy != task.notification_policy
            || current.creator_model_selection != task.creator_model_selection
            || current.creator_runtime_mode != task.creator_runtime_mode
            || current.creator_cwd != task.creator_cwd
            || current.gate_script != task.gate_script
            || current.gate_timeout_ms != task.gate_timeout_ms
            || current.webhook_signature_secret_ref != task.webhook_signature_secret_ref
            || current.timing != task.timing;
        if settings_changed || &current_routing != routing {
            return Ok(Some(
                "scheduled task changed while the event was classified",
            ));
        }
        Ok(None)
    }

    /// 0-LLM post delivery to the bound thread. The same target checks as a run apply (bot
    /// admission and output, archived bot or thread), and the admission moves to `posting` in the
    /// same store step that checks the task still exists and is enabled, so a deleted task never
    /// posts and a crash never posts twice.
    pub(crate) async fn deliver_webhook_post(
        &self,
        host: &Host,
        task: &TaskRecord,
        routing: &goat2_host_ports::scheduled_tasks::StoredWebhookRouting,
        origin: NotifiedWebhook,
        text: &str,
    ) -> Result<(), ScheduleError> {
        let delivery_id = &origin.delivery_id.clone();
        let Some(target) = task
            .bound_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            return self.finish_webhook_delivery(
                delivery_id,
                false,
                Some("post delivery needs a bound thread"),
            );
        };
        let thread_id = ThreadId::new(target.to_owned());
        let Some(card) = host.store().card(&thread_id) else {
            return self.finish_webhook_delivery(
                delivery_id,
                false,
                Some("webhook target is unavailable"),
            );
        };
        if card.archived_at.is_some()
            || crate::bot::registry::bot_of_thread(host, &thread_id)
                .is_some_and(|bot| bot.archived_at.is_some())
        {
            return self.finish_webhook_delivery(
                delivery_id,
                false,
                Some("webhook target is archived"),
            );
        }
        // A bot conversation takes the same admission ticket and output checks as a bot run.
        let _ticket = if let Some(id) = super::dispatch::bot_target(host, task) {
            let admitted = match host.bot_admission().enter(&host.options().data_dir) {
                Ok(ticket) => super::dispatch::check_target(host, &id)
                    .await
                    .map(|()| ticket),
                Err(reason) => Err(ScheduleError::PermissionDenied(reason)),
            };
            match admitted {
                Ok(ticket) => Some(ticket),
                Err(err) => {
                    tracing::warn!(%err, "webhook post to a bot thread refused");
                    return self.finish_webhook_delivery(
                        delivery_id,
                        false,
                        Some("scheduled webhook dispatch refused or failed"),
                    );
                }
            }
        } else {
            None
        };
        // The bot checks above await: re-check the whole snapshot and claim under one store
        // lock, so a rebind, a switch back to run, a gate change, a disable or a delete that
        // lands meanwhile is seen before anything is posted.
        let refused = {
            let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            match Self::snapshot_drift(&store, task, routing, self.now_ms())? {
                Some(reason) => Some(reason),
                None if !store.begin_webhook_post(delivery_id, &task.id, self.now_ms())? => {
                    Some("scheduled webhook task disabled or deleted")
                }
                None => None,
            }
        };
        if let Some(reason) = refused {
            return self.finish_webhook_delivery(delivery_id, false, Some(reason));
        }
        let event = LogEvent::UserNotified(UserNotified {
            work: None,
            stall: None,
            webhook: Some(origin),
            run_id: None,
            kind: NotifyKind::Notice,
            text: text.to_owned(),
            source: Some(NotificationSource::Fixed),
        });
        match host.append(&thread_id, vec![event]) {
            Ok(_) => self.finish_webhook_delivery(delivery_id, true, None),
            Err(err) => {
                tracing::warn!(%err, "webhook post to the bound thread failed");
                self.finish_webhook_delivery(delivery_id, false, Some("post delivery failed"))
            }
        }
    }
}

/// The service that signed the delivery, named only when its signature was verified.
fn verified_service(task: &TaskRecord, signature_verified: bool) -> Option<&str> {
    match &task.schedule {
        StoredSchedule::Webhook {
            signature: Some(signature),
            ..
        } if signature_verified => signature
            .scheme
            .as_deref()
            .filter(|scheme| matches!(*scheme, "github" | "slack")),
        _ => None,
    }
}

/// The prompt a run of `task` gets for `delivery`: the rendered routine prompt, then the shared
/// provenance note of the delivery.
fn run_prompt(
    task: &TaskRecord,
    delivery: &crate::gateway::store::PendingWebhook,
    nonce: &str,
    signature_verified: bool,
) -> (String, Vec<String>) {
    let (prompt, missing) = webhook_template::render(&task.prompt, delivery, nonce);
    let verified_service = verified_service(task, signature_verified);
    let note = trigger_note(&TriggerSource::Webhook {
        webhook_id: &delivery.webhook_id,
        verified_service,
        delivery_id: &delivery.delivery_id,
    });
    (format!("{prompt}\n\n{note}"), missing)
}

fn pending_record(
    delivery: &crate::gateway::store::PendingWebhook,
    received_at_ms: i64,
    signature_verified: bool,
) -> WebhookDeliveryRecord {
    WebhookDeliveryRecord {
        id: delivery.delivery_id.clone(),
        task_id: delivery.webhook_id.clone(),
        received_at_ms,
        method: "POST".into(),
        content_type: None,
        body_bytes: delivery.body.len() as u64,
        outcome: "pending".into(),
        signature_verified,
        pending_window: Some(true),
        firing_accepted: Some(false),
        missing_fields: Vec::new(),
        error: None,
        request: None,
    }
}

impl Runner {
    fn finish_webhook_delivery(
        &self,
        id: &str,
        accepted: bool,
        error: Option<&str>,
    ) -> Result<(), ScheduleError> {
        self.store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finish_webhook(id, accepted, error)
    }
}
