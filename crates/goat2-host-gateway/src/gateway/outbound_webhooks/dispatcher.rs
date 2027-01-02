//! The outbound webhook worker: persists bus events as deliveries, posts them through the
//! [NetGuard] with pinned DNS, signs every attempt and schedules retries durably (B-07).

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

use tokio::sync::{Notify, mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};

use super::net_guard::{NetGuard, NetGuardError};
use super::store::{
    AttemptOutcome, AttemptRecord, DeliveryRecord, NextStep, OutboundWebhookStore,
    SubscriptionRecord, SubscriptionSecrets,
};
use super::{
    ATTEMPT_HEADER, BACKOFF_BASE_MS, BUS_CAPACITY, DELIVERY_HEADER, EVENT_HEADER, EVENT_ID_HEADER,
    MAX_ATTEMPTS, MAX_SECRET_BYTES, MIN_SECRET_BYTES, OutboundEvent, OutboundEventBus,
    OutboundEventKind, PayloadMode, RETRY_AFTER_CAP_MS, SIGNATURE_HEADER, TIMESTAMP_HEADER,
    USER_AGENT, is_retryable_status, retry_delay_ms, sign_payload,
};
use crate::gateway::store::GatewayStoreError;
use crate::gateway::webhooks::WebhookSecret;

/// Milliseconds since the Unix epoch.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Longest subscription name, in characters.
pub const MAX_NAME_CHARS: usize = 120;
/// Most deliveries one listing returns.
pub const MAX_LIST_DELIVERIES: usize = 200;
/// How often the worker prunes the delivery log.
const PRUNE_INTERVAL_MS: u64 = 60 * 60_000;
/// How long [OutboundWebhookDispatcher::shutdown] waits for each worker task before aborting it.
pub const SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);

/// Worker limits.
#[derive(Debug, Clone)]
pub struct DispatcherConfig {
    /// Bound on one request, connect to last byte of the response head.
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    /// Deliveries posted at once.
    pub max_concurrency: usize,
    /// Deliveries claimed per pass.
    pub claim_batch: usize,
    /// Method-preserving redirects (307/308) followed per attempt, each re-checked.
    pub max_redirects: usize,
    /// How long finished deliveries stay in the log.
    pub retention_ms: u64,
    /// Longest the idle worker sleeps before it looks for due retries again.
    pub idle_poll: Duration,
}

impl Default for DispatcherConfig {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(5),
            max_concurrency: 4,
            claim_batch: 16,
            max_redirects: 3,
            retention_ms: 7 * 24 * 60 * 60_000,
            idle_poll: Duration::from_secs(60),
        }
    }
}

/// Value-free error of the subscription API.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutboundWebhookError {
    #[error("{0}")]
    InvalidUrl(NetGuardError),
    #[error("at least one event type is required")]
    NoEvents,
    #[error("unknown event type")]
    UnknownEvent,
    #[error("signing secret must be 16 to 256 bytes")]
    InvalidSecret,
    #[error("subscription name too long")]
    InvalidName,
    #[error("subscription not found")]
    NotFound,
    #[error("outbound webhook store failed: {0}")]
    Store(&'static str),
}

impl OutboundWebhookError {
    /// Stable code for API responses.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidUrl(e) => e.code(),
            Self::NoEvents => "no_events",
            Self::UnknownEvent => "unknown_event",
            Self::InvalidSecret => "invalid_secret",
            Self::InvalidName => "invalid_name",
            Self::NotFound => "not_found",
            Self::Store(kind) => kind,
        }
    }

    /// Whether the caller's input was at fault.
    pub const fn is_client_error(&self) -> bool {
        !matches!(self, Self::Store(_))
    }
}

impl From<GatewayStoreError> for OutboundWebhookError {
    fn from(error: GatewayStoreError) -> Self {
        Self::Store(error.kind())
    }
}

/// Request to create a subscription. Without `secret` the host generates one and returns it once.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSubscription {
    #[serde(default)]
    pub name: Option<String>,
    pub url: String,
    pub events: Vec<String>,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    /// What its payloads carry; `full` unless the caller asks for `safe_generic`.
    #[serde(default)]
    pub payload: PayloadMode,
}

fn enabled_default() -> bool {
    true
}

impl std::fmt::Debug for CreateSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateSubscription")
            .field("name", &self.name)
            .field("events", &self.events)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

/// A subscription as the API shows it: the URL's origin only, never the secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionView {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub url: String,
    pub events: Vec<OutboundEventKind>,
    pub enabled: bool,
    pub payload: PayloadMode,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl From<SubscriptionRecord> for SubscriptionView {
    fn from(r: SubscriptionRecord) -> Self {
        Self {
            id: r.id,
            name: r.name,
            url: r.url_display,
            events: r.events,
            enabled: r.enabled,
            payload: PayloadMode::Full,
            created_at_ms: r.created_at_ms,
            updated_at_ms: r.updated_at_ms,
        }
    }
}

/// The created subscription; `secret` is present only when the host generated it, and this is
/// the only response that ever carries it.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedSubscription {
    pub subscription: SubscriptionView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

impl std::fmt::Debug for CreatedSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedSubscription")
            .field("subscription", &self.subscription)
            .finish_non_exhaustive()
    }
}

/// One attempt as the API shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptView {
    pub attempt: u32,
    pub started_at_ms: u64,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One delivery as the API shows it (the body stays in the store).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryView {
    pub id: String,
    pub event_id: String,
    pub event_type: OutboundEventKind,
    pub status: &'static str,
    pub attempts: u32,
    pub next_attempt_at_ms: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_status_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_latency_ms: Option<u64>,
    pub attempt_log: Vec<AttemptView>,
}

/// What one HTTP exchange came to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SendResult {
    status: Option<u16>,
    error: Option<String>,
    retryable: bool,
    retry_after_ms: Option<u64>,
}

impl SendResult {
    fn ok(status: u16) -> Self {
        Self {
            status: Some(status),
            error: None,
            retryable: false,
            retry_after_ms: None,
        }
    }

    fn fail(code: impl Into<String>, retryable: bool) -> Self {
        Self {
            status: None,
            error: Some(code.into()),
            retryable,
            retry_after_ms: None,
        }
    }

    fn guard(error: NetGuardError) -> Self {
        // A DNS failure may be transient; every policy refusal is final.
        Self::fail(error.code(), error == NetGuardError::DnsFailed)
    }
}

/// Resolves once [OutboundWebhookDispatcher::shutdown] has started (or the dispatcher is gone).
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopped| *stopped).await;
}

fn is_stopped(stop: &watch::Receiver<bool>) -> bool {
    *stop.borrow()
}

/// The outbound webhook service: subscription API, bus and delivery worker.
pub struct OutboundWebhookDispatcher {
    store: Arc<OutboundWebhookStore>,
    guard: NetGuard,
    bus: OutboundEventBus,
    clock: Clock,
    config: DispatcherConfig,
    wake: Notify,
    /// Set once by [Self::shutdown]; the worker tasks and running passes watch it.
    stop: watch::Sender<bool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Serializes subscription changes with the bus's active flag they refresh.
    admin: Mutex<()>,
}

impl std::fmt::Debug for OutboundWebhookDispatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutboundWebhookDispatcher")
            .field("guard", &self.guard)
            .field("bus", &self.bus)
            .finish_non_exhaustive()
    }
}

/// The system clock in Unix milliseconds.
pub fn system_clock() -> Clock {
    Arc::new(goat2_host_kit::primitives::now_ms)
}

impl OutboundWebhookDispatcher {
    /// Builds the service over `store`, recovers deliveries a crash left in flight and returns the
    /// bus receiver for [Self::spawn].
    pub fn new(
        store: Arc<OutboundWebhookStore>,
        guard: NetGuard,
        clock: Clock,
        config: DispatcherConfig,
    ) -> Result<(Arc<Self>, mpsc::Receiver<OutboundEvent>), OutboundWebhookError> {
        let (bus, rx) = OutboundEventBus::channel(BUS_CAPACITY);
        store.recover_in_flight(clock())?;
        let dispatcher = Arc::new(Self {
            store,
            guard,
            bus,
            clock,
            config,
            wake: Notify::new(),
            stop: watch::channel(false).0,
            tasks: Mutex::new(Vec::new()),
            admin: Mutex::new(()),
        });
        dispatcher.refresh_active()?;
        Ok((dispatcher, rx))
    }

    /// The bus host parts publish to.
    pub fn bus(&self) -> &OutboundEventBus {
        &self.bus
    }

    pub fn store(&self) -> &Arc<OutboundWebhookStore> {
        &self.store
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Recomputes which kinds the bus lets through: those an enabled subscription lists, none
    /// once shutdown started.
    fn refresh_active(&self) -> Result<(), OutboundWebhookError> {
        let mut mask = 0u16;
        for subscription in self.store.list_subscriptions()? {
            if subscription.enabled {
                mask = subscription
                    .events
                    .iter()
                    .fold(mask, |m, kind| m | kind.bit());
            }
        }
        if *self.stop.borrow() {
            mask = 0;
        }
        self.bus.set_subscribed(mask);
        Ok(())
    }

    fn view(&self, record: SubscriptionRecord) -> Result<SubscriptionView, OutboundWebhookError> {
        let payload = self.store.payload_mode(&record.id)?;
        Ok(SubscriptionView {
            payload,
            ..record.into()
        })
    }

    /// Validates and stores a subscription. The URL is checked for syntax and policy here; its
    /// addresses are checked on every attempt, since DNS may change.
    pub fn create_subscription(
        &self,
        input: CreateSubscription,
    ) -> Result<CreatedSubscription, OutboundWebhookError> {
        let url = self
            .guard
            .validate_url(input.url.trim())
            .map_err(OutboundWebhookError::InvalidUrl)?;
        let mut events = Vec::with_capacity(input.events.len());
        for raw in &input.events {
            events.push(OutboundEventKind::parse(raw).ok_or(OutboundWebhookError::UnknownEvent)?);
        }
        events.sort();
        events.dedup();
        if events.is_empty() {
            return Err(OutboundWebhookError::NoEvents);
        }
        let name = input
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty());
        if name
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_NAME_CHARS || n.chars().any(char::is_control))
        {
            return Err(OutboundWebhookError::InvalidName);
        }
        let (secret_bytes, generated) = match input.secret {
            Some(given) => (given.into_bytes(), None),
            None => {
                let raw: [u8; 32] = rand::random();
                let text = format!("whsec_{}", URL_SAFE_NO_PAD.encode(raw));
                (text.clone().into_bytes(), Some(text))
            }
        };
        if !(MIN_SECRET_BYTES..=MAX_SECRET_BYTES).contains(&secret_bytes.len()) {
            return Err(OutboundWebhookError::InvalidSecret);
        }
        let secret =
            WebhookSecret::new(secret_bytes).map_err(|_| OutboundWebhookError::InvalidSecret)?;
        let _admin = self.admin.lock().unwrap_or_else(|p| p.into_inner());
        let now = self.now();
        let record = SubscriptionRecord {
            id: format!("owh_{}", uuid::Uuid::new_v4().simple()),
            name,
            url_display: url.origin().ascii_serialization(),
            events,
            enabled: input.enabled,
            created_at_ms: now,
            updated_at_ms: now,
        };
        // The row and its payload mode commit together: no event can fan out to a
        // safe_generic subscription with the full payload, even after a crash.
        self.store.create_subscription_with_payload(
            &record,
            url.as_str(),
            &secret,
            input.payload,
        )?;
        self.refresh_active()?;
        Ok(CreatedSubscription {
            subscription: self.view(record)?,
            secret: generated,
        })
    }

    pub fn list_subscriptions(&self) -> Result<Vec<SubscriptionView>, OutboundWebhookError> {
        self.store
            .list_subscriptions()?
            .into_iter()
            .map(|record| self.view(record))
            .collect()
    }

    pub fn set_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<SubscriptionView, OutboundWebhookError> {
        let _admin = self.admin.lock().unwrap_or_else(|p| p.into_inner());
        if !self
            .store
            .set_subscription_enabled(id, enabled, self.now())?
        {
            return Err(OutboundWebhookError::NotFound);
        }
        self.refresh_active()?;
        if enabled {
            // Deliveries queued while it was paused are due again.
            self.wake.notify_one();
        }
        let record = self
            .store
            .get_subscription(id)?
            .ok_or(OutboundWebhookError::NotFound)?;
        self.view(record)
    }

    pub fn delete_subscription(&self, id: &str) -> Result<(), OutboundWebhookError> {
        let _admin = self.admin.lock().unwrap_or_else(|p| p.into_inner());
        if !self.store.delete_subscription(id)? {
            return Err(OutboundWebhookError::NotFound);
        }
        self.refresh_active()
    }

    /// A subscription's delivery log, newest first.
    pub fn deliveries(
        &self,
        subscription_id: &str,
        limit: usize,
    ) -> Result<Vec<DeliveryView>, OutboundWebhookError> {
        if self.store.get_subscription(subscription_id)?.is_none() {
            return Err(OutboundWebhookError::NotFound);
        }
        let mut out = Vec::new();
        for d in self
            .store
            .deliveries_for(subscription_id, limit.clamp(1, MAX_LIST_DELIVERIES))?
        {
            let attempt_log = self
                .store
                .attempts_for(&d.id)?
                .into_iter()
                .map(|a| AttemptView {
                    attempt: a.attempt,
                    started_at_ms: a.started_at_ms,
                    latency_ms: a.latency_ms,
                    status_code: a.status_code,
                    outcome: a.outcome.as_str(),
                    error: a.error,
                })
                .collect();
            out.push(DeliveryView {
                id: d.id,
                event_id: d.event_id,
                event_type: d.event_kind,
                status: d.status.as_str(),
                attempts: d.attempts,
                next_attempt_at_ms: d.next_attempt_at_ms,
                created_at_ms: d.created_at_ms,
                updated_at_ms: d.updated_at_ms,
                last_status_code: d.last_status_code,
                last_error: d.last_error,
                last_latency_ms: d.last_latency_ms,
                attempt_log,
            });
        }
        Ok(out)
    }

    /// Persists an event as one delivery per matching enabled subscription and wakes the worker.
    pub fn ingest(&self, event: &OutboundEvent) -> Result<usize, OutboundWebhookError> {
        let inserted = self.store.enqueue_event_bodies(
            &event.id,
            event.kind,
            &event.body(),
            &event.generic_body(),
            self.now(),
        )?;
        if inserted > 0 {
            self.wake.notify_one();
        }
        Ok(inserted)
    }

    /// One pass: claims due deliveries and attempts each (at most [DispatcherConfig::max_concurrency]
    /// at once). Returns how many attempts finished. When [Self::shutdown] starts, attempts still
    /// running are aborted and awaited before this returns; their deliveries stay in flight and the
    /// next start sends them again (at-least-once).
    pub async fn run_due(self: &Arc<Self>) -> usize {
        let mut stop = self.stop.subscribe();
        let mut total = 0;
        loop {
            if is_stopped(&stop) {
                return total;
            }
            let claimed = match self
                .store
                .claim_due(self.now(), self.config.claim_batch.max(1))
            {
                Ok(claimed) => claimed,
                Err(error) => {
                    tracing::warn!(kind = error.kind(), "outbound webhook claim failed");
                    return total;
                }
            };
            if claimed.is_empty() {
                return total;
            }
            let mut set = JoinSet::new();
            let mut queue = claimed.into_iter();
            loop {
                while set.len() < self.config.max_concurrency.max(1) {
                    let Some(delivery) = queue.next() else { break };
                    let this = Arc::clone(self);
                    set.spawn(async move { this.attempt(delivery).await });
                }
                let joined = tokio::select! {
                    biased;
                    () = stopped(&mut stop) => {
                        set.abort_all();
                        while set.join_next().await.is_some() {}
                        return total;
                    }
                    joined = set.join_next() => joined,
                };
                match joined {
                    Some(Ok(())) => total += 1,
                    Some(Err(_)) => {
                        tracing::error!("outbound webhook attempt task failed");
                    }
                    None => break,
                }
            }
        }
    }

    /// Starts the worker: one task persists published events as they arrive, another attempts due
    /// deliveries, sleeps until the next retry is due (at most [DispatcherConfig::idle_poll]) and
    /// prunes the log. Both stop on [Self::shutdown].
    pub fn spawn(self: &Arc<Self>, mut rx: mpsc::Receiver<OutboundEvent>) {
        let this = Arc::clone(self);
        let mut stop = self.stop.subscribe();
        let ingest = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = stopped(&mut stop) => break,
                    received = rx.recv() => match received {
                        Some(event) => this.ingest_logged(&event),
                        None => break,
                    },
                }
            }
            // Events accepted before the stop are persisted, not lost.
            rx.close();
            while let Ok(event) = rx.try_recv() {
                this.ingest_logged(&event);
            }
        });
        let this = Arc::clone(self);
        let mut stop = self.stop.subscribe();
        let deliver = tokio::spawn(async move {
            let mut last_prune = 0u64;
            while !is_stopped(&stop) {
                this.run_due().await;
                let now = this.now();
                if now.saturating_sub(last_prune) >= PRUNE_INTERVAL_MS {
                    last_prune = now;
                    if let Err(error) = this.store.prune(now, this.config.retention_ms) {
                        tracing::warn!(kind = error.kind(), "outbound webhook prune failed");
                    }
                }
                let wait = match this.store.next_due_at() {
                    Ok(Some(at)) => Duration::from_millis(at.saturating_sub(this.now())),
                    _ => this.config.idle_poll,
                }
                .min(this.config.idle_poll);
                tokio::select! {
                    biased;
                    () = stopped(&mut stop) => break,
                    () = this.wake.notified() => {}
                    () = tokio::time::sleep(wait) => {}
                }
            }
        });
        self.tasks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .extend([ingest, deliver]);
    }

    /// Stops the worker: publishers are turned away, events already accepted are persisted,
    /// running attempts are aborted, and both tasks are awaited (each bounded by
    /// [SHUTDOWN_BUDGET], then aborted). Idempotent.
    pub async fn shutdown(&self) {
        {
            // Under the admin lock, so a subscription change cannot turn the bus back on after.
            let _admin = self.admin.lock().unwrap_or_else(|p| p.into_inner());
            self.stop.send_replace(true);
            self.bus.set_active(false);
        }
        let tasks: Vec<_> = self
            .tasks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
            .collect();
        for mut task in tasks {
            if tokio::time::timeout(SHUTDOWN_BUDGET, &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
    }

    fn ingest_logged(&self, event: &OutboundEvent) {
        if let Err(error) = self.ingest(event) {
            tracing::warn!(
                code = error.code(),
                event = event.kind.as_str(),
                "outbound webhook event not queued"
            );
        }
    }

    pub(super) async fn attempt(&self, delivery: DeliveryRecord) {
        // Disabled after the claim: hand it back untouched; it resumes with its subscription.
        match self.store.get_subscription(&delivery.subscription_id) {
            Ok(Some(subscription)) if !subscription.enabled => {
                let _ = self.store.release_claim(&delivery.id, self.now());
                return;
            }
            _ => {}
        }
        let attempt = delivery.attempts.saturating_add(1);
        let started_at_ms = self.now();
        let started = Instant::now();
        let result = match self.store.subscription_secrets(&delivery.subscription_id) {
            Ok(Some(secrets)) => self.send(&secrets, &delivery, attempt).await,
            Ok(None) => SendResult::fail("subscription_missing", false),
            Err(_) => SendResult::fail("secret_unavailable", true),
        };
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let succeeded = result.error.is_none();
        let next = if succeeded {
            NextStep::Succeeded
        } else if result.retryable && attempt < MAX_ATTEMPTS {
            let backoff = retry_delay_ms(attempt, rand::random::<f64>());
            let hinted = result.retry_after_ms.unwrap_or(0).min(RETRY_AFTER_CAP_MS);
            NextStep::RetryAt(self.now().saturating_add(backoff.max(hinted)))
        } else {
            NextStep::Failed
        };
        let outcome = match next {
            NextStep::Succeeded => AttemptOutcome::Succeeded,
            NextStep::RetryAt(_) => AttemptOutcome::Retrying,
            NextStep::Failed => AttemptOutcome::Failed,
        };
        let record = AttemptRecord {
            delivery_id: delivery.id.clone(),
            attempt,
            started_at_ms,
            latency_ms,
            status_code: result.status,
            outcome,
            error: result.error,
        };
        if let Err(error) = self.store.record_attempt(&record, next) {
            // Never strand the delivery in flight: hand it back for another attempt after the
            // base backoff (at-least-once; receivers dedupe on the delivery id).
            tracing::warn!(kind = error.kind(), "outbound webhook attempt not recorded");
            let retry_at = self.now().saturating_add(BACKOFF_BASE_MS);
            if self.store.release_claim(&delivery.id, retry_at).is_err() {
                tracing::warn!("outbound webhook delivery left in flight until the next start");
            }
        }
    }

    async fn send(
        &self,
        secrets: &SubscriptionSecrets,
        delivery: &DeliveryRecord,
        attempt: u32,
    ) -> SendResult {
        if let Err(hold) = goat2_host_secrets::scan_outbound_egress(
            "outbound_webhook",
            &delivery.id,
            &delivery.body,
        ) {
            return SendResult::fail(hold.code, false);
        }
        let mut url = match self.guard.validate_url(&secrets.url) {
            Ok(url) => url,
            Err(error) => return SendResult::guard(error),
        };
        let mut hops = 0usize;
        loop {
            let target = match self.guard.resolve(&url).await {
                Ok(target) => target,
                Err(error) => return SendResult::guard(error),
            };
            let client =
                match goat2_host_kit::outbound::hardened_client_builder_for(&target.url, None)
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .https_only(!self.guard.allows_http())
                    .timeout(self.config.request_timeout)
                    .connect_timeout(self.config.connect_timeout)
                    .user_agent(USER_AGENT)
                    .resolve_to_addrs(&target.host, &target.addrs)
                    .build()
                {
                    Ok(client) => client,
                    Err(_) => return SendResult::fail("client_unavailable", true),
                };
            let timestamp = self.now() / 1000;
            let signature = sign_payload(&secrets.secret, timestamp, &delivery.body);
            let response = client
                .post(target.url.clone())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(EVENT_HEADER, delivery.event_kind.as_str())
                .header(EVENT_ID_HEADER, &delivery.event_id)
                .header(DELIVERY_HEADER, &delivery.id)
                .header(ATTEMPT_HEADER, attempt.to_string())
                .header(TIMESTAMP_HEADER, timestamp.to_string())
                .header(SIGNATURE_HEADER, signature)
                .body(delivery.body.clone())
                .send()
                .await;
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    let _ =
                        goat2_host_kit::outbound::observe_reqwest_error(&target.url, &error, None);
                    if error.is_timeout() {
                        return SendResult::fail("timeout", true);
                    }
                    if error.is_connect() {
                        return SendResult::fail("connect_failed", true);
                    }
                    return SendResult::fail("request_failed", true);
                }
            };
            let status = response.status().as_u16();
            if (200..300).contains(&status) {
                return SendResult::ok(status);
            }
            if matches!(status, 307 | 308) {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let Some(location) = location else {
                    return SendResult {
                        status: Some(status),
                        ..SendResult::fail("redirect_without_location", false)
                    };
                };
                if hops >= self.config.max_redirects {
                    return SendResult {
                        status: Some(status),
                        ..SendResult::fail("too_many_redirects", false)
                    };
                }
                hops += 1;
                url = match self.guard.validate_redirect(&url, &location) {
                    Ok(next) => next,
                    Err(error) => {
                        return SendResult {
                            status: Some(status),
                            ..SendResult::guard(error)
                        };
                    }
                };
                continue;
            }
            if (300..400).contains(&status) {
                return SendResult {
                    status: Some(status),
                    ..SendResult::fail("redirect_not_followed", false)
                };
            }
            let retry_after_ms = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|secs| secs.saturating_mul(1000));
            return SendResult {
                status: Some(status),
                error: Some(format!("http_{status}")),
                retryable: is_retryable_status(status),
                retry_after_ms,
            };
        }
    }
}
