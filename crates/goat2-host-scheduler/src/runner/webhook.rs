//! Webhook intake of the scheduled task service: the delivery consumer and the accept path that
//! records a delivery and fires the task. Split out of scheduled_tasks/runner.rs (Wave F).

use super::*;

use goat2_host_ports::scheduled_tasks::semantic_filter;
use goat2_host_ports::scheduled_tasks::webhook_routing::StoredWebhookDeliveryMode;
use goat2_host_ports::scheduled_tasks::webhook_template;

impl Runner {
    /// Drain the durable gateway outbox. The host owns this task and restarts it on startup.
    pub fn start_webhook_consumer(
        &self,
        host: &Host,
        gateway: Arc<crate::gateway::store::GatewayStore>,
    ) {
        if self.app_event_catalog_source().is_none() {
            self.install_app_event_catalog(Arc::new(crate::app_events::HostAppEventCatalog::new(
                host,
            )));
        }
        if let Some(source) = self.app_event_catalog_source() {
            source.attach_gateway(Arc::clone(&gateway));
        }
        let service = self.clone();
        let host_clone = host.clone();
        let handle = tokio::spawn(async move {
            while !host_clone.is_shutting_down() {
                match gateway.pending_webhooks(64) {
                    Ok(deliveries) => {
                        for delivery in deliveries {
                            if host_clone.is_shutting_down() {
                                break;
                            }
                            // Claim before admitting: a batch read before an Auto-Hub transfer fence can not start
                            // a delivery the transfer is about to export (B-02); a started one keeps retrying here.
                            match gateway.claim_webhook(&delivery.delivery_id) {
                                Ok(true) => {}
                                Ok(false) => continue,
                                Err(err) => {
                                    tracing::warn!(
                                        kind = err.kind(),
                                        "webhook outbox claim failed"
                                    );
                                    continue;
                                }
                            }
                            match service.accept_webhook(&host_clone, &delivery).await {
                                Ok(()) => {
                                    if let Err(err) =
                                        gateway.complete_webhook(&delivery.delivery_id)
                                    {
                                        tracing::warn!(
                                            kind = err.kind(),
                                            "webhook outbox completion failed"
                                        );
                                    }
                                }
                                Err(err) => tracing::warn!(%err, "webhook admission deferred"),
                            }
                        }
                    }
                    Err(err) => tracing::warn!(kind = err.kind(), "webhook outbox read failed"),
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        host.track(&handle);
    }

    pub(crate) async fn accept_webhook(
        &self,
        host: &Host,
        delivery: &crate::gateway::store::PendingWebhook,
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
        let record = WebhookDeliveryRecord {
            id: delivery.delivery_id.clone(),
            task_id: task.id.clone(),
            received_at_ms,
            method: "POST".into(),
            content_type: None,
            body_bytes: delivery.body.len() as u64,
            outcome: "pending".into(),
            signature_verified: !goat2_host_ports::scheduled_tasks::is_owner_webhook(
                &delivery.delivery_id,
            ),
            pending_window: Some(true),
            firing_accepted: Some(false),
            missing_fields: Vec::new(),
            error: None,
            request: None,
        };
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
            self.finish_webhook_delivery(
                &delivery.delivery_id,
                false,
                Some("scheduled webhook task disabled or invalid"),
            )?;
            return Ok(());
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
            self.finish_webhook_delivery(
                &delivery.delivery_id,
                false,
                Some("webhook routing unreadable"),
            )?;
            return Ok(());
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
        let json_filtered = webhook_template::failed_filter(filters, delivery).is_some();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let is_email = crate::email_trigger::is_email_webhook_delivery(delivery);
        let post = routing.delivery_mode == StoredWebhookDeliveryMode::Post;
        // Capture mode keeps the first fresh request received after it was armed (the durable
        // arming time; `updated_at_ms` only for a capture armed by an older host) as a sample,
        // never runs, classifies or posts it (0 LLM) and switches itself off. A request queued
        // before arming, or one already admitted before a restart, takes the normal path.
        let armed_at = if task.schedule.capture_armed() {
            self.store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .capture_armed_at(&task.id)?
                .or(Some(task.updated_at_ms))
        } else {
            None
        };
        if armed_at.is_some_and(|at| target.is_none() && received_at_ms >= at) {
            // The sample previews what this task would deliver: the bounded post for `post`.
            let (rendered, missing) = if post {
                webhook_template::render_post(&task.prompt, delivery)
            } else {
                webhook_template::render(&task.prompt, delivery, &nonce)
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
        let (prompt, missing) = if is_email {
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
            webhook_template::render(&task.prompt, delivery, &nonce)
        };
        let classify = routing.semantic_filter.as_ref().filter(|_| !json_filtered);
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
        let filtered = json_filtered || semantic_reason.is_some();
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
            if let Some(reason) = semantic_reason.as_deref() {
                store.record_webhook_filter_reason(&delivery.delivery_id, reason)?;
            }
            store.prune_deliveries(&task.id)?;
        }
        if filtered {
            return Ok(());
        }
        if post {
            let text = if is_email {
                clamp_chars(&prompt, webhook_template::MAX_POST_TEXT_CHARS)
            } else {
                prompt
            };
            return self
                .deliver_webhook_post(host, &task, &routing, &delivery.delivery_id, &text)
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
            Err(err) => {
                // Internal failures may follow actor admission, including a scheduler DB error.
                // Retry reconciliation against the persisted target log instead of marking failure.
                if matches!(&err, ScheduleError::Internal(_)) {
                    return Err(err);
                }
                self.finish_webhook_delivery(
                    &delivery.delivery_id,
                    false,
                    Some("scheduled webhook dispatch refused or failed"),
                )?;
            }
        }
        Ok(())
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
            store.record_dispatch_failed(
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
        delivery_id: &str,
        text: &str,
    ) -> Result<(), ScheduleError> {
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
