use super::{
    credentials::{self, CredError, PushCredentials},
    phone_alerts::{PhoneAlert, PhoneAlertHub, phone_alert_kind},
    preview::redact_alert_preview,
    send::{Sender, Sent},
    sign::{PushKind, random_event_id},
    wake::RunWakes,
};
use futures_util::future::BoxFuture;
use goat2_contracts::{HostNotificationSettings, ThreadId, TurnCompleteNotificationMode};
use goat2_host_kit::{
    presence::{PresenceProbe, should_ring},
    push::{
        config::PushRelayConfig,
        held_queue::{HeldKey, HeldQueue, HoldPushOutcome},
        phone_threads::{DismissAction, PhoneThreads},
        quiet_hours::is_muted_by_quiet_hours,
    },
};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::Notify;

use crate::sync::lock;

pub const MAX_BADGE_HINT: u32 = 1_000_000;
const LONG_TURN_THRESHOLD_MS: u64 = 60_000;

/// A recording doorbell's log of each ring's kind and preview.
#[cfg(any(test, feature = "test-support"))]
pub type RecordedPreviews = Arc<Mutex<Vec<(PushKind, Option<String>)>>>;

pub struct DoorbellEvent {
    pub kind: PushKind,
    pub thread_id: ThreadId,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    pub turn_duration_ms: Option<u64>,
    pub from_held: bool,
    pub enqueued_at: Instant,
    /// For a [PushKind::Dismiss]: the phone-thread generation it was queued for.
    pub dismiss_generation: u64,
    /// Chosen when the doorbell admits the alert: the phone alert and its push carry the same id.
    pub event_id: Option<String>,
    /// The first line of the reply, answer or ask ([super::preview::alert_preview]). Goes only to the phone's own
    /// socket ([PhoneAlert::preview]) and, sealed, into its own push; the push relay never reads it.
    pub preview: Option<String>,
}
impl DoorbellEvent {
    pub fn new(kind: PushKind, thread_id: ThreadId, bot_id: Option<String>) -> Self {
        Self {
            kind,
            thread_id,
            bot_id,
            request_id: None,
            turn_duration_ms: None,
            from_held: false,
            enqueued_at: Instant::now(),
            dismiss_generation: 0,
            event_id: None,
            preview: None,
        }
    }
    /// One ask of a thread with others still open was answered: only phones with a key can drop its alert alone.
    pub(super) fn is_request_clear(&self) -> bool {
        self.kind == PushKind::Dismiss && self.request_id.is_some()
    }
}
pub trait OutputGate: Send + Sync {
    fn allowed<'a>(&'a self, thread: &'a ThreadId) -> BoxFuture<'a, bool>;
    fn badge_hint(&self, _kind: PushKind) -> Option<u32> {
        None
    }
    fn notification_settings(&self) -> HostNotificationSettings {
        HostNotificationSettings::default()
    }
    /// The thread's title, for a sealed push only.
    fn thread_title(&self, _thread: &ThreadId) -> Option<String> {
        None
    }
    fn bot_alerts_enabled(&self) -> bool {
        true
    }
    fn has_active_desktop(&self) -> bool {
        false
    }
    fn is_viewing_thread(&self, _thread: &ThreadId) -> bool {
        false
    }
}
pub trait CredentialSource: Send + Sync {
    fn load(&self) -> Result<PushCredentials, CredError>;
}
pub struct PenCredentials {
    pub pen_home: PathBuf,
    pub account_override: Option<String>,
}
impl CredentialSource for PenCredentials {
    fn load(&self) -> Result<PushCredentials, CredError> {
        credentials::load(&self.pen_home, self.account_override.as_deref())
    }
}
#[derive(Default, Clone, Copy, Debug)]
pub struct DoorbellStats {
    pub sent: u64,
    pub skipped_gate: u64,
    pub skipped_presence: u64,
    pub skipped_quiet: u64,
    pub skipped_creds: u64,
    pub held_cancelled: u64,
    pub held_flushed: u64,
    pub dropped_overflow: u64,
    pub failed: u64,
}
#[derive(Clone, Copy)]
pub struct Timeouts {
    pub connect: Duration,
    pub total: Duration,
    pub backoff_base: Duration,
}
impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(5),
            total: Duration::from_secs(10),
            backoff_base: Duration::from_secs(1),
        }
    }
}
const TOMBSTONE_TTL: Duration = Duration::from_secs(300);
const TOMBSTONE_MAX: usize = 512;
/// Bot replies to phones with keys go out at most this often, the newest one last (the relay merges the others itself,
/// but it cannot tell a sealed reply from an ask).
const REPLY_WINDOW: Duration = Duration::from_secs(3);

struct State {
    queue: VecDeque<DoorbellEvent>,
    held: HeldQueue<DoorbellEvent>,
    run_started_at: HashMap<ThreadId, Instant>,
    cancelled_requests: HashMap<(String, String), Instant>,
    /// Asks whose alert went out, so the answer to one of several can clear it.
    alerted_requests: HashMap<(String, String), Instant>,
    thread_read_at: HashMap<String, Instant>,
    phone: PhoneThreads,
    stats: DoorbellStats,
}
impl State {
    fn prune_tombstones(&mut self, now: Instant) {
        if self.cancelled_requests.len() >= TOMBSTONE_MAX {
            self.cancelled_requests
                .retain(|_, at| now.saturating_duration_since(*at) < TOMBSTONE_TTL);
            if self.cancelled_requests.len() >= TOMBSTONE_MAX {
                self.cancelled_requests.clear();
            }
        }
        if self.alerted_requests.len() >= TOMBSTONE_MAX
            && let Some(oldest) = self
                .alerted_requests
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(k, _)| k.clone())
        {
            self.alerted_requests.remove(&oldest);
        }
        if self.thread_read_at.len() >= TOMBSTONE_MAX {
            self.thread_read_at
                .retain(|_, at| now.saturating_duration_since(*at) < TOMBSTONE_TTL);
            if self.thread_read_at.len() >= TOMBSTONE_MAX {
                self.thread_read_at.clear();
            }
        }
    }
    fn is_cancelled(&self, ev: &DoorbellEvent, now: Instant) -> bool {
        if ev.kind == PushKind::Dismiss {
            return false;
        }
        if let Some(req_id) = ev.request_id.as_deref()
            && self
                .cancelled_requests
                .get(&(ev.thread_id.as_str().to_owned(), req_id.to_owned()))
                .is_some_and(|at| now.saturating_duration_since(*at) < TOMBSTONE_TTL)
        {
            return true;
        }
        ev.kind != PushKind::NeedsYou
            && self
                .thread_read_at
                .get(ev.thread_id.as_str())
                .is_some_and(|at| *at >= ev.enqueued_at)
    }
}
struct Shared {
    state: Mutex<State>,
    notify: Arc<Notify>,
}
pub struct Doorbell {
    shared: Option<Arc<Shared>>,
    /// Who woke each run ([super::ring] reads it); kept even without a relay so the rules do not depend on one.
    wakes: Box<Mutex<RunWakes>>,
    #[cfg(any(test, feature = "test-support"))]
    recorded: Option<Arc<Mutex<Vec<PushKind>>>>,
    #[cfg(any(test, feature = "test-support"))]
    recorded_previews: Option<RecordedPreviews>,
}
impl Drop for Doorbell {
    fn drop(&mut self) {
        if let Some(s) = &self.shared {
            s.notify.notify_one();
        }
    }
}
impl Doorbell {
    pub fn disabled() -> Self {
        Self {
            shared: None,
            wakes: Box::default(),
            #[cfg(any(test, feature = "test-support"))]
            recorded: None,
            #[cfg(any(test, feature = "test-support"))]
            recorded_previews: None,
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn recording(recorded: Arc<Mutex<Vec<PushKind>>>) -> Self {
        Self {
            shared: None,
            wakes: Box::default(),
            recorded: Some(recorded),
            recorded_previews: None,
        }
    }
    /// Records each ring's kind and preview instead of sending it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn recording_previews(recorded: RecordedPreviews) -> Self {
        Self {
            shared: None,
            wakes: Box::default(),
            recorded: None,
            recorded_previews: Some(recorded),
        }
    }
    /// Who woke the runs this doorbell has seen start.
    pub fn wakes(&self) -> std::sync::MutexGuard<'_, RunWakes> {
        lock(&self.wakes)
    }
    /// Who wrote the inputs a run starts with or a steer carries, read from the durable queue just before
    /// run.started or input.steering is written. Live input.accepted lines teach it too, but a queue can outlive a
    /// host restart; this keeps a person's queued message a person's ([super::wake]).
    pub fn note_inputs(&self, inputs: &[goat2_contracts::QueuedInput]) {
        let mut wakes = self.wakes();
        for input in inputs {
            wakes.note_input(&input.input_id, &input.source);
        }
    }
    /// Starts the push worker. Fails when the HTTP client cannot be built (the TLS backend could
    /// not load), so the caller decides what a host without push does.
    pub fn spawn(
        cfg: PushRelayConfig,
        creds: Arc<dyn CredentialSource>,
        gate: Arc<dyn OutputGate>,
        presence: Arc<dyn PresenceProbe>,
    ) -> Result<Self, reqwest::Error> {
        Self::spawn_with(cfg, creds, gate, presence, Timeouts::default())
    }
    pub fn spawn_with(
        cfg: PushRelayConfig,
        creds: Arc<dyn CredentialSource>,
        gate: Arc<dyn OutputGate>,
        presence: Arc<dyn PresenceProbe>,
        timeouts: Timeouts,
    ) -> Result<Self, reqwest::Error> {
        Self::spawn_routes(Some(Relay { cfg, creds }), gate, presence, timeouts, None)
    }
    /// The doorbell with both routes: the push relay when the host has one, and the phone alert feed (paired phones'
    /// live sockets). Without a relay every alert it lets through goes to the feed alone, with `via_push: false`.
    pub fn spawn_routes(
        relay: Option<Relay>,
        gate: Arc<dyn OutputGate>,
        presence: Arc<dyn PresenceProbe>,
        timeouts: Timeouts,
        alerts: Option<PhoneAlertHub>,
    ) -> Result<Self, reqwest::Error> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(timeouts.connect)
            .timeout(timeouts.total)
            .build()?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                held: HeldQueue::new(),
                run_started_at: HashMap::new(),
                cancelled_requests: HashMap::new(),
                alerted_requests: HashMap::new(),
                thread_read_at: HashMap::new(),
                phone: PhoneThreads::default(),
                stats: DoorbellStats::default(),
            }),
            notify: Arc::new(Notify::new()),
        });
        tokio::spawn(worker(
            Arc::downgrade(&shared),
            shared.notify.clone(),
            WorkerCtx {
                relay,
                gate,
                presence,
                client,
                timeouts,
                alerts,
            },
        ));
        Ok(Self {
            shared: Some(shared),
            wakes: Box::default(),
            #[cfg(any(test, feature = "test-support"))]
            recorded: None,
            #[cfg(any(test, feature = "test-support"))]
            recorded_previews: None,
        })
    }
    pub fn ring(&self, ev: DoorbellEvent) {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recorded) = &self.recorded {
            lock(recorded.as_ref()).push(ev.kind);
            return;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recorded) = &self.recorded_previews {
            lock(recorded.as_ref()).push((ev.kind, ev.preview));
            return;
        }
        let Some(shared) = &self.shared else { return };
        let mut state = lock(&shared.state);
        if state.queue.len() >= 256 {
            state.stats.dropped_overflow += 1;
            if let Some(i) = state
                .queue
                .iter()
                .position(|e| !matches!(e.kind, PushKind::NeedsYou | PushKind::Dismiss))
            {
                state.queue.remove(i);
            } else {
                return;
            }
        }
        state.queue.push_back(ev);
        drop(state);
        shared.notify.notify_one();
    }
    pub fn cancel_request(&self, thread_id: &ThreadId, request_id: &str) {
        let Some(shared) = &self.shared else { return };
        let now = Instant::now();
        let mut state = lock(&shared.state);
        let mut removed = state.held.cancel_request(thread_id.as_str(), request_id);
        let before = state.queue.len();
        state.queue.retain(|e| {
            e.kind == PushKind::Dismiss
                || !(e.thread_id == *thread_id && e.request_id.as_deref() == Some(request_id))
        });
        removed += before - state.queue.len();
        state.prune_tombstones(now);
        state
            .cancelled_requests
            .insert((thread_id.as_str().to_owned(), request_id.to_owned()), now);
        state.stats.held_cancelled += removed as u64;
    }
    /// One ask was answered while others of its thread stay open: phones with a key drop its alert, if one went out.
    pub fn clear_request(&self, thread_id: &ThreadId, request_id: &str) {
        let Some(shared) = &self.shared else { return };
        let mut state = lock(&shared.state);
        let key = (thread_id.as_str().to_owned(), request_id.to_owned());
        if state.alerted_requests.remove(&key).is_none() {
            return;
        }
        let mut ev = DoorbellEvent::new(PushKind::Dismiss, thread_id.clone(), None);
        ev.request_id = Some(key.1);
        state.queue.push_back(ev);
        drop(state);
        shared.notify.notify_one();
    }
    pub fn cancel_thread_read(&self, thread_id: &ThreadId) {
        let Some(shared) = &self.shared else { return };
        let now = Instant::now();
        let mut state = lock(&shared.state);
        let mut removed = state.held.cancel_thread_read(thread_id.as_str());
        let before = state.queue.len();
        state.queue.retain(|e| {
            e.thread_id != *thread_id || matches!(e.kind, PushKind::NeedsYou | PushKind::Dismiss)
        });
        removed += before - state.queue.len();
        state.prune_tombstones(now);
        state
            .thread_read_at
            .insert(thread_id.as_str().to_owned(), now);
        state.stats.held_cancelled += removed as u64;
    }
    /// The thread settled on some surface (a request resolved or it was read) with `open_asks` still
    /// open. Queues one silent dismiss when its earlier phone alert reached the relay and no ask is
    /// left; an alert still in flight gets its dismiss once it is delivered (N-2).
    pub fn dismiss(&self, thread_id: &ThreadId, open_asks: u32) {
        let Some(shared) = &self.shared else { return };
        let mut state = lock(&shared.state);
        let action = state
            .phone
            .settled(thread_id.as_str(), open_asks, Instant::now());
        if let DismissAction::Enqueue { generation } = action {
            state.queue.push_back(dismiss_event(thread_id, generation));
            drop(state);
            shared.notify.notify_one();
        }
    }
    pub fn flush_held_on_away(&self) {
        let Some(shared) = &self.shared else { return };
        let mut state = lock(&shared.state);
        let flushed = state.held.drain_all();
        if flushed.is_empty() {
            return;
        }
        state.stats.held_flushed += flushed.len() as u64;
        for mut ev in flushed {
            ev.from_held = true;
            state.queue.push_back(ev);
        }
        drop(state);
        shared.notify.notify_one();
    }
    pub fn note_run_started(&self, thread_id: &ThreadId) {
        let Some(shared) = &self.shared else { return };
        let mut state = lock(&shared.state);
        if state.run_started_at.len() >= 1024 {
            state.run_started_at.clear();
        }
        state
            .run_started_at
            .insert(thread_id.clone(), Instant::now());
    }
    pub fn take_run_duration_ms(&self, thread_id: &ThreadId) -> Option<u64> {
        let shared = self.shared.as_ref()?;
        let started = lock(&shared.state).run_started_at.remove(thread_id)?;
        u64::try_from(started.elapsed().as_millis()).ok()
    }
    pub fn stats(&self) -> DoorbellStats {
        self.shared
            .as_ref()
            .map_or_else(DoorbellStats::default, |s| lock(&s.state).stats)
    }
}
async fn probe_idle(presence: &Arc<dyn PresenceProbe>) -> Option<Duration> {
    let probe = presence.clone();
    tokio::time::timeout(
        Duration::from_millis(750),
        tokio::task::spawn_blocking(move || probe.idle_for()),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .flatten()
}
struct WorkerCtx {
    relay: Option<Relay>,
    gate: Arc<dyn OutputGate>,
    presence: Arc<dyn PresenceProbe>,
    client: reqwest::Client,
    timeouts: Timeouts,
    alerts: Option<PhoneAlertHub>,
}
/// The push relay route: where to send and the node credentials that sign.
pub struct Relay {
    pub cfg: PushRelayConfig,
    pub creds: Arc<dyn CredentialSource>,
}
/// Hands an alert the doorbell let through to the phone feed, with whether it also goes to the push relay.
fn publish_alert(
    alerts: Option<&PhoneAlertHub>,
    ev: &DoorbellEvent,
    event_id: &str,
    via_push: bool,
    hide_previews: bool,
) {
    let (Some(hub), Some(kind)) = (alerts, phone_alert_kind(ev.kind)) else {
        return;
    };
    hub.publish(PhoneAlert {
        event_id: event_id.to_owned(),
        kind,
        thread_id: ev.thread_id.clone(),
        bot_id: ev.bot_id.clone(),
        request_id: ev.request_id.clone(),
        preview: redact_alert_preview(ev.preview.as_deref(), hide_previews),
        via_push,
    });
}
async fn worker(shared: Weak<Shared>, notify: Arc<Notify>, ctx: WorkerCtx) {
    let WorkerCtx {
        relay,
        gate,
        presence,
        client,
        timeouts,
        alerts,
    } = ctx;
    // Without a relay the host still holds and gates alerts as it would for a push; the away window is the
    // relay config's default.
    let suppress_window = relay.as_ref().map_or(
        Duration::from_secs(goat2_host_kit::presence::DESKTOP_ACTIVE_SUPPRESS_SECS),
        |r| r.cfg.suppress_window,
    );
    let mut replies = Replies::default();
    while let Some(s) = shared.upgrade() {
        // An admitted reply whose window ended goes before the queue; everything that can stop it is checked again.
        let waited = replies.due();
        let (ev, next_deadline) = {
            let mut state = lock(&s.state);
            let due = state.held.drain_due(Instant::now());
            if !due.is_empty() {
                state.stats.held_flushed += due.len() as u64;
                for mut item in due {
                    item.from_held = true;
                    state.queue.push_back(item);
                }
            }
            let ask = state
                .queue
                .iter()
                .position(|e| e.kind == PushKind::NeedsYou);
            let ev = match (&waited, ask) {
                (Some(_), _) => None,
                (None, Some(i)) => state.queue.remove(i),
                (None, None) => state.queue.pop_front(),
            };
            let deadline = [state.held.next_deadline(), replies.deadline()];
            (ev, deadline.into_iter().flatten().min())
        };
        let admitted = waited.is_some();
        let Some(ev) = waited.or(ev) else {
            drop(s);
            if let Some(deadline) = next_deadline {
                tokio::select! {
                    _ = notify.notified() => {}
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
                }
            } else {
                notify.notified().await;
            }
            continue;
        };
        let ev = if admitted {
            let mut state = lock(&s.state);
            if state.is_cancelled(&ev, Instant::now()) {
                state.stats.held_cancelled += 1;
                finish_send(&mut state, &ev, false);
                continue;
            }
            ev
        } else if ev.kind == PushKind::Dismiss {
            // A silent dismiss only exists for the relay; the phone socket gets notification_dismissed instead.
            if relay.is_none() {
                continue;
            }
            ev
        } else {
            let routes = Routes {
                suppress_window,
                alerts: alerts.as_ref(),
                via_push: relay.is_some(),
            };
            match admit(&s, &notify, ev, routes, gate.as_ref(), &presence).await {
                Some(ev) => ev,
                None => continue,
            }
        };
        let Some(Relay { cfg, creds }) = relay.as_ref() else {
            let mut state = lock(&s.state);
            finish_send(&mut state, &ev, false);
            continue;
        };
        let source = creds.clone();
        let credentials = match tokio::task::spawn_blocking(move || source.load()).await {
            Ok(Ok(c)) => c,
            result => {
                let allowed = ev.kind == PushKind::Dismiss || gate.allowed(&ev.thread_id).await;
                let hide_previews = gate.notification_settings().hide_previews;
                let mut state = lock(&s.state);
                if allowed {
                    fall_back_to_phone(&mut state, alerts.as_ref(), &ev, hide_previews);
                }
                finish_send(&mut state, &ev, false);
                state.stats.skipped_creds += 1;
                if state.stats.skipped_creds.is_power_of_two() {
                    tracing::warn!(kind = ?result.err().map(|_| "loader task failed").unwrap_or("credentials invalid"), count = state.stats.skipped_creds, "push credentials unavailable");
                }
                continue;
            }
        };
        let sender = Sender {
            client: &client,
            cfg,
            credentials: &credentials,
            gate: gate.as_ref(),
            timeouts,
            seal: alerts.as_ref().and_then(PhoneAlertHub::seal_store),
        };
        let merge = ev.kind == PushKind::BotReply && sender.seals();
        if merge && replies.closed() {
            // The newest reply waits for the window's end; the one it replaces is done.
            if let Some(older) = replies.waiting.replace(ev) {
                finish_send(&mut lock(&s.state), &older, false);
            }
            continue;
        }
        let Sent {
            ok: success,
            everywhere: delivered_everywhere,
        } = sender.send(&ev).await;
        if merge {
            replies.until = Some(Instant::now() + REPLY_WINDOW);
        }
        let allowed = ev.kind == PushKind::Dismiss || gate.allowed(&ev.thread_id).await;
        let hide_previews = gate.notification_settings().hide_previews;
        let mut state = lock(&s.state);
        if allowed && !(success && delivered_everywhere) {
            fall_back_to_phone(&mut state, alerts.as_ref(), &ev, hide_previews);
        }
        if success {
            state.stats.sent += 1
        } else {
            state.stats.failed += 1
        }
        if finish_send(&mut state, &ev, success) {
            drop(state);
            notify.notify_one();
        }
    }
}
/// The push did not reach every registered device (relay error, unreadable credentials, a rate-limited or unavailable
/// device, or no device at all): the phone socket gets the alert again with `via_push: false`, same event id, so a
/// phone the push missed shows it and one that already showed it drops the repeat. Under the state lock and only
/// while the alert still stands, so a settle that came first leaves no fallback and one that comes later dismisses it.
fn fall_back_to_phone(
    state: &mut State,
    alerts: Option<&PhoneAlertHub>,
    ev: &DoorbellEvent,
    hide_previews: bool,
) {
    if ev.kind == PushKind::Dismiss || state.is_cancelled(ev, Instant::now()) {
        return;
    }
    if let Some(event_id) = ev.event_id.as_deref() {
        publish_alert(alerts, ev, event_id, false, hide_previews);
    }
}
fn dismiss_event(thread_id: &ThreadId, generation: u64) -> DoorbellEvent {
    let mut ev = DoorbellEvent::new(PushKind::Dismiss, thread_id.clone(), None);
    ev.dismiss_generation = generation;
    ev
}
/// Records how a send ended in the phone-thread table; true when it queued a dismiss.
fn finish_send(state: &mut State, ev: &DoorbellEvent, success: bool) -> bool {
    let thread = ev.thread_id.as_str();
    if ev.is_request_clear() {
        return false;
    }
    if ev.kind == PushKind::Dismiss {
        state
            .phone
            .dismiss_finished(thread, ev.dismiss_generation, success);
        return false;
    }
    match state.phone.alert_finished(thread, success, Instant::now()) {
        DismissAction::Enqueue { generation } => {
            state
                .queue
                .push_back(dismiss_event(&ev.thread_id, generation));
            true
        }
        DismissAction::None => false,
    }
}
/// The bot reply waiting for the end of the merge window.
#[derive(Default)]
struct Replies {
    until: Option<Instant>,
    waiting: Option<DoorbellEvent>,
}
impl Replies {
    fn closed(&self) -> bool {
        self.until.is_some_and(|until| Instant::now() < until)
    }
    /// The waiting reply once its window ended.
    fn due(&mut self) -> Option<DoorbellEvent> {
        if self.closed() {
            return None;
        }
        self.waiting.take()
    }
    fn deadline(&self) -> Option<Instant> {
        self.until.filter(|_| self.waiting.is_some())
    }
}
/// Where an admitted alert goes besides the relay: the away window and the phone alert feed.
struct Routes<'a> {
    suppress_window: Duration,
    alerts: Option<&'a PhoneAlertHub>,
    via_push: bool,
}
/// Every host gate for an alert (output gate, bot alerts, turn mode, quiet hours, desktop hold and
/// presence); `None` when it must not go out now. Its last cancel check, the phone-thread
/// registration and the phone alert share one lock, so a settle either cancels it or comes after
/// it: the phone always gets an alert before the dismissal that answers it.
async fn admit(
    s: &Shared,
    notify: &Notify,
    mut ev: DoorbellEvent,
    routes: Routes<'_>,
    gate: &dyn OutputGate,
    presence: &Arc<dyn PresenceProbe>,
) -> Option<DoorbellEvent> {
    let suppress_window = routes.suppress_window;
    if !gate.allowed(&ev.thread_id).await {
        lock(&s.state).stats.skipped_gate += 1;
        return None;
    }
    {
        let mut state = lock(&s.state);
        if state.is_cancelled(&ev, Instant::now()) {
            state.stats.held_cancelled += 1;
            return None;
        }
    }
    let settings = gate.notification_settings();
    if ev.bot_id.is_some() && ev.kind != PushKind::NeedsYou && !gate.bot_alerts_enabled() {
        lock(&s.state).stats.skipped_gate += 1;
        return None;
    }
    if ev.kind == PushKind::TurnCompleted
        && (settings.turn_complete_mode == TurnCompleteNotificationMode::Off
            || (settings.turn_complete_mode == TurnCompleteNotificationMode::LongOnly
                && ev.turn_duration_ms.unwrap_or(0) < LONG_TURN_THRESHOLD_MS))
    {
        lock(&s.state).stats.skipped_quiet += 1;
        return None;
    }
    if ev.kind == PushKind::TurnFailed
        && settings.turn_complete_mode == TurnCompleteNotificationMode::Off
    {
        lock(&s.state).stats.skipped_quiet += 1;
        return None;
    }
    if is_muted_by_quiet_hours(&settings, ev.kind, chrono::Utc::now()) {
        lock(&s.state).stats.skipped_quiet += 1;
        return None;
    }
    let away_window = if suppress_window.is_zero() {
        Duration::ZERO
    } else {
        Duration::from_secs(u64::from(settings.away_after_secs.max(5)))
    };
    let active_desktop = gate.has_active_desktop();
    if !ev.from_held
        && active_desktop
        && settings.held_escalation_secs > 0
        && ev.kind == PushKind::NeedsYou
    {
        // Verify OS is not locked/asleep/headless or HID-away before holding.
        let idle = probe_idle(presence).await;
        if idle.is_some_and(|d| d < away_window) {
            let mut state = lock(&s.state);
            if state.is_cancelled(&ev, Instant::now()) {
                state.stats.held_cancelled += 1;
                return None;
            }
            let key = HeldKey {
                thread_id: ev.thread_id.as_str().to_owned(),
                request_id: ev.request_id.clone(),
                kind: ev.kind,
            };
            let outcome = state.held.push(
                key,
                ev,
                Instant::now(),
                Duration::from_secs(u64::from(settings.held_escalation_secs)),
            );
            if let HoldPushOutcome::FlushNow(mut oldest) = outcome {
                oldest.from_held = true;
                state.stats.held_flushed += 1;
                state.queue.push_back(oldest);
                drop(state);
                notify.notify_one();
            }
            return None;
        }
    } else if ev.kind != PushKind::NeedsYou
        && (settings.phone_only_when_away || gate.is_viewing_thread(&ev.thread_id))
    {
        let idle = probe_idle(presence).await;
        if !should_ring(ev.kind, idle, away_window) {
            lock(&s.state).stats.skipped_presence += 1;
            return None;
        }
    }
    let mut state = lock(&s.state);
    let now = Instant::now();
    if state.is_cancelled(&ev, now)
        || state
            .phone
            .alert_started(ev.thread_id.as_str(), ev.enqueued_at, now)
            .is_none()
    {
        state.stats.held_cancelled += 1;
        return None;
    }
    // A new alert supersedes a dismiss still queued for its thread.
    state.queue.retain(|e| {
        e.is_request_clear() || !(e.kind == PushKind::Dismiss && e.thread_id == ev.thread_id)
    });
    if let (PushKind::NeedsYou, Some(request)) = (ev.kind, &ev.request_id) {
        let key = (ev.thread_id.as_str().to_owned(), request.clone());
        state.prune_tombstones(now);
        state.alerted_requests.insert(key, now);
    }
    let event_id = ev.event_id.get_or_insert_with(random_event_id).clone();
    // Re-read hide_previews after any async presence/gate await so enabling privacy redacts immediately.
    let hide_previews = gate.notification_settings().hide_previews;
    publish_alert(
        routes.alerts,
        &ev,
        &event_id,
        routes.via_push,
        hide_previews,
    );
    Some(ev)
}

/// Additional ownership checks for the host capability lineage.
///
/// The caller must also check the host capability walk's boundary result.
pub fn owned_lineage(
    thread: &ThreadId,
    card: impl Fn(&ThreadId) -> Option<goat2_contracts::ThreadCard>,
    bot: impl Fn(&goat2_contracts::ThreadCard) -> Option<goat2_contracts::BotProfile>,
) -> bool {
    let mut pending = vec![thread.clone()];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if seen.len() > 1024
            || goat2_contracts::is_external_channel_thread_id(id.as_str())
            || goat2_contracts::is_untrusted_channel_thread_id(id.as_str())
        {
            return false;
        }
        let Some(c) = card(&id) else {
            return false;
        };
        match bot(&c) {
            Some(b)
                if b.trust_origin != goat2_contracts::BotTrustOrigin::LocalOwner
                    || b.archived_at.is_some() =>
            {
                return false;
            }
            None if c.bot_id.is_some() || c.kind == goat2_contracts::ThreadKind::Bot => {
                return false;
            }
            _ => {}
        }
        if let Some(parent) = c.parent {
            pending.push(parent.thread_id);
        }
        if let Some(launch) = c.launched_by {
            if launch.environment_id.is_some() {
                return false;
            }
            pending.push(ThreadId::new(launch.thread_id.as_str()));
        }
        if let Some(side) = c.side_chat_of {
            pending.push(side);
        }
        if let Some(fork) = c.forked_from {
            pending.push(fork.thread_id);
        }
    }
    true
}

#[cfg(test)]
#[path = "doorbell_tests.rs"]
mod tests;
