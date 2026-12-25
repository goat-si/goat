use super::{
    content::{AlertContent, AlertNames},
    credentials::{self, CredError, PushCredentials},
    deliver::{Outbox, covers},
    phone_alerts::{PhoneAlert, PhoneAlertHub, phone_alert_kind},
    send::{Sender, Sent},
    sign::{PushKind, random_event_id},
    wake::RunWakes,
};
use futures_util::future::BoxFuture;
use goat2_contracts::{
    HostNotificationSettings, PhoneDelivery, ThreadId, TurnCompleteNotificationMode,
};
use goat2_host_kit::{
    presence::PresenceProbe,
    push::{
        config::PushRelayConfig,
        held_queue::{HeldKey, HeldQueue, HoldPushOutcome},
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
    /// It waited long enough while the person was at the computer, or they left: it goes out now.
    pub from_held: bool,
    pub enqueued_at: Instant,
    /// Where in the thread's log it happened (0: unknown); a read clears only what it covers.
    pub seq: u64,
    /// Chosen when the doorbell admits the alert: the phone alert and its push carry the same id.
    pub event_id: Option<String>,
    /// The agent's words. They go only to the phone's own socket and, sealed, into its own push; the push relay never
    /// reads them.
    pub content: AlertContent,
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
            seq: 0,
            event_id: None,
            content: AlertContent::default(),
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
    /// The names an alert of this thread carries ([super::content::alert_names]).
    fn alert_names(&self, _thread: &ThreadId) -> AlertNames {
        AlertNames::default()
    }
    fn bot_alerts_enabled(&self) -> bool {
        true
    }
    fn has_active_desktop(&self) -> bool {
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
/// What phones show of a thread that was just read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadAlerts {
    /// No reply or result went out since the last read.
    Nothing,
    /// All that went out was read.
    Covered,
    /// One went out that the read does not cover.
    Newer,
}
const TOMBSTONE_TTL: Duration = Duration::from_secs(300);
const TOMBSTONE_MAX: usize = 512;
struct State {
    queue: VecDeque<DoorbellEvent>,
    held: HeldQueue<DoorbellEvent>,
    run_started_at: HashMap<ThreadId, Instant>,
    cancelled_requests: HashMap<(String, String), Instant>,
    /// How far each thread was read, by position and time.
    reads: HashMap<String, (u64, Instant)>,
    /// The newest reply or result that went out for a thread and was not read since, also without a relay.
    newest: HashMap<String, (u64, Instant)>,
    outbox: Outbox,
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
        for map in [&mut self.reads, &mut self.newest] {
            if map.len() >= TOMBSTONE_MAX
                && let Some(oldest) = map.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
    }
    fn is_cancelled(&self, ev: &DoorbellEvent, now: Instant) -> bool {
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
                .reads
                .get(ev.thread_id.as_str())
                .is_some_and(|read| covers(*read, ev.seq, ev.enqueued_at))
    }
}
struct Shared {
    state: Mutex<State>,
    /// Something was rung.
    notify: Arc<Notify>,
    /// Something waits for the relay.
    outgoing: Arc<Notify>,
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
            s.outgoing.notify_one();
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
                reads: HashMap::new(),
                newest: HashMap::new(),
                outbox: Outbox::default(),
                stats: DoorbellStats::default(),
            }),
            notify: Arc::new(Notify::new()),
            outgoing: Arc::new(Notify::new()),
        });
        // Without a relay the host still gates alerts as it would for a push; the away window is the relay config's
        // default.
        let suppress_window = relay.as_ref().map_or(
            Duration::from_secs(goat2_host_kit::presence::DESKTOP_ACTIVE_SUPPRESS_SECS),
            |r| r.cfg.suppress_window,
        );
        tokio::spawn(admit_rung(
            Arc::downgrade(&shared),
            shared.notify.clone(),
            Admission {
                suppress_window,
                gate: gate.clone(),
                presence,
                alerts: alerts.clone(),
                via_push: relay.is_some(),
            },
        ));
        if let Some(relay) = relay {
            tokio::spawn(deliver(
                Arc::downgrade(&shared),
                shared.outgoing.clone(),
                Delivery {
                    relay,
                    gate,
                    client,
                    timeouts,
                    alerts,
                },
            ));
        }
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
            lock(recorded.as_ref()).push((ev.kind, ev.content.body));
            return;
        }
        let Some(shared) = &self.shared else { return };
        if ev.kind == PushKind::Dismiss {
            return;
        }
        let mut state = lock(&shared.state);
        if state.queue.len() >= 256 {
            state.stats.dropped_overflow += 1;
            if let Some(i) = state
                .queue
                .iter()
                .position(|e| e.kind != PushKind::NeedsYou)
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
    /// An ask was answered or withdrawn: its alert does not go out any more.
    pub fn cancel_request(&self, thread_id: &ThreadId, request_id: &str) {
        let Some(shared) = &self.shared else { return };
        let now = Instant::now();
        let mut state = lock(&shared.state);
        let mut removed = state.held.cancel_request(thread_id.as_str(), request_id);
        let before = state.queue.len();
        state.queue.retain(|e| {
            !(e.thread_id == *thread_id && e.request_id.as_deref() == Some(request_id))
        });
        removed += before - state.queue.len();
        removed += state.outbox.cancel_request(thread_id.as_str(), request_id);
        state.prune_tombstones(now);
        state
            .cancelled_requests
            .insert((thread_id.as_str().to_owned(), request_id.to_owned()), now);
        state.stats.held_cancelled += removed as u64;
    }
    /// Clears one ask on the phones that got it and have a key; the others know only whole threads.
    pub fn clear_request(&self, thread_id: &ThreadId, request_id: &str) {
        self.outgoing(|state, now| {
            state
                .outbox
                .clear_request(thread_id.as_str(), request_id, now)
        });
    }
    /// The person read the thread up to a log position: replies and results up to there do not go out any more. Says
    /// what of the thread phones still have.
    pub fn cancel_thread_read(&self, thread_id: &ThreadId, seq: u64) -> ReadAlerts {
        let Some(shared) = &self.shared else {
            return ReadAlerts::Nothing;
        };
        let read = (seq, Instant::now());
        let gone = |e: &DoorbellEvent| {
            e.thread_id == *thread_id
                && e.kind != PushKind::NeedsYou
                && covers(read, e.seq, e.enqueued_at)
        };
        let mut state = lock(&shared.state);
        let mut removed = state.held.cancel_if(gone);
        let before = state.queue.len();
        state.queue.retain(|e| !gone(e));
        removed += before - state.queue.len();
        removed += state.outbox.cancel_read(thread_id.as_str(), read);
        state.prune_tombstones(read.1);
        let last = state
            .reads
            .entry(thread_id.as_str().to_owned())
            .or_insert(read);
        *last = (last.0.max(read.0), read.1);
        state.stats.held_cancelled += removed as u64;
        match state.newest.get(thread_id.as_str()) {
            None => ReadAlerts::Nothing,
            Some((newest, _)) if *newest > seq => ReadAlerts::Newer,
            Some(_) => {
                state.newest.remove(thread_id.as_str());
                ReadAlerts::Covered
            }
        }
    }
    /// Whether phones show, or are about to get, a reply or result of the thread that nobody read.
    pub fn has_unread_talk(&self, thread_id: &ThreadId) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|s| lock(&s.state).outbox.has_unread_talk(thread_id.as_str()))
    }
    /// Nothing of the thread needs the person any more: phones drop all of it, if anything reached one. An alert on
    /// its way is cleared once it is delivered (N-2). With asks still open nothing is cleared.
    pub fn dismiss(&self, thread_id: &ThreadId, open_asks: u32) {
        if open_asks > 0 {
            return;
        }
        self.outgoing(|state, now| {
            state.outbox.clear_thread(thread_id.as_str(), now);
        });
    }
    fn outgoing(&self, change: impl FnOnce(&mut State, Instant)) {
        let Some(shared) = &self.shared else { return };
        change(&mut lock(&shared.state), Instant::now());
        shared.outgoing.notify_one();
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
    gate: &dyn OutputGate,
) {
    let (Some(hub), Some(kind)) = (alerts, phone_alert_kind(ev.kind)) else {
        return;
    };
    // Read now, not when the alert was admitted: turning previews off applies at once.
    let hide_previews = gate.notification_settings().hide_previews;
    let shown = ev
        .content
        .shown(gate.alert_names(&ev.thread_id), hide_previews);
    hub.publish(PhoneAlert {
        event_id: event_id.to_owned(),
        kind,
        thread_id: ev.thread_id.clone(),
        bot_id: ev.bot_id.clone(),
        request_id: ev.request_id.clone(),
        shown,
        via_push,
    });
}
/// What decides whether an alert goes out, and the phone alert feed it goes out on first.
struct Admission {
    suppress_window: Duration,
    gate: Arc<dyn OutputGate>,
    presence: Arc<dyn PresenceProbe>,
    alerts: Option<PhoneAlertHub>,
    via_push: bool,
}
/// Takes what was rung through every host gate. It never waits for the relay.
async fn admit_rung(shared: Weak<Shared>, notify: Arc<Notify>, ctx: Admission) {
    while let Some(s) = shared.upgrade() {
        let (ev, next_deadline) = {
            let mut state = lock(&s.state);
            let due = state.held.drain_due(Instant::now());
            state.stats.held_flushed += due.len() as u64;
            for mut item in due {
                // An ask waited long enough. Anything else waits until the person is away.
                item.from_held = item.kind == PushKind::NeedsYou;
                state.queue.push_back(item);
            }
            let ask = state
                .queue
                .iter()
                .position(|e| e.kind == PushKind::NeedsYou);
            let ev = state.queue.remove(ask.unwrap_or(0));
            (ev, state.held.next_deadline())
        };
        if let Some(ev) = ev {
            admit(&s, ev, &ctx).await;
            continue;
        }
        drop(s);
        wait(&notify, next_deadline).await;
    }
}
async fn wait(notify: &Notify, deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::select! {
            _ = notify.notified() => {}
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {}
        },
        None => notify.notified().await,
    }
}
struct Delivery {
    relay: Relay,
    gate: Arc<dyn OutputGate>,
    client: reqwest::Client,
    timeouts: Timeouts,
    alerts: Option<PhoneAlertHub>,
}
/// Sends what waits for the relay, one at a time.
async fn deliver(shared: Weak<Shared>, notify: Arc<Notify>, ctx: Delivery) {
    let Delivery {
        relay: Relay { cfg, creds },
        gate,
        client,
        timeouts,
        alerts,
    } = ctx;
    while let Some(s) = shared.upgrade() {
        let (job, next_due) = {
            let mut state = lock(&s.state);
            let job = state.outbox.take(Instant::now());
            (job, state.outbox.next_due())
        };
        let Some(job) = job else {
            drop(s);
            wait(&notify, next_due).await;
            continue;
        };
        let source = creds.clone();
        let (sent, merges) = match tokio::task::spawn_blocking(move || source.load()).await {
            Ok(Ok(credentials)) => {
                let sender = Sender {
                    client: &client,
                    cfg: &cfg,
                    credentials: &credentials,
                    gate: gate.as_ref(),
                    timeouts,
                    seal: alerts.as_ref().and_then(PhoneAlertHub::seal_store),
                };
                let sent = sender.send(&job.ev).await;
                (sent, job.ev.kind == PushKind::BotReply && sender.seals())
            }
            result => {
                let mut state = lock(&s.state);
                state.stats.skipped_creds += 1;
                if state.stats.skipped_creds.is_power_of_two() {
                    tracing::warn!(kind = ?result.err().map(|_| "loader task failed").unwrap_or("credentials invalid"), count = state.stats.skipped_creds, "push credentials unavailable");
                }
                (Sent::UNREACHED, false)
            }
        };
        // It did not reach every registered device (relay error, unreadable credentials, a rate-limited or unavailable
        // device, or no device at all): the phone socket gets the alert again, once, with via_push: false and the same
        // event id. A phone the push missed shows it and one that already showed it drops the repeat.
        let falls_back = job.ev.kind != PushKind::Dismiss
            && job.is_first()
            && !sent.everywhere
            && gate.allowed(&job.ev.thread_id).await;
        let mut state = lock(&s.state);
        // Under the lock a settle cancels through, so one that came first leaves no fallback.
        if falls_back
            && !state.outbox.is_cancelled()
            && let Some(event_id) = job.ev.event_id.as_deref()
        {
            publish_alert(alerts.as_ref(), &job.ev, event_id, false, gate.as_ref());
        }
        if sent.ok && !job.is_counted() {
            state.stats.sent += 1;
        } else if !sent.ok && job.is_first() {
            state.stats.failed += 1;
        }
        state
            .outbox
            .finish(job, sent, merges, timeouts.backoff_base, Instant::now());
    }
}
/// Every host gate for an alert (output gate, bot alerts, turn mode, quiet hours and, when the person asked for alerts
/// only while away, presence). The last cancel check, the phone alert and its place in the outbox share one lock, so a
/// settle either cancels it or comes after it: the phone always gets an alert before the dismissal that answers it.
async fn admit(s: &Shared, mut ev: DoorbellEvent, ctx: &Admission) {
    let gate = ctx.gate.as_ref();
    if !gate.allowed(&ev.thread_id).await {
        lock(&s.state).stats.skipped_gate += 1;
        return;
    }
    let settings = gate.notification_settings();
    if ev.bot_id.is_some() && ev.kind != PushKind::NeedsYou && !gate.bot_alerts_enabled() {
        lock(&s.state).stats.skipped_gate += 1;
        return;
    }
    let turns = &settings.turn_complete_mode;
    let unwanted = match ev.kind {
        PushKind::TurnCompleted => {
            *turns == TurnCompleteNotificationMode::Off
                || (*turns == TurnCompleteNotificationMode::LongOnly
                    && ev.turn_duration_ms.unwrap_or(0) < LONG_TURN_THRESHOLD_MS)
        }
        PushKind::TurnFailed => *turns == TurnCompleteNotificationMode::Off,
        _ => false,
    };
    if unwanted || is_muted_by_quiet_hours(&settings, ev.kind, chrono::Utc::now()) {
        lock(&s.state).stats.skipped_quiet += 1;
        return;
    }
    let wait = if ev.from_held {
        None
    } else {
        until_away(&ev, &settings, ctx).await
    };
    let mut state = lock(&s.state);
    let now = Instant::now();
    if state.is_cancelled(&ev, now) {
        state.stats.held_cancelled += 1;
        return;
    }
    if let Some(wait) = wait {
        let key = HeldKey {
            thread_id: ev.thread_id.as_str().to_owned(),
            request_id: ev.request_id.clone(),
            kind: ev.kind,
        };
        if let HoldPushOutcome::FlushNow(mut first) = state.held.push(key, ev, now, wait) {
            first.from_held = true;
            state.stats.held_flushed += 1;
            state.queue.push_back(first);
        }
        return;
    }
    let event_id = ev.event_id.get_or_insert_with(random_event_id).clone();
    if ev.kind != PushKind::NeedsYou {
        state.prune_tombstones(now);
        let newest = state
            .newest
            .entry(ev.thread_id.as_str().to_owned())
            .or_insert((ev.seq, now));
        *newest = (newest.0.max(ev.seq), now);
    }
    publish_alert(ctx.alerts.as_ref(), &ev, &event_id, ctx.via_push, gate);
    if ctx.via_push {
        state.outbox.alert(ev, now);
        s.outgoing.notify_one();
    }
}
/// How long an alert waits because the person is at the computer. Only when they asked for that; otherwise alerts go to
/// the phone whether the computer is in use or not.
async fn until_away(
    ev: &DoorbellEvent,
    settings: &HostNotificationSettings,
    ctx: &Admission,
) -> Option<Duration> {
    if settings.phone_delivery() == PhoneDelivery::Always || ctx.suppress_window.is_zero() {
        return None;
    }
    let ask = ev.kind == PushKind::NeedsYou;
    if ask && (settings.held_escalation_secs == 0 || !ctx.gate.has_active_desktop()) {
        return None;
    }
    let away_after = Duration::from_secs(u64::from(settings.away_after_secs.max(5)));
    // A locked, sleeping or headless computer has no one at it.
    let idle = probe_idle(&ctx.presence)
        .await
        .filter(|idle| *idle < away_after)?;
    Some(if ask {
        Duration::from_secs(u64::from(settings.held_escalation_secs))
    } else {
        // The earliest moment they can be away; it is checked again then.
        (away_after - idle).max(Duration::from_secs(1))
    })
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
