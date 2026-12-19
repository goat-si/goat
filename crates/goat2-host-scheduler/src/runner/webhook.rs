//! Webhook intake of the scheduled task service: the delivery consumer and the accept path that
//! records a delivery and fires the task. Split out of scheduled_tasks/runner.rs (Wave F).

use super::*;

impl Runner {
    /// Drain the durable gateway outbox. The host owns this task and restarts it on startup.
    pub fn start_webhook_consumer(
        &self,
        host: &Host,
        gateway: Arc<crate::gateway::store::GatewayStore>,
    ) {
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
        let Some(mut task) = self.get_task(&delivery.webhook_id)? else {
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
        if state != "pending" {
            return Ok(());
        }
        if !task.enabled || !task.schedule.is_webhook() {
            self.store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finish_webhook(
                    &delivery.delivery_id,
                    false,
                    Some("scheduled webhook task disabled or invalid"),
                )?;
            return Ok(());
        }
        if goat2_host_ports::scheduled_tasks::edit::is_team_routine_prompt(&task.prompt) {
            self.store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finish_webhook(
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
        let filtered =
            goat2_host_ports::scheduled_tasks::webhook_template::failed_filter(filters, delivery)
                .is_some();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        // Capture mode keeps the first fresh request received after it was armed (the durable
        // arming time; `updated_at_ms` only for a capture armed by an older host) as a sample, never runs it (0 LLM) and switches itself off. A request
        // queued before arming, or one already admitted before a restart, takes the normal path.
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
            let (rendered, missing) = goat2_host_ports::scheduled_tasks::webhook_template::render(
                &task.prompt,
                delivery,
                &nonce,
            );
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
        let (prompt, missing) = if crate::email_trigger::is_email_webhook_delivery(delivery) {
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
                    self.store()
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .finish_webhook(&delivery.delivery_id, false, Some(&reason))?;
                    return Ok(());
                }
            }
        } else {
            goat2_host_ports::scheduled_tasks::webhook_template::render(
                &task.prompt,
                delivery,
                &nonce,
            )
        };
        {
            let log = goat2_host_ports::scheduled_tasks::WebhookRequestLog::from_pending(
                delivery,
                (!filtered).then_some(prompt.as_str()),
            );
            let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            store.record_webhook_request(&delivery.delivery_id, &log)?;
            store.prepare_webhook(
                &delivery.delivery_id,
                &missing,
                filtered,
                delivery.headers.get("content-type").map(String::as_str),
            )?;
            store.prune_deliveries(&task.id)?;
        }
        if filtered {
            return Ok(());
        }
        task.prompt = prompt;
        if let Some(target) = target {
            let tid = ThreadId::new(target.clone());
            if host.store().card(&tid).is_some() {
                let lines = host.store().read_after(&tid, 0).map_err(|_| {
                    ScheduleError::Internal("cannot inspect prior webhook admission".into())
                })?;
                if lines.iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id == delivery.delivery_id)) {
                    let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
                    let current = store.get_task(&task.id)?;
                    if current.as_ref().is_some_and(|current| !current.recent_runs.iter().any(|run| run.firing_id == delivery.delivery_id)) {
                        let now = self.now_ms();
                        let recovered = LastRunRecord {
                            firing_id: delivery.delivery_id.clone(), run_id: None, thread_id: Some(target.clone()),
                            status: "failed".into(), dispatch_status: "accepted".into(),
                            requested_at: format_rfc3339_ms(received_at_ms), dispatched_at: Some(format_rfc3339_ms(now)),
                            completed_at: Some(format_rfc3339_ms(now)),
                            error: Some("host restarted after input admission; turn outcome is unknown".into()), notification_suppressed: None,
nothing_to_do: None,
                        };
                        store.record_dispatch_failed(&task.id, now, recovered, "host restarted after input admission; turn outcome is unknown")?;
                    }
                    store.finish_webhook(&delivery.delivery_id, true, None)?;
                    return Ok(());
                }
                task.bound_thread_id = Some(target);
            } else if task.bound_thread_id.is_some() {
                self.store()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .finish_webhook(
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
                Some(&delivery.delivery_id),
                false,
            )
            .await;
        match result {
            Ok(_) => self
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .finish_webhook(&delivery.delivery_id, true, None)?,
            Err(ScheduleError::Conflict(_)) => {
                return Err(ScheduleError::Conflict("webhook task dispatch busy".into()));
            }
            Err(err) => {
                // Internal failures may follow actor admission, including a scheduler DB error.
                // Retry reconciliation against the persisted target log instead of marking failure.
                if matches!(&err, ScheduleError::Internal(_)) {
                    return Err(err);
                }
                self.store()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .finish_webhook(
                        &delivery.delivery_id,
                        false,
                        Some("scheduled webhook dispatch refused or failed"),
                    )?;
            }
        }
        Ok(())
    }
}
