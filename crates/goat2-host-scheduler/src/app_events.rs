//! App event routines on the host (B-05): the drain loop that runs queued batches, the gateway
//! branch for email and GitHub push deliveries, and the host catalog.
//!
//! Durability: a batch is claimed with this process's epoch; only batches a previous process
//! claimed are reconciled (from the routine's run records and the target chat's log) before a
//! single re-dispatch with the same firing id. Permission is checked again right before a run.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    AppEventAttemptOutcome, AppEventCatalogItem, AppEventProvider, AppEventTransport, LogEvent,
    ThreadId,
};
use goat2_host_channels::app_event_sink::AppEventEnvelope;
use goat2_host_channels::email_trigger::{parse_email_trigger_json, parse_raw_rfc5322_email};
use goat2_host_ports::scheduled_tasks::app_events::{
    AppEventCatalogSource, PERMISSION_REVOKED_BEFORE_RUN, catalog_allows, frame_app_events,
    schedule_scope, still_in_scope,
};
use goat2_host_ports::scheduled_tasks::store::{AppEventBatch, AttemptRecord};

use crate::core::Host;
use crate::gateway::store::{GatewayStore, PendingWebhook};
use crate::runner::Runner;
use crate::{ScheduleError, StoredSchedule, TaskRecord};

/// Longest sleep of the drain loop between checks.
const DRAIN_MAX_SLEEP: Duration = Duration::from_secs(30);
/// A busy routine's batch is offered again after this long.
const BUSY_RETRY_MS: i64 = 5_000;
/// Batches claimed per drain pass.
const DRAIN_BATCH_LIMIT: usize = 16;

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Header that marks a gateway delivery as normalized email JSON.
const EMAIL_TRIGGER_HEADER: &str = "x-goat-trigger";

fn is_rfc822(delivery: &PendingWebhook) -> bool {
    delivery
        .headers
        .get("content-type")
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("message/rfc822"))
}

fn is_email(delivery: &PendingWebhook) -> bool {
    is_rfc822(delivery)
        || delivery
            .headers
            .get(EMAIL_TRIGGER_HEADER)
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("email"))
}

/// Builds the app event for a gateway delivery to an endpoint app event routines listen on.
/// `ingress_verified` comes from the gateway endpoint's verification scheme, never from the body.
pub fn gateway_envelope(
    delivery: &PendingWebhook,
    ingress_verified: bool,
) -> Option<AppEventEnvelope> {
    let received_at_ms = i64::try_from(delivery.received_at_ms).unwrap_or(i64::MAX);
    if is_email(delivery) {
        // Raw mail carries no trusted sender attestation; JSON needs the relay's attestation inside
        // a signature-verified request.
        let parsed = if is_rfc822(delivery) {
            parse_raw_rfc5322_email(&delivery.body, false)
        } else {
            parse_email_trigger_json(&delivery.body).map(|mut m| {
                m.auth_verified = m.auth_verified && ingress_verified;
                m
            })
        };
        let (payload, text, dedup) = match parsed {
            Ok(mut msg) => {
                let body = std::mem::take(&mut msg.body_text);
                let dedup = format!("email:{}:{}", delivery.webhook_id, msg.dedup_key);
                (serde_json::to_value(&msg).unwrap_or_default(), body, dedup)
            }
            Err(_) => (
                serde_json::Value::Null,
                String::new(),
                format!("email:{}:{}", delivery.webhook_id, delivery.delivery_id),
            ),
        };
        let sender = payload
            .get("senderAddress")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        return Some(AppEventEnvelope {
            provider: AppEventProvider::Email,
            connection_id: delivery.webhook_id.clone(),
            account_id: None,
            event_type: "email.received".to_owned(),
            channel_id: None,
            conversation_key: payload
                .get("threadKey")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            sender_id: sender,
            dedup_key: dedup,
            text,
            payload,
            ingress_signature_verified: ingress_verified,
            received_at_ms,
        });
    }
    let event = delivery.headers.get("x-github-event")?.trim().to_owned();
    if event.is_empty()
        || !event
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let body: serde_json::Value = serde_json::from_slice(&delivery.body).unwrap_or_default();
    let s = |v: &serde_json::Value, path: &[&str]| -> Option<String> {
        let mut cur = v;
        for p in path {
            cur = cur.get(p)?;
        }
        cur.as_str().map(str::to_owned)
    };
    let repository = s(&body, &["repository", "full_name"]);
    let branch = s(&body, &["ref"])
        .and_then(|r| r.strip_prefix("refs/heads/").map(str::to_owned))
        .or_else(|| s(&body, &["pull_request", "base", "ref"]))
        .or_else(|| s(&body, &["workflow_run", "head_branch"]));
    let action = s(&body, &["action"]);
    let sender = s(&body, &["sender", "login"]);
    let title = s(&body, &["pull_request", "title"])
        .or_else(|| s(&body, &["issue", "title"]))
        .or_else(|| s(&body, &["release", "name"]))
        .or_else(|| s(&body, &["workflow_run", "name"]))
        .or_else(|| s(&body, &["head_commit", "message"]));
    let url = s(&body, &["pull_request", "html_url"])
        .or_else(|| s(&body, &["issue", "html_url"]))
        .or_else(|| s(&body, &["release", "html_url"]))
        .or_else(|| s(&body, &["workflow_run", "html_url"]))
        .or_else(|| s(&body, &["compare"]));
    let text = format!(
        "GitHub {event}{} in {}{}{}{}{}",
        action
            .as_deref()
            .map(|a| format!(" ({a})"))
            .unwrap_or_default(),
        repository.as_deref().unwrap_or("an unknown repository"),
        branch
            .as_deref()
            .map(|b| format!(" on {b}"))
            .unwrap_or_default(),
        sender
            .as_deref()
            .map(|u| format!(" by {u}"))
            .unwrap_or_default(),
        title
            .as_deref()
            .map(|t| format!(": {t}"))
            .unwrap_or_default(),
        url.as_deref().map(|u| format!("\n{u}")).unwrap_or_default(),
    );
    let delivery_key = delivery
        .headers
        .get("x-github-delivery")
        .cloned()
        .unwrap_or_else(|| delivery.delivery_id.clone());
    Some(AppEventEnvelope {
        provider: AppEventProvider::Github,
        connection_id: delivery.webhook_id.clone(),
        account_id: None,
        event_type: event.clone(),
        channel_id: None,
        conversation_key: repository.clone(),
        sender_id: sender.clone(),
        dedup_key: format!("github:{}:{delivery_key}", delivery.webhook_id),
        text,
        payload: serde_json::json!({
            "event": event, "action": action, "repository": repository, "branch": branch,
            "sender": sender, "title": title, "url": url,
        }),
        ingress_signature_verified: ingress_verified,
        received_at_ms,
    })
}

/// Whether email or GitHub app event routines listen on this gateway endpoint.
fn endpoint_has_listeners(tasks: &[TaskRecord], webhook_id: &str) -> bool {
    tasks.iter().any(|t| {
        matches!(
            &t.schedule,
            StoredSchedule::AppEvent { provider: AppEventProvider::Email | AppEventProvider::Github, connection_id, .. }
                if connection_id == webhook_id
        )
    })
}

impl Runner {
    /// The app event branch of the webhook consumer: a delivery to an endpoint that is not a
    /// webhook routine but that email or GitHub app event routines listen on. `Ok(true)`: handled
    /// (admitted durably, or not an app event); errors leave the outbox row for a retry.
    pub(crate) fn accept_app_event_delivery(
        &self,
        delivery: &PendingWebhook,
    ) -> Result<bool, ScheduleError> {
        let tasks = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .list_tasks(None)?;
        if !endpoint_has_listeners(&tasks, &delivery.webhook_id) {
            return Ok(false);
        }
        let verified = match self.app_event_catalog_source() {
            Some(source) => source
                .delivery_signature_verified(&delivery.delivery_id)
                .map_err(ScheduleError::Internal)?,
            None => false,
        };
        if let Some(envelope) = gateway_envelope(delivery, verified) {
            self.admit_app_event(envelope, None)?;
        }
        Ok(true)
    }

    /// Starts the drain loop and installs the host catalog.
    pub fn start_app_events(&self, host: &Host) {
        if self.app_event_catalog_source().is_none() {
            self.install_app_event_catalog(Arc::new(HostAppEventCatalog::new(host)));
        }
        let runner = self.clone();
        let h = host.clone();
        let drain = tokio::spawn(async move { runner.drain_loop(h).await });
        host.track(&drain);
    }

    async fn drain_loop(&self, host: Host) {
        let epoch = uuid::Uuid::new_v4().simple().to_string();
        let orphans = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take_orphaned_app_event_batches(&epoch);
        match orphans {
            Ok(batches) => {
                for batch in batches {
                    self.reconcile_batch(&host, batch).await;
                }
            }
            Err(err) => tracing::warn!(%err, "app event recovery read failed"),
        }
        while !host.is_shutting_down() {
            self.drain_once(&host, &epoch).await;
            let due = self
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .earliest_app_event_due()
                .ok()
                .flatten();
            let sleep = due.map_or(DRAIN_MAX_SLEEP, |due| {
                Duration::from_millis(u64::try_from(due - now_ms()).unwrap_or(0))
                    .min(DRAIN_MAX_SLEEP)
            });
            if sleep.is_zero() {
                tokio::task::yield_now().await;
                continue;
            }
            tokio::select! {
                () = tokio::time::sleep(sleep) => {}
                () = self.app_event_wake().notified() => {}
            }
        }
    }

    /// Claims and runs every due batch once.
    pub(crate) async fn drain_once(&self, host: &Host, epoch: &str) {
        let claimed = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .claim_due_app_event_batches(now_ms(), epoch, DRAIN_BATCH_LIMIT);
        match claimed {
            Ok(batches) => {
                for batch in batches {
                    self.run_batch(host, batch).await;
                }
            }
            Err(err) => tracing::warn!(%err, "app event queue read failed"),
        }
    }

    fn record(
        &self,
        task: &TaskRecord,
        batch: &AppEventBatch,
        outcome: AppEventAttemptOutcome,
        reason: Option<&str>,
    ) {
        let Some(first) = batch.events.first() else {
            return;
        };
        let firing = batch.firing_id();
        let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        let _ = store.record_app_event_attempt(&AttemptRecord {
            task_id: &task.id,
            provider: first.provider,
            event_type: &first.event_type,
            received_at_ms: now_ms(),
            outcome,
            reason,
            firing_id: Some(&firing),
            summary: None,
        });
    }

    fn finish(&self, batch: &AppEventBatch) {
        if let Err(err) = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .finish_app_event_batch(&batch.id)
        {
            tracing::warn!(%err, "app event batch completion failed");
        }
    }

    /// Re-checks right before the run that the routine may still run: it exists, is on, its
    /// trigger is the one the events were admitted under, every event is still in its scope,
    /// its bound chat still exists, and the host still offers the connection.
    fn pre_run_gate(&self, host: &Host, task: Option<&TaskRecord>, batch: &AppEventBatch) -> Gate {
        let Some(task) = task else {
            return Gate::Reject(PERMISSION_REVOKED_BEFORE_RUN);
        };
        let StoredSchedule::AppEvent {
            provider,
            connection_id,
            ..
        } = &task.schedule
        else {
            return Gate::Reject(PERMISSION_REVOKED_BEFORE_RUN);
        };
        if !task.live_at(self.now_ms()) || batch.events.is_empty() {
            return Gate::Reject(PERMISSION_REVOKED_BEFORE_RUN);
        }
        if schedule_scope(&task.schedule) != batch.scope {
            return Gate::Reject("routine_changed_before_run");
        }
        if !batch
            .events
            .iter()
            .all(|e| still_in_scope(&task.schedule, e))
        {
            return Gate::Reject(PERMISSION_REVOKED_BEFORE_RUN);
        }
        if let Some(bound) = &task.bound_thread_id
            && host.store().card(&ThreadId::new(bound.clone())).is_none()
        {
            return Gate::Reject(PERMISSION_REVOKED_BEFORE_RUN);
        }
        let Some(source) = self.app_event_catalog_source() else {
            return Gate::Wait;
        };
        let gateway_connection =
            matches!(provider, AppEventProvider::Email | AppEventProvider::Github);
        if gateway_connection && !source.knows_gateway_endpoints() {
            // The gateway opens after the drain starts: wait instead of refusing.
            return Gate::Wait;
        }
        if catalog_allows(&source.catalog(), *provider, connection_id) {
            Gate::Run
        } else {
            Gate::Reject(PERMISSION_REVOKED_BEFORE_RUN)
        }
    }

    pub(crate) async fn run_batch(&self, host: &Host, batch: AppEventBatch) {
        let task = match self.get_task(&batch.task_id) {
            Ok(task) => task,
            Err(err) => {
                tracing::warn!(%err, "app event routine unreadable; batch kept");
                self.retry_later(&batch);
                return;
            }
        };
        match self.pre_run_gate(host, task.as_ref(), &batch) {
            Gate::Run => {}
            Gate::Wait => return self.retry_later(&batch),
            Gate::Reject(reason) => {
                if let Some(task) = &task {
                    self.record(task, &batch, AppEventAttemptOutcome::Rejected, Some(reason));
                }
                self.finish(&batch);
                return;
            }
        }
        let Some(mut task) = task else { return };
        // The stored routine as the gate saw it: dispatch refuses the run if it changes before
        // any side effect (the same check a webhook delivery gets).
        let snapshot = task.clone();
        // Read in its own statement: the store lock is released before retry_later takes it.
        let routing_read = self.webhook_routing(&task.id);
        let routing = match routing_read {
            Ok(routing) => routing.unwrap_or_default(),
            Err(err) => {
                tracing::warn!(%err, "app event routine routing unreadable; batch kept");
                return self.retry_later(&batch);
            }
        };
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        task.prompt = frame_app_events(&task.prompt, &batch.events, &nonce);
        let same_conversation = matches!(
            &task.schedule,
            StoredSchedule::AppEvent {
                same_conversation: true,
                ..
            }
        );
        if same_conversation
            && task.bound_thread_id.is_none()
            && let Some(key) = &batch.conversation_key
            && let Ok(Some(thread)) = self
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .app_event_thread(&task.id, key)
            && host.store().card(&ThreadId::new(thread.clone())).is_some()
        {
            task.bound_thread_id = Some(thread);
        }
        let firing = batch.firing_id();
        // A fresh chat created by an earlier attempt of this batch is reused, never recreated.
        let fresh_target = format!("thr-{firing}");
        if task.bound_thread_id.is_none()
            && host
                .store()
                .card(&ThreadId::new(fresh_target.clone()))
                .is_some()
        {
            task.bound_thread_id = Some(fresh_target.clone());
        }
        let target = task.bound_thread_id.clone().unwrap_or(fresh_target);
        let recorded = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .set_app_event_batch_target(&batch.id, &target);
        if let Err(err) = recorded {
            tracing::warn!(%err, "app event target not recorded; batch kept");
            return self.retry_later(&batch);
        }
        let mut batch = batch;
        batch.target_thread_id = Some(target);
        let task_id = task.id.clone();
        let reused = task.bound_thread_id.is_some();
        let result = self
            .dispatch_task_inner(
                host,
                task.clone(),
                now_ms(),
                Some(crate::runner::WebhookFiring {
                    delivery_id: &firing,
                    snapshot: &snapshot,
                    routing: &routing,
                }),
                true,
            )
            .await;
        match result {
            Ok(outcome) => {
                if outcome.dispatch_status == "gate_skipped" {
                    self.record(
                        &task,
                        &batch,
                        AppEventAttemptOutcome::Skipped,
                        Some("gate_script_nothing_to_do"),
                    );
                }
                if same_conversation
                    && !reused
                    && let Some(key) = &batch.conversation_key
                    && !outcome.thread_id.is_empty()
                {
                    let _ = self
                        .store()
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .set_app_event_thread(&task_id, key, &outcome.thread_id);
                }
                if let (Some(run), Some(connectors)) =
                    (outcome.run_id.as_deref(), host.mcp_state().connectors())
                {
                    connectors.provenance.record_source(
                        &outcome.thread_id,
                        run,
                        goat2_host_ports::connectors::provenance::TurnProvenanceSource::AppEvent,
                    );
                }
                self.finish(&batch);
            }
            Err(ScheduleError::Conflict(_)) => {
                let _ = self
                    .store()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .retry_app_event_batch(&batch.id, now_ms() + BUSY_RETRY_MS);
            }
            Err(ScheduleError::Internal(err)) => {
                // An internal failure may follow input admission: reconcile against the records
                // before deciding, so the batch never runs twice.
                tracing::warn!(%err, "app event dispatch failed internally; reconciling");
                if !host.is_shutting_down() {
                    self.reconcile_batch_without_redispatch(host, &batch);
                }
            }
            Err(err) => {
                let reason = match err {
                    ScheduleError::NotFound(_) => "routine_not_found",
                    ScheduleError::PermissionDenied(_) => "permission_denied",
                    ScheduleError::InvalidRequest(_) => "dispatch_refused",
                    _ => "dispatch_failed",
                };
                self.record(&task, &batch, AppEventAttemptOutcome::Failed, Some(reason));
                self.finish(&batch);
            }
        }
    }

    fn retry_later(&self, batch: &AppEventBatch) {
        let _ = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retry_app_event_batch(&batch.id, now_ms() + BUSY_RETRY_MS);
    }

    /// What the records say about a firing. Unknown (a log could not be read) never leads to a
    /// second dispatch.
    fn recorded_outcome(&self, host: &Host, task: &TaskRecord, batch: &AppEventBatch) -> Recorded {
        let firing = batch.firing_id();
        if let Some(run) = task
            .recent_runs
            .iter()
            .chain(task.last_run.iter())
            .find(|r| r.firing_id == firing)
        {
            return Recorded::Decided(match run.dispatch_status.as_str() {
                "gate_skipped" => AppEventAttemptOutcome::Skipped,
                "failed" => AppEventAttemptOutcome::Failed,
                _ => AppEventAttemptOutcome::Started,
            });
        }
        let mut targets: Vec<String> = Vec::new();
        for t in [
            batch.target_thread_id.clone(),
            task.bound_thread_id.clone(),
            Some(format!("thr-{firing}")),
        ]
        .into_iter()
        .flatten()
        {
            if !targets.contains(&t) {
                targets.push(t);
            }
        }
        for target in targets {
            let tid = ThreadId::new(target);
            if host.store().card(&tid).is_none() {
                continue;
            }
            match host.store().read_after(&tid, 0) {
                Ok(lines) => {
                    if lines.iter().any(|l| {
                        matches!(&l.event, LogEvent::InputAccepted(input) if input.client_request_id == firing)
                    }) {
                        return Recorded::Decided(AppEventAttemptOutcome::Started);
                    }
                }
                Err(_) => return Recorded::Unknown,
            }
        }
        Recorded::Nothing
    }

    fn reconcile_batch_without_redispatch(&self, host: &Host, batch: &AppEventBatch) {
        match self.get_task(&batch.task_id) {
            Ok(Some(task)) => match self.recorded_outcome(host, &task, batch) {
                Recorded::Decided(outcome) => {
                    if outcome != AppEventAttemptOutcome::Started {
                        self.record(&task, batch, outcome, Some("recovered"));
                    }
                    self.finish(batch);
                }
                Recorded::Nothing => self.retry_later(batch),
                Recorded::Unknown => {}
            },
            Ok(None) => self.finish(batch),
            Err(_) => {}
        }
    }

    /// A batch a previous process claimed: settle it from the records, or run it once. When a
    /// target log cannot be read the batch stays claimed for the next start (fail closed).
    pub(crate) async fn reconcile_batch(&self, host: &Host, batch: AppEventBatch) {
        let task = match self.get_task(&batch.task_id) {
            Ok(Some(task)) => task,
            Ok(None) => return self.finish(&batch),
            Err(_) => return,
        };
        match self.recorded_outcome(host, &task, &batch) {
            Recorded::Decided(outcome) => {
                if outcome != AppEventAttemptOutcome::Started {
                    self.record(&task, &batch, outcome, Some("recovered"));
                }
                self.finish(&batch);
            }
            Recorded::Nothing => self.run_batch(host, batch).await,
            Recorded::Unknown => {
                tracing::warn!("app event recovery could not read the target chat; batch kept");
            }
        }
    }
}

/// The pre-run decision for a batch.
enum Gate {
    Run,
    /// Not decidable yet (the host is still opening): keep the batch for later.
    Wait,
    Reject(&'static str),
}

/// What the records say about a batch's firing.
enum Recorded {
    Decided(AppEventAttemptOutcome),
    Nothing,
    Unknown,
}

/// The host's app event connections: chat connections and gateway endpoints (email relay and
/// GitHub webhooks).
pub struct HostAppEventCatalog {
    host: crate::core::WeakHost,
    gateway: Mutex<Option<Arc<GatewayStore>>>,
}

impl HostAppEventCatalog {
    pub fn new(host: &Host) -> Self {
        Self {
            host: host.downgrade(),
            gateway: Mutex::new(None),
        }
    }

    fn gateway(&self) -> Option<Arc<GatewayStore>> {
        self.gateway
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

fn item(
    provider: AppEventProvider,
    connection_id: String,
    label: String,
    transport: AppEventTransport,
    available: bool,
    reason: Option<&str>,
) -> AppEventCatalogItem {
    AppEventCatalogItem {
        provider,
        connection_id,
        account_id: None,
        label,
        event_types: goat2_host_ports::scheduled_tasks::app_events::default_event_types(
            provider, transport,
        )
        .iter()
        .map(|s| (*s).to_owned())
        .collect(),
        transport,
        available,
        unavailable_reason: (!available)
            .then(|| reason.unwrap_or("connection is turned off").to_owned()),
    }
}

impl AppEventCatalogSource for HostAppEventCatalog {
    fn catalog(&self) -> Vec<AppEventCatalogItem> {
        let mut out = Vec::new();
        let Some(host) = self.host.upgrade() else {
            return out;
        };
        if let Some(channels) = host.bot_channels() {
            let now = u64::try_from(now_ms()).unwrap_or(0);
            for c in channels.slack().list_connections(now).unwrap_or_default() {
                let label = c
                    .team_id
                    .clone()
                    .map_or_else(|| "Slack".to_owned(), |t| format!("Slack {t}"));
                out.push(item(
                    AppEventProvider::Slack,
                    c.connection_id,
                    label,
                    AppEventTransport::Push,
                    c.enabled,
                    None,
                ));
            }
            for c in channels.discord().list_connections().unwrap_or_default() {
                let label = c
                    .display_name
                    .clone()
                    .unwrap_or_else(|| "Discord".to_owned());
                out.push(item(
                    AppEventProvider::Discord,
                    c.connection_id,
                    label,
                    AppEventTransport::Push,
                    c.enabled,
                    None,
                ));
            }
            for c in channels.telegram().list_connections().unwrap_or_default() {
                let label = c
                    .display_name
                    .clone()
                    .unwrap_or_else(|| "Telegram".to_owned());
                out.push(item(
                    AppEventProvider::Telegram,
                    c.connection_id,
                    label,
                    AppEventTransport::Push,
                    c.enabled,
                    None,
                ));
            }
        }
        if let Some(gateway) = self.gateway() {
            let routine_ids: std::collections::BTreeSet<String> = host
                .scheduled_tasks()
                .store()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .list_tasks(None)
                .unwrap_or_default()
                .into_iter()
                .map(|t| t.id)
                .collect();
            for endpoint in gateway.load_webhook_endpoints().unwrap_or_default() {
                let id = endpoint.config.webhook_id.clone();
                if routine_ids.contains(&id) {
                    continue;
                }
                let available = !endpoint.config.held;
                let reason = Some("endpoint is on hold");
                out.push(item(
                    AppEventProvider::Email,
                    id.clone(),
                    format!("Email relay {id}"),
                    AppEventTransport::Push,
                    available,
                    reason,
                ));
                // Only endpoints that verify GitHub's delivery signature can feed GitHub routines.
                if endpoint.scheme != crate::gateway::webhooks::WebhookAuthScheme::GitHub {
                    continue;
                }
                out.push(item(
                    AppEventProvider::Github,
                    id.clone(),
                    format!("GitHub webhook {id}"),
                    AppEventTransport::Push,
                    available,
                    reason,
                ));
            }
        }

        out
    }

    fn attach_gateway(&self, gateway: Arc<GatewayStore>) {
        *self.gateway.lock().unwrap_or_else(|p| p.into_inner()) = Some(gateway);
    }

    fn delivery_signature_verified(&self, delivery_id: &str) -> Result<bool, String> {
        match self.gateway() {
            Some(g) => g
                .delivery_signature_verified(delivery_id)
                .map_err(|e| format!("signature proof unreadable: {}", e.kind())),
            None => Ok(false),
        }
    }

    fn knows_gateway_endpoints(&self) -> bool {
        self.gateway().is_some()
    }
}
