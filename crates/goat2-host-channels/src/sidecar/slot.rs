//! Supervised pluggable HTTP+SSE external bot sidecar slot.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Utc;
use goat2_contracts::sidecar::{
    SidecarEventEnvelope, SidecarOutboundMessage, SidecarSlotState, SidecarSlotSummary,
};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use super::client::{SidecarHttpClient, SidecarOutboundAck, SseStreamItem};
use super::config::{SidecarBackpressure, SidecarSlotConfig, ValidatedSidecarConfig};
use super::{SidecarError, redact_sidecar_message};

/// Abstraction implemented by pluggable external bot sidecar slots.
#[async_trait]
pub trait ExternalBotSidecar: Send + Sync {
    /// Stable slot identifier.
    fn slot_id(&self) -> &str;

    /// Returns a point-in-time snapshot of slot state, health, and counters.
    fn summary(&self) -> SidecarSlotSummary;

    /// Dispatches an outbound JSON message to the sidecar with bounded concurrency.
    async fn send_message(
        &self,
        message: SidecarOutboundMessage,
    ) -> Result<SidecarOutboundAck, SidecarError>;

    /// Gracefully and idempotently stops the sidecar slot and drains background tasks.
    async fn stop(&self) -> Result<(), SidecarError>;
}

/// Supplies the durable resume cursor a slot sends as `Last-Event-ID` on every SSE connect and
/// reconnect, so an event the host has not committed yet is sent again after a reconnect.
pub trait SidecarCursorProvider: Send + Sync {
    fn committed_last_event_id(&self, slot_id: &str) -> Option<String>;
}

struct SlotStateInner {
    state: SidecarSlotState,
    healthy: bool,
    sse_connected: bool,
    health_probe_ok: Option<bool>,
    consecutive_failures: u32,
    reconnect_count: u64,
    events_received: u64,
    events_dropped: u64,
    last_event_id: Option<String>,
    last_heartbeat_ms: Option<i64>,
    last_sse_activity: Option<Instant>,
    last_health_ok: Option<Instant>,
    last_error: Option<String>,
    server_retry_ms: Option<u64>,
}

impl SlotStateInner {
    fn new() -> Self {
        Self {
            state: SidecarSlotState::Starting,
            healthy: false,
            sse_connected: false,
            health_probe_ok: None,
            consecutive_failures: 0,
            reconnect_count: 0,
            events_received: 0,
            events_dropped: 0,
            last_event_id: None,
            last_heartbeat_ms: None,
            last_sse_activity: None,
            last_health_ok: None,
            last_error: None,
            server_retry_ms: None,
        }
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self.state,
            SidecarSlotState::Stopping | SidecarSlotState::Stopped | SidecarSlotState::Failed
        )
    }

    fn sse_is_fresh(&self, now: Instant, heartbeat_timeout: Duration) -> bool {
        self.sse_connected
            && self
                .last_sse_activity
                .is_some_and(|last| now.saturating_duration_since(last) <= heartbeat_timeout)
    }

    fn health_is_fresh(&self, now: Instant, heartbeat_timeout: Duration) -> bool {
        match self.health_probe_ok {
            Some(false) => false,
            Some(true) => self
                .last_health_ok
                .is_some_and(|last| now.saturating_duration_since(last) <= heartbeat_timeout),
            None => true,
        }
    }
}

struct SlotTasks {
    sse_handle: JoinHandle<()>,
    watchdog_handle: JoinHandle<()>,
}

struct SlotShared {
    config: ValidatedSidecarConfig,
    client: SidecarHttpClient,
    outbound_sem: Arc<Semaphore>,
    /// When set, the committed cursor every (re)connect resumes from (instead of the last id read).
    cursor: Option<Arc<dyn SidecarCursorProvider>>,
    /// Drops the open SSE stream and reconnects at once (a stored permit survives a busy loop).
    reconnect_notify: Notify,
    /// Signaled only on explicit `stop()` so `send_message` returns `SlotStopped` only when stopping/stopped.
    shutdown_tx: watch::Sender<bool>,
    /// Signaled on both `stop()` and terminal `Failed` transitions so background SSE and watchdog
    /// tasks cancel and exit immediately.
    halt_tx: watch::Sender<bool>,
    state: Mutex<SlotStateInner>,
    state_notify: Notify,
    tasks: tokio::sync::Mutex<Option<SlotTasks>>,
}

impl SlotShared {
    fn summary(&self) -> SidecarSlotSummary {
        let guard = self.state.lock().expect("sidecar state lock poisoned");
        SidecarSlotSummary {
            id: self.config.slot_id.clone(),
            display_name: self.config.display_name.clone(),
            base_url: self.config.endpoint.sanitized_base_url().to_owned(),
            state: guard.state,
            healthy: guard.healthy,
            backpressure_policy: self.config.backpressure_policy.contract_policy(),
            consecutive_failures: guard.consecutive_failures,
            reconnect_count: guard.reconnect_count,
            events_received: guard.events_received,
            events_dropped: guard.events_dropped,
            last_event_id: guard.last_event_id.clone(),
            last_heartbeat_ms: guard.last_heartbeat_ms,
            last_error: guard.last_error.clone(),
        }
    }

    fn redact_error(&self, err: &SidecarError) -> String {
        redact_sidecar_message(&err.to_string(), Some(&self.config.bearer_token))
    }

    fn update_state<F>(&self, f: F)
    where
        F: FnOnce(&mut SlotStateInner),
    {
        let mut guard = self.state.lock().expect("sidecar state lock poisoned");
        f(&mut guard);
        drop(guard);
        self.state_notify.notify_waiters();
    }
}

/// Supervised loopback HTTP+SSE external bot sidecar slot.
pub struct SidecarSlot {
    shared: Arc<SlotShared>,
}

impl std::fmt::Debug for SidecarSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidecarSlot")
            .field("summary", &self.summary())
            .finish()
    }
}

impl SidecarSlot {
    /// Validates `config` and starts the SSE listener and health/heartbeat watchdog tasks.
    ///
    /// Returns the slot handle and the bounded inbound event receiver.
    pub fn start(
        config: SidecarSlotConfig,
    ) -> Result<(Arc<Self>, mpsc::Receiver<SidecarEventEnvelope>), SidecarError> {
        Self::start_with_cursor(config, None)
    }

    /// Like [`SidecarSlot::start`], resuming every SSE connect from `cursor` when one is given.
    pub fn start_with_cursor(
        config: SidecarSlotConfig,
        cursor: Option<Arc<dyn SidecarCursorProvider>>,
    ) -> Result<(Arc<Self>, mpsc::Receiver<SidecarEventEnvelope>), SidecarError> {
        let validated = config.validate()?;
        let (event_tx, event_rx) = mpsc::channel(validated.inbound_queue_capacity);
        let (shutdown_tx, _shutdown_rx) = watch::channel(false);
        let (halt_tx, halt_rx) = watch::channel(false);

        let client = SidecarHttpClient::new(validated.clone());
        let outbound_sem = Arc::new(Semaphore::new(validated.max_concurrent_outbound));

        let shared = Arc::new(SlotShared {
            config: validated,
            client,
            outbound_sem,
            cursor,
            reconnect_notify: Notify::new(),
            shutdown_tx,
            halt_tx,
            state: Mutex::new(SlotStateInner::new()),
            state_notify: Notify::new(),
            tasks: tokio::sync::Mutex::new(None),
        });

        let sse_handle = tokio::spawn(run_sse_loop(Arc::clone(&shared), event_tx, halt_rx.clone()));
        let watchdog_handle = tokio::spawn(run_watchdog_loop(Arc::clone(&shared), halt_rx));

        {
            let mut tasks = shared.tasks.try_lock().expect("fresh tasks lock");
            *tasks = Some(SlotTasks {
                sse_handle,
                watchdog_handle,
            });
        }

        Ok((Arc::new(Self { shared }), event_rx))
    }

    /// Stable slot identifier.
    pub fn slot_id(&self) -> &str {
        &self.shared.config.slot_id
    }

    /// Returns a point-in-time snapshot of slot state, health, and counters.
    pub fn summary(&self) -> SidecarSlotSummary {
        self.shared.summary()
    }

    /// Waits until the slot's summary satisfies `predicate`, or returns a timeout error.
    pub async fn wait_for_summary<F>(
        &self,
        timeout: Duration,
        mut predicate: F,
    ) -> Result<SidecarSlotSummary, SidecarError>
    where
        F: FnMut(&SidecarSlotSummary) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            let notified = self.shared.state_notify.notified();
            let current = self.summary();
            if predicate(&current) {
                return Ok(current);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(SidecarError::Timeout(
                    "waiting for sidecar state transition",
                ));
            }
            if tokio::time::timeout(remaining, notified).await.is_err() {
                let final_check = self.summary();
                if predicate(&final_check) {
                    return Ok(final_check);
                }
                return Err(SidecarError::Timeout(
                    "waiting for sidecar state transition",
                ));
            }
        }
    }

    /// Dispatches an outbound JSON message to the sidecar with bounded concurrency.
    pub async fn send_message(
        &self,
        message: SidecarOutboundMessage,
    ) -> Result<SidecarOutboundAck, SidecarError> {
        let mut shutdown_rx = self.shared.shutdown_tx.subscribe();
        if *shutdown_rx.borrow() {
            return Err(SidecarError::SlotStopped);
        }
        {
            let guard = self
                .shared
                .state
                .lock()
                .expect("sidecar state lock poisoned");
            if matches!(
                guard.state,
                SidecarSlotState::Stopping | SidecarSlotState::Stopped
            ) {
                return Err(SidecarError::SlotStopped);
            }
        }

        let _permit = tokio::select! {
            _ = wait_for_shutdown(&mut shutdown_rx) => {
                return Err(SidecarError::SlotStopped);
            }
            res = tokio::time::timeout(
                self.shared.config.request_timeout,
                Arc::clone(&self.shared.outbound_sem).acquire_owned(),
            ) => {
                match res {
                    Ok(Ok(permit)) => permit,
                    Ok(Err(_)) => return Err(SidecarError::SlotStopped),
                    Err(_) => return Err(SidecarError::Timeout("acquiring outbound concurrency permit")),
                }
            }
        };

        if *shutdown_rx.borrow() {
            return Err(SidecarError::SlotStopped);
        }

        let result = self.shared.client.send_message(&message).await;
        // A sidecar that echoes the bearer token in its acknowledgement never hands it on.
        let result = result.map(|mut ack| {
            ack.body = ack
                .body
                .map(|b| super::strip_bearer_echo_json(b, &self.shared.config.bearer_token));
            ack
        });
        if let Err(ref err) = result {
            let is_auth_failure = matches!(err, SidecarError::Unauthorized { .. });
            let redacted = self.shared.redact_error(err);
            self.shared.update_state(|st| {
                if !st.is_terminal() {
                    st.last_error = Some(redacted);
                    if is_auth_failure {
                        st.state = SidecarSlotState::Failed;
                        st.healthy = false;
                        st.sse_connected = false;
                    }
                }
            });
            if is_auth_failure {
                let _ = self.shared.halt_tx.send(true);
            }
        }
        result
    }

    /// Gracefully and idempotently stops the sidecar slot, notifies `POST <shutdown_path>`,
    /// and drains background tasks within the configured shutdown timeout.
    pub async fn stop(&self) -> Result<(), SidecarError> {
        self.stop_inner(true).await
    }

    /// Stops the slot's background tasks without sending `POST <shutdown_path>`: the sidecar
    /// process keeps running (host shutdown, a settings change, or a stream reconnect).
    pub async fn halt(&self) {
        // stop_inner never fails: the shutdown notification it skips here is its only error path.
        let _ = self.stop_inner(false).await;
    }

    /// Asks the SSE task to drop its open stream and reconnect at once (resuming from the
    /// committed cursor). The sidecar is not told to shut down.
    pub fn request_reconnect(&self) {
        self.shared.reconnect_notify.notify_one();
    }

    async fn stop_inner(&self, notify_sidecar: bool) -> Result<(), SidecarError> {
        {
            let mut guard = self
                .shared
                .state
                .lock()
                .expect("sidecar state lock poisoned");
            if guard.state == SidecarSlotState::Stopped {
                return Ok(());
            }
            guard.state = SidecarSlotState::Stopping;
            guard.healthy = false;
        }
        self.shared.state_notify.notify_waiters();

        let _ = self.shared.shutdown_tx.send(true);
        let _ = self.shared.halt_tx.send(true);

        // Hold the tasks mutex across shutdown notification and task draining so concurrent
        // stop() callers block until draining has finished and state is Stopped.
        let mut tasks_guard = self.shared.tasks.lock().await;
        if let Some(tasks) = tasks_guard.take() {
            if notify_sidecar && let Err(err) = self.shared.client.notify_shutdown().await {
                let redacted = self.shared.redact_error(&err);
                debug!(
                    slot_id = %self.shared.config.slot_id,
                    error = %redacted,
                    "best-effort sidecar shutdown notification did not succeed"
                );
            }

            let drain_timeout = self.shared.config.shutdown_timeout;
            tokio::join!(
                await_or_abort(tasks.sse_handle, drain_timeout),
                await_or_abort(tasks.watchdog_handle, drain_timeout),
            );
        }

        self.shared.update_state(|st| {
            st.state = SidecarSlotState::Stopped;
            st.healthy = false;
            st.sse_connected = false;
        });
        drop(tasks_guard);

        Ok(())
    }
}

#[async_trait]
impl ExternalBotSidecar for SidecarSlot {
    fn slot_id(&self) -> &str {
        SidecarSlot::slot_id(self)
    }

    fn summary(&self) -> SidecarSlotSummary {
        SidecarSlot::summary(self)
    }

    async fn send_message(
        &self,
        message: SidecarOutboundMessage,
    ) -> Result<SidecarOutboundAck, SidecarError> {
        SidecarSlot::send_message(self, message).await
    }

    async fn stop(&self) -> Result<(), SidecarError> {
        SidecarSlot::stop(self).await
    }
}

async fn await_or_abort(mut handle: JoinHandle<()>, timeout: Duration) {
    if tokio::time::timeout(timeout, &mut handle).await.is_err() {
        handle.abort();
        let _ = handle.await;
    }
}

async fn wait_for_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    if *shutdown_rx.borrow() {
        return;
    }
    while shutdown_rx.changed().await.is_ok() {
        if *shutdown_rx.borrow() {
            return;
        }
    }
}

fn now_epoch_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn is_healthy_status(status: &str) -> bool {
    let normalized = status.trim();
    normalized.eq_ignore_ascii_case("ok")
        || normalized.eq_ignore_ascii_case("healthy")
        || normalized.eq_ignore_ascii_case("ready")
}

fn compute_backoff(
    config: &ValidatedSidecarConfig,
    failures: u32,
    server_retry_ms: Option<u64>,
) -> Duration {
    if let Some(ms) = server_retry_ms {
        let hinted = Duration::from_millis(ms);
        return hinted.clamp(config.reconnect_base_delay, config.reconnect_max_delay);
    }
    let shift = failures.saturating_sub(1).min(16);
    let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
    config
        .reconnect_base_delay
        .saturating_mul(factor)
        .min(config.reconnect_max_delay)
}

fn log_dropped_event(slot_id: &str, total_dropped: u64, reason: &str) {
    if total_dropped.is_power_of_two() || total_dropped.is_multiple_of(1000) {
        warn!(
            slot_id = %slot_id,
            events_dropped = total_dropped,
            "{reason}"
        );
    } else {
        debug!(
            slot_id = %slot_id,
            events_dropped = total_dropped,
            "{reason}"
        );
    }
}

async fn run_sse_loop(
    shared: Arc<SlotShared>,
    event_tx: mpsc::Sender<SidecarEventEnvelope>,
    mut halt_rx: watch::Receiver<bool>,
) {
    let mut has_attempted_connect = false;
    let heartbeat_timeout = shared.config.heartbeat_timeout;

    loop {
        if *halt_rx.borrow() {
            break;
        }

        let last_seen_event_id = {
            let guard = shared.state.lock().expect("sidecar state lock poisoned");
            if guard.is_terminal() {
                break;
            }
            guard.last_event_id.clone()
        };
        // A committed cursor (read outside the state lock) wins over the last id merely read, so
        // an event read but not yet admitted downstream is sent again after this reconnect.
        let last_event_id = match &shared.cursor {
            Some(cursor) => cursor.committed_last_event_id(&shared.config.slot_id),
            None => last_seen_event_id,
        };

        let open_result = tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut halt_rx) => break,
            res = shared.client.open_sse(last_event_id.as_deref()) => res,
        };

        match open_result {
            Ok(mut stream) => {
                let reconnected = has_attempted_connect;
                has_attempted_connect = true;
                let now_inst = Instant::now();
                let now_ms = now_epoch_ms();
                let mut terminal = false;
                shared.update_state(|st| {
                    if st.is_terminal() {
                        terminal = true;
                        return;
                    }
                    st.sse_connected = true;
                    st.last_sse_activity = Some(now_inst);
                    st.last_heartbeat_ms = Some(now_ms);
                    if st.health_is_fresh(now_inst, heartbeat_timeout) {
                        st.state = SidecarSlotState::Healthy;
                        st.healthy = true;
                        st.consecutive_failures = 0;
                        st.last_error = None;
                    } else {
                        st.state = SidecarSlotState::Degraded;
                        st.healthy = false;
                    }
                    if reconnected {
                        // reconnect_count already incremented on prior disconnect/retry.
                    }
                });
                if terminal || *halt_rx.borrow() {
                    drop(stream);
                    break;
                }

                let mut should_exit = false;
                let mut reconnect_now = false;
                loop {
                    let next = tokio::select! {
                        biased;
                        _ = wait_for_shutdown(&mut halt_rx) => {
                            should_exit = true;
                            break;
                        }
                        _ = shared.reconnect_notify.notified() => {
                            reconnect_now = true;
                            shared.update_state(|st| {
                                if !st.is_terminal() {
                                    st.sse_connected = false;
                                    st.healthy = false;
                                    st.state = SidecarSlotState::Disconnected;
                                    st.reconnect_count = st.reconnect_count.saturating_add(1);
                                }
                            });
                            break;
                        }
                        res = tokio::time::timeout(heartbeat_timeout, stream.next_item()) => res,
                    };

                    match next {
                        Ok(Ok(SseStreamItem::Event(evt))) => {
                            let now_inst = Instant::now();
                            let now_ms = now_epoch_ms();
                            // The bearer token never leaves the transport: an echoed token in the
                            // data, the type or the id is redacted before anything else sees it.
                            let secret = &shared.config.bearer_token;
                            let data = super::strip_bearer_echo(&evt.data, secret);
                            // Redacted again after decoding: JSON escapes can spell the token.
                            let payload = super::strip_bearer_echo_json(
                                serde_json::from_str::<serde_json::Value>(&data)
                                    .unwrap_or(serde_json::Value::String(data)),
                                secret,
                            );
                            let echoed_id = evt
                                .id
                                .as_deref()
                                .is_some_and(|id| id.contains(secret.expose()));
                            let seen_id = evt
                                .id
                                .as_deref()
                                .map(|id| super::strip_bearer_echo(id, secret));
                            let envelope = SidecarEventEnvelope {
                                slot_id: shared.config.slot_id.clone(),
                                // Only an id this frame set names the event; an inherited one is
                                // the stream's resume point, not this event's identity.
                                event_id: evt.id.clone().filter(|_| evt.id_in_frame && !echoed_id),
                                event_type: super::strip_bearer_echo(&evt.event_type, secret),
                                payload,
                                received_at_ms: now_ms,
                            };

                            let mut is_terminal = false;
                            shared.update_state(|st| {
                                if st.is_terminal() {
                                    is_terminal = true;
                                    return;
                                }
                                st.events_received = st.events_received.saturating_add(1);
                                st.last_sse_activity = Some(now_inst);
                                st.last_heartbeat_ms = Some(now_ms);
                                if evt.id_updated {
                                    st.last_event_id = seen_id.clone();
                                } else if let Some(ref id) = seen_id {
                                    st.last_event_id = Some(id.clone());
                                }
                                if let Some(retry_ms) = evt.retry_ms {
                                    st.server_retry_ms = Some(retry_ms);
                                }
                                if st.sse_is_fresh(now_inst, heartbeat_timeout)
                                    && st.health_is_fresh(now_inst, heartbeat_timeout)
                                {
                                    st.state = SidecarSlotState::Healthy;
                                    st.healthy = true;
                                    st.consecutive_failures = 0;
                                    st.last_error = None;
                                } else if !st.health_is_fresh(now_inst, heartbeat_timeout) {
                                    st.healthy = false;
                                    st.state = SidecarSlotState::Degraded;
                                }
                            });
                            if is_terminal || *halt_rx.borrow() {
                                should_exit = true;
                                break;
                            }

                            match shared.config.backpressure_policy {
                                SidecarBackpressure::DropNewest => {
                                    match event_tx.try_send(envelope) {
                                        Ok(()) => {}
                                        Err(mpsc::error::TrySendError::Full(_)) => {
                                            let mut dropped = 0u64;
                                            shared.update_state(|st| {
                                                st.events_dropped =
                                                    st.events_dropped.saturating_add(1);
                                                dropped = st.events_dropped;
                                            });
                                            log_dropped_event(
                                                &shared.config.slot_id,
                                                dropped,
                                                "inbound sidecar event queue full; dropping newest event",
                                            );
                                            if shared.config.stop_stream_on_drop {
                                                should_exit = true;
                                                break;
                                            }
                                        }
                                        Err(mpsc::error::TrySendError::Closed(_)) => {
                                            should_exit = true;
                                            break;
                                        }
                                    }
                                }
                                SidecarBackpressure::BlockWithTimeout(timeout) => {
                                    let send_outcome = tokio::select! {
                                        biased;
                                        _ = wait_for_shutdown(&mut halt_rx) => {
                                            should_exit = true;
                                            break;
                                        }
                                        res = event_tx.send_timeout(envelope, timeout) => res,
                                    };
                                    match send_outcome {
                                        Ok(()) => {}
                                        Err(mpsc::error::SendTimeoutError::Timeout(_)) => {
                                            let mut dropped = 0u64;
                                            shared.update_state(|st| {
                                                st.events_dropped =
                                                    st.events_dropped.saturating_add(1);
                                                dropped = st.events_dropped;
                                            });
                                            log_dropped_event(
                                                &shared.config.slot_id,
                                                dropped,
                                                "inbound sidecar event queue timed out; dropping event",
                                            );
                                            if shared.config.stop_stream_on_drop {
                                                should_exit = true;
                                                break;
                                            }
                                        }
                                        Err(mpsc::error::SendTimeoutError::Closed(_)) => {
                                            should_exit = true;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        Ok(Ok(SseStreamItem::KeepAlive)) => {
                            let now_inst = Instant::now();
                            let now_ms = now_epoch_ms();
                            let pending_id_update = stream.take_committed_id_update();
                            shared.update_state(|st| {
                                if !st.is_terminal() {
                                    st.last_sse_activity = Some(now_inst);
                                    st.last_heartbeat_ms = Some(now_ms);
                                    if let Some(updated_id) = pending_id_update {
                                        st.last_event_id = updated_id.map(|id| {
                                            super::strip_bearer_echo(
                                                &id,
                                                &shared.config.bearer_token,
                                            )
                                        });
                                    }
                                    if st.sse_is_fresh(now_inst, heartbeat_timeout)
                                        && st.health_is_fresh(now_inst, heartbeat_timeout)
                                    {
                                        st.state = SidecarSlotState::Healthy;
                                        st.healthy = true;
                                        st.consecutive_failures = 0;
                                        st.last_error = None;
                                    } else if !st.health_is_fresh(now_inst, heartbeat_timeout) {
                                        st.healthy = false;
                                        st.state = SidecarSlotState::Degraded;
                                    }
                                }
                            });
                        }
                        Ok(Ok(SseStreamItem::Eof)) => {
                            let pending_id_update = stream.take_committed_id_update();
                            shared.update_state(|st| {
                                if !st.is_terminal() {
                                    if let Some(updated_id) = pending_id_update {
                                        st.last_event_id = updated_id.map(|id| {
                                            super::strip_bearer_echo(
                                                &id,
                                                &shared.config.bearer_token,
                                            )
                                        });
                                    }
                                    st.sse_connected = false;
                                    st.healthy = false;
                                    st.state = SidecarSlotState::Disconnected;
                                    st.consecutive_failures =
                                        st.consecutive_failures.saturating_add(1);
                                    st.reconnect_count = st.reconnect_count.saturating_add(1);
                                    st.last_error =
                                        Some("sidecar SSE stream closed by peer".to_owned());
                                }
                            });
                            break;
                        }
                        Ok(Err(err)) => {
                            let is_auth_failure = matches!(err, SidecarError::Unauthorized { .. });
                            let redacted = shared.redact_error(&err);
                            let pending_id_update = stream.take_committed_id_update();
                            shared.update_state(|st| {
                                if st.is_terminal() {
                                    return;
                                }
                                if let Some(updated_id) = pending_id_update {
                                    st.last_event_id = updated_id.map(|id| {
                                        super::strip_bearer_echo(&id, &shared.config.bearer_token)
                                    });
                                }
                                st.sse_connected = false;
                                st.healthy = false;
                                st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                                st.last_error = Some(redacted);
                                if is_auth_failure {
                                    st.state = SidecarSlotState::Failed;
                                } else {
                                    st.state = SidecarSlotState::Disconnected;
                                    st.reconnect_count = st.reconnect_count.saturating_add(1);
                                }
                            });
                            if is_auth_failure {
                                let _ = shared.halt_tx.send(true);
                                should_exit = true;
                            }
                            break;
                        }
                        Err(_elapsed) => {
                            let pending_id_update = stream.take_committed_id_update();
                            let redacted = redact_sidecar_message(
                                "SSE stream idle timeout",
                                Some(&shared.config.bearer_token),
                            );
                            shared.update_state(|st| {
                                if !st.is_terminal() {
                                    if let Some(updated_id) = pending_id_update {
                                        st.last_event_id = updated_id.map(|id| {
                                            super::strip_bearer_echo(
                                                &id,
                                                &shared.config.bearer_token,
                                            )
                                        });
                                    }
                                    st.sse_connected = false;
                                    st.healthy = false;
                                    st.state = SidecarSlotState::Disconnected;
                                    st.consecutive_failures =
                                        st.consecutive_failures.saturating_add(1);
                                    st.reconnect_count = st.reconnect_count.saturating_add(1);
                                    st.last_error = Some(redacted);
                                }
                            });
                            break;
                        }
                    }
                }

                drop(stream);
                if should_exit {
                    break;
                }
                if reconnect_now {
                    continue;
                }
            }
            Err(err) => {
                has_attempted_connect = true;
                let is_auth_failure = matches!(err, SidecarError::Unauthorized { .. });
                let redacted = shared.redact_error(&err);
                shared.update_state(|st| {
                    if st.is_terminal() {
                        return;
                    }
                    st.sse_connected = false;
                    st.healthy = false;
                    st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                    st.last_error = Some(redacted);
                    if is_auth_failure {
                        st.state = SidecarSlotState::Failed;
                    } else {
                        st.state = SidecarSlotState::Disconnected;
                        st.reconnect_count = st.reconnect_count.saturating_add(1);
                    }
                });
                if is_auth_failure {
                    let _ = shared.halt_tx.send(true);
                    break;
                }
            }
        }

        let (failures, server_retry_ms, terminal) = {
            let guard = shared.state.lock().expect("sidecar state lock poisoned");
            (
                guard.consecutive_failures,
                guard.server_retry_ms,
                guard.is_terminal(),
            )
        };
        if terminal || *halt_rx.borrow() {
            break;
        }
        let delay = compute_backoff(&shared.config, failures, server_retry_ms);
        tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut halt_rx) => break,
            _ = shared.reconnect_notify.notified() => {}
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

async fn run_watchdog_loop(shared: Arc<SlotShared>, mut halt_rx: watch::Receiver<bool>) {
    let mut ticker = tokio::time::interval(shared.config.heartbeat_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut halt_rx) => break,
            _ = ticker.tick() => {}
        }

        {
            let guard = shared.state.lock().expect("sidecar state lock poisoned");
            if guard.is_terminal() {
                break;
            }
        }

        let probe_result = tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut halt_rx) => break,
            res = shared.client.health_check() => res,
        };

        let now_inst = Instant::now();
        let now_ms = now_epoch_ms();
        let heartbeat_timeout = shared.config.heartbeat_timeout;

        match probe_result {
            Ok(payload) if is_healthy_status(&payload.status) => {
                shared.update_state(|st| {
                    if st.is_terminal() {
                        return;
                    }
                    st.health_probe_ok = Some(true);
                    st.last_health_ok = Some(now_inst);
                    st.last_heartbeat_ms = Some(now_ms);
                    if st.sse_is_fresh(now_inst, heartbeat_timeout) {
                        st.state = SidecarSlotState::Healthy;
                        st.healthy = true;
                        st.consecutive_failures = 0;
                        st.last_error = None;
                    } else {
                        st.healthy = false;
                        if st.sse_connected {
                            st.state = SidecarSlotState::Degraded;
                            if st.last_error.is_none() {
                                st.last_error = Some("SSE stream idle timeout".to_owned());
                            }
                        } else if st.state != SidecarSlotState::Starting {
                            st.state = SidecarSlotState::Disconnected;
                        }
                    }
                });
            }
            Ok(payload) => {
                let detail = redact_sidecar_message(
                    &format!("sidecar health reported status '{}'", payload.status),
                    Some(&shared.config.bearer_token),
                );
                shared.update_state(|st| {
                    if st.is_terminal() {
                        return;
                    }
                    st.health_probe_ok = Some(false);
                    st.healthy = false;
                    st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                    st.last_error = Some(detail);
                    st.state = if st.sse_connected {
                        SidecarSlotState::Degraded
                    } else {
                        SidecarSlotState::Disconnected
                    };
                });
            }
            Err(err) => {
                let is_auth_failure = matches!(err, SidecarError::Unauthorized { .. });
                let redacted = shared.redact_error(&err);
                shared.update_state(|st| {
                    if st.is_terminal() {
                        return;
                    }
                    st.health_probe_ok = Some(false);
                    st.healthy = false;
                    st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                    st.last_error = Some(redacted);
                    if is_auth_failure {
                        st.state = SidecarSlotState::Failed;
                        st.sse_connected = false;
                    } else if st.sse_connected {
                        st.state = SidecarSlotState::Degraded;
                    } else {
                        st.state = SidecarSlotState::Disconnected;
                    }
                });
                if is_auth_failure {
                    let _ = shared.halt_tx.send(true);
                    break;
                }
            }
        }

        // Enforce SSE and health-probe freshness independently (never conflate via max).
        shared.update_state(|st| {
            if st.is_terminal() {
                return;
            }
            let sse_stale = st
                .last_sse_activity
                .is_some_and(|last| now_inst.saturating_duration_since(last) > heartbeat_timeout);
            let health_stale = st.health_probe_ok == Some(true)
                && st.last_health_ok.is_some_and(|last| {
                    now_inst.saturating_duration_since(last) > heartbeat_timeout
                });

            if !st.sse_is_fresh(now_inst, heartbeat_timeout)
                || !st.health_is_fresh(now_inst, heartbeat_timeout)
            {
                st.healthy = false;
                if st.state != SidecarSlotState::Starting {
                    st.state = if st.sse_connected {
                        SidecarSlotState::Degraded
                    } else {
                        SidecarSlotState::Disconnected
                    };
                }
                if st.last_error.is_none() {
                    if sse_stale {
                        st.last_error = Some("SSE stream idle timeout".to_owned());
                    } else if health_stale {
                        st.last_error = Some("sidecar health probe timed out".to_owned());
                    }
                }
            }
        });
    }
}
