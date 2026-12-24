//! Notify (`push.go:692-989`): dedupe, coalescing, the per-host and per-device limits, the delivery queue and its
//! workers, and the background sweep and counter log (`push.go:991-1023`).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::strictjson::{self, Fields, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch};
use tokio::time::MissedTickBehavior;

use super::registry::{Device, FlushTimer, State, take_keyed};
use super::{MAX_PUSH_HOST_BUCKETS, PUSH_DEDUPE_TTL, PushStats, Shared, bump, dur_ns, lock};
use crate::extensions::push::provider::{
    PUSH_KIND_BOT_REPLY, PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU, PUSH_KIND_TURN_COMPLETED,
    PUSH_KIND_TURN_FAILED, PUSH_MAX_COLLAPSE_ID, PushMessage, PushOutcome, PushTarget,
};
use crate::extensions::push::sealed::SealedEnvelope;

/// Fixed alert copy; hosts cannot change it (`push.go:70-81`).
const PUSH_TITLE: &str = "GOAT";
const PUSH_BODY_BOT_REPLY: &str = "New bot reply";
const PUSH_BODY_NEEDS_YOU: &str = "Needs your attention";
const PUSH_BODY_TURN_COMPLETED: &str = "Turn finished";
const PUSH_BODY_TURN_FAILED: &str = "Turn failed";
const PUSH_COLLAPSE_REPLY: &str = "goat-bot-reply";
const PUSH_COLLAPSE_TURN_PREFIX: &str = "goat-turn:";
/// Keys an Android dismiss per thread so only the newest is kept.
const PUSH_COLLAPSE_DISMISS_PREFIX: &str = "goat-dismiss:";

/// `hex(SHA-256(s)[:16])`.
fn short_hash(s: &str) -> String {
    hex::encode(&Sha256::digest(s.as_bytes())[..16])
}

/// `pushDismissCollapseID` (`push.go:83-90`): the per-thread collapse key of a dismiss (at most 64 bytes, hashed when
/// long). The FCM adapter uses it.
pub fn push_dismiss_collapse_id(thread_id: &str) -> String {
    if PUSH_COLLAPSE_DISMISS_PREFIX.len() + thread_id.len() <= PUSH_MAX_COLLAPSE_ID {
        return format!("{PUSH_COLLAPSE_DISMISS_PREFIX}{thread_id}");
    }
    format!("{PUSH_COLLAPSE_DISMISS_PREFIX}{}", short_hash(thread_id))
}

#[cfg(test)]
pub(super) fn dismiss_collapse_id(thread_id: &str) -> String {
    push_dismiss_collapse_id(thread_id)
}

/// `pushTurnCollapseID` (`push.go:92-107`): a deterministic per-thread collapse id within the 64-byte APNs and FCM
/// ceiling, hashing thread ids longer than 54 bytes.
pub(super) fn turn_collapse_id(thread_id: &str, event_id: &str) -> String {
    if !thread_id.is_empty() {
        if PUSH_COLLAPSE_TURN_PREFIX.len() + thread_id.len() <= PUSH_MAX_COLLAPSE_ID {
            return format!("{PUSH_COLLAPSE_TURN_PREFIX}{thread_id}");
        }
        return format!("{PUSH_COLLAPSE_TURN_PREFIX}{}", short_hash(thread_id));
    }
    if event_id.len() <= PUSH_MAX_COLLAPSE_ID {
        return event_id.to_string();
    }
    format!("{PUSH_COLLAPSE_TURN_PREFIX}{}", short_hash(event_id))
}

/// What one notify request did, without naming devices (`PushNotifyResult`); the 202 answer's body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PushNotifyResult {
    pub accepted: u64,
    pub coalesced: u64,
    pub duplicate: u64,
    pub rate_limited: u64,
    pub unavailable: u64,
}

/// What a sealed notify's answer adds (`unsealedDeviceIds`, `goneDeviceIds`): the account's registrations that got no
/// envelope and are not another name of a phone that did, and the envelopes' devices that are not registered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PushRoster {
    pub(crate) unsealed: Vec<String>,
    pub(crate) gone: Vec<String>,
}

const RESULT_FIELDS: [&str; 5] = [
    "accepted",
    "coalesced",
    "duplicate",
    "rateLimited",
    "unavailable",
];

impl PushNotifyResult {
    /// Go's `json.Marshal`: `{"accepted":..,"coalesced":..,"duplicate":..,"rateLimited":..,"unavailable":..}`.
    pub fn to_json(&self) -> Vec<u8> {
        self.to_json_with(&PushRoster::default())
    }

    /// The same, with the roster's lists behind the counters when they are not empty.
    pub(crate) fn to_json_with(self, roster: &PushRoster) -> Vec<u8> {
        let v = [
            self.accepted,
            self.coalesced,
            self.duplicate,
            self.rate_limited,
            self.unavailable,
        ];
        let lists = [
            ("unsealedDeviceIds", &roster.unsealed),
            ("goneDeviceIds", &roster.gone),
        ];
        strictjson::encode(&Value::Object(
            RESULT_FIELDS
                .iter()
                .zip(v)
                .map(|(k, n)| ((*k).to_string(), Value::int(n)))
                .chain(
                    lists
                        .into_iter()
                        .filter(|(_, l)| !l.is_empty())
                        .map(|(k, l)| (k.to_string(), Value::strings(Some(l)))),
                )
                .collect(),
        ))
    }

    /// Go's `json.Unmarshal` of a 202 answer (a host reading the relay's reply).
    pub fn from_json(b: &[u8]) -> Result<Self, strictjson::Error> {
        let v = strictjson::parse(b)?;
        let f = Fields::of(&v, &RESULT_FIELDS)?;
        Ok(Self {
            accepted: f.u64("accepted")?,
            coalesced: f.u64("coalesced")?,
            duplicate: f.u64("duplicate")?,
            rate_limited: f.u64("rateLimited")?,
            unavailable: f.u64("unavailable")?,
        })
    }
}

/// A notify request after its checks (`pushNotify`).
#[derive(Clone, Default)]
pub(crate) struct Notify {
    pub(crate) account: String,
    pub(crate) event_id: String,
    pub(crate) kind: String,
    /// None: every device of the account.
    pub(crate) targets: Option<Vec<String>>,
    pub(crate) ttl: Duration,
    pub(crate) badge: Option<i64>,
    pub(crate) thread_id: String,
    pub(crate) bot_id: String,
    pub(crate) environment_id: String,
    /// The raw signing key, for the per-host limit.
    pub(crate) host: [u8; 32],
    /// A sealed notify: one envelope per device, and nothing above but account, event, ttl and a clear's badge.
    pub(crate) sealed: Option<Vec<SealedEnvelope>>,
    /// Devices the roster leaves out, with every registration that shares their token.
    pub(crate) withheld: Vec<String>,
}

/// Why a notify was refused (`errPush*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NotifyError {
    #[error("push service closed")]
    Closed,
    #[error("host rate limited")]
    HostLimited,
    #[error("push dedupe table full")]
    Busy,
    #[error("push store write failed")]
    Store,
}

/// One queued delivery (`pushJob`). No `Debug`: it holds the device token.
pub(super) struct Job {
    account: String,
    device: String,
    /// The registration it was queued for ([`Device::instance`]).
    instance: u64,
    target: PushTarget,
    msg: PushMessage,
}

/// `dedupeKey`: SHA-256 of account, event and device, each followed by a NUL, cut to 16 bytes.
pub(super) fn dedupe_key(account: &str, event_id: &str, device: &str) -> [u8; 16] {
    let mut h = Sha256::new();
    for s in [account, event_id, device] {
        h.update(s.as_bytes());
        h.update([0u8]);
    }
    let sum = h.finalize();
    let mut k = [0u8; 16];
    k.copy_from_slice(&sum[..16]);
    k
}

/// The provider message of one device's envelope (`sealedMessage`).
fn sealed_message(n: &Notify, e: &SealedEnvelope) -> PushMessage {
    PushMessage {
        event_id: n.event_id.clone(),
        badge: n.badge.filter(|_| e.is_clear()),
        ttl: n.ttl,
        collapse_id: e.collapse_token.clone(),
        sealed: Some(e.clone()),
        ..PushMessage::default()
    }
}

/// `message`: the provider message for a notify, with the fixed copy for its kind.
pub(super) fn message(n: &Notify) -> PushMessage {
    if n.kind == PUSH_KIND_DISMISS {
        return PushMessage {
            kind: n.kind.clone(),
            event_id: n.event_id.clone(),
            badge: n.badge,
            ttl: n.ttl,
            thread_id: n.thread_id.clone(),
            environment_id: n.environment_id.clone(),
            ..PushMessage::default()
        };
    }
    let (body, collapse_id) = match n.kind.as_str() {
        PUSH_KIND_NEEDS_YOU => (PUSH_BODY_NEEDS_YOU, String::new()),
        PUSH_KIND_TURN_COMPLETED => (
            PUSH_BODY_TURN_COMPLETED,
            turn_collapse_id(&n.thread_id, &n.event_id),
        ),
        PUSH_KIND_TURN_FAILED => (
            PUSH_BODY_TURN_FAILED,
            turn_collapse_id(&n.thread_id, &n.event_id),
        ),
        _ => (PUSH_BODY_BOT_REPLY, PUSH_COLLAPSE_REPLY.to_string()),
    };
    PushMessage {
        kind: n.kind.clone(),
        event_id: n.event_id.clone(),
        title: PUSH_TITLE.into(),
        body: body.into(),
        badge: n.badge,
        ttl: n.ttl,
        collapse_id,
        thread_id: n.thread_id.clone(),
        bot_id: n.bot_id.clone(),
        environment_id: n.environment_id.clone(),
        sealed: None,
    }
}

impl State {
    /// `seenLocked`: whether `k` was marked within the dedupe TTL.
    fn seen_at(&self, k: &[u8; 16], now: i128) -> bool {
        self.seen.get(k).is_some_and(|exp| now < *exp)
    }

    /// `sweepSeenLocked`: drops expired dedupe entries from the front of the insertion order. Entries share one TTL,
    /// so the order is also expiry order; unexpired entries are never dropped.
    pub(super) fn sweep_seen(&mut self, now: i128) {
        while let Some(k) = self.seen_order.front() {
            if self.seen.get(k).is_some_and(|exp| now < *exp) {
                break;
            }
            self.seen.remove(k);
            self.seen_order.pop_front();
        }
    }

    /// `rosterLocked`: who a sealed notify did not reach by name. A phone registered under several ids has one token, so
    /// an id is covered when any covered or withheld id has its token.
    fn roster(&self, n: &Notify, envelopes: &[SealedEnvelope]) -> PushRoster {
        let named: Vec<&str> = envelopes
            .iter()
            .map(|e| e.device_id.as_str())
            .chain(n.withheld.iter().map(String::as_str))
            .collect();
        let tokens: HashSet<(&str, &str)> = named
            .iter()
            .filter_map(|id| self.device(&n.account, id))
            .map(|d| (d.platform.as_str(), d.token.as_str()))
            .collect();
        let mut unsealed: Vec<String> = self
            .accounts
            .get(&n.account)
            .into_iter()
            .flatten()
            .filter(|(id, d)| {
                !named.contains(&id.as_str())
                    && !tokens.contains(&(d.platform.as_str(), d.token.as_str()))
            })
            .map(|(id, _)| id.clone())
            .collect();
        unsealed.sort_unstable();
        let gone = envelopes
            .iter()
            .filter(|e| self.device(&n.account, &e.device_id).is_none())
            .map(|e| e.device_id.clone())
            .collect();
        PushRoster { unsealed, gone }
    }

    /// `markLocked`: records `k`; the caller has checked there is room.
    fn mark_seen(&mut self, k: [u8; 16], now: i128) {
        if !self.seen.contains_key(&k) {
            self.seen_order.push_back(k);
        }
        self.seen.insert(k, now + dur_ns(PUSH_DEDUPE_TTL));
    }
}

/// One device's part of a notify, planned under the state lock and acted on after the dedupe write.
struct Step<'a> {
    device: String,
    instance: u64,
    key: [u8; 16],
    /// The delivery queue slot reserved for the device; None: the notification joins its coalescing window. A slot
    /// not used (the notify failed, or the device went away) goes back to the queue when this is dropped.
    slot: Option<mpsc::Permit<'a, Job>>,
}

/// The queued delivery of `msg` to `d`.
fn job(d: &Device, account: &str, device: &str, msg: PushMessage) -> Job {
    Job {
        account: account.to_string(),
        device: device.to_string(),
        instance: d.instance,
        target: PushTarget {
            platform: d.platform.clone(),
            environment: d.env.clone(),
            token: d.token.clone(),
        },
        msg,
    }
}

impl Shared {
    /// `notify`: rings the doorbell for `n.account`'s devices. Every device is planned first; the new dedupe entries
    /// are made durable with one write; then the plan is acted on, so an acknowledged event stays a duplicate after a
    /// crash or restart whatever its timestamp.
    ///
    /// The plan reserves a queue slot for every delivery before the dedupe write (Go only samples the free room): a
    /// coalescing flush running in between cannot take it, so an event durably marked seen is always queued.
    pub(super) fn notify(
        self: &Arc<Self>,
        n: Notify,
    ) -> Result<(PushNotifyResult, PushRoster), NotifyError> {
        let mut res = PushNotifyResult::default();
        let mut roster = PushRoster::default();
        let now = self.now();
        let msg = |device: &str| match &n.sealed {
            None => message(&n),
            Some(envelopes) => envelopes
                .iter()
                .find(|e| e.device_id == device)
                .map(|e| sealed_message(&n, e))
                .unwrap_or_default(),
        };
        let coalescing = n.kind == PUSH_KIND_BOT_REPLY && !self.cfg.coalesce_window.is_zero();

        let mut seen_io = lock(&self.seen_io);
        let mut plan = Vec::new();
        {
            let mut guard = self.state();
            let st = &mut *guard;
            if st.closed {
                return Err(NotifyError::Closed);
            }
            if !take_keyed(
                &mut st.hosts,
                n.host,
                now,
                self.cfg.host_rate,
                self.cfg.host_burst,
                MAX_PUSH_HOST_BUCKETS,
            ) {
                drop(guard);
                bump(&self.counters.host_limited);
                return Err(NotifyError::HostLimited);
            }
            let devices: Vec<String> = match (&n.sealed, &n.targets) {
                (Some(envelopes), _) => {
                    roster = st.roster(&n, envelopes);
                    envelopes
                        .iter()
                        .map(|e| e.device_id.clone())
                        .filter(|id| !roster.gone.contains(id))
                        .collect()
                }
                (None, None) => st
                    .accounts
                    .get(&n.account)
                    .map(|a| a.keys().cloned().collect())
                    .unwrap_or_default(),
                (None, Some(targets)) => {
                    let mut found = Vec::with_capacity(targets.len());
                    for id in targets {
                        if st.device(&n.account, id).is_some() {
                            found.push(id.clone());
                        } else {
                            res.unavailable += 1;
                        }
                    }
                    found
                }
            };
            // Room for every device's dedupe entry up front, so a request is refused whole or not at all.
            st.sweep_seen(now);
            let fresh = devices
                .iter()
                .filter(|d| !st.seen_at(&dedupe_key(&n.account, &n.event_id, d), now))
                .count();
            if st.seen.len() + fresh > self.cfg.dedupe_entries {
                return Err(NotifyError::Busy);
            }
            for id in devices {
                let key = dedupe_key(&n.account, &n.event_id, &id);
                let seen = st.seen_at(&key, now);
                let Some(d) = st.device_mut(&n.account, &id) else {
                    continue;
                };
                if !self.providers.contains_key(&d.platform) {
                    res.unavailable += 1;
                    bump(&self.counters.disabled);
                    continue;
                }
                if seen {
                    res.duplicate += 1;
                    bump(&self.counters.duplicate);
                    continue;
                }
                let instance = d.instance;
                if coalescing && d.coalesce_until.is_some_and(|until| now < until) {
                    plan.push(Step {
                        device: id,
                        instance,
                        key,
                        slot: None,
                    });
                    continue;
                }
                if !d
                    .bucket
                    .take(now, self.cfg.device_rate, self.cfg.device_burst)
                {
                    res.rate_limited += 1;
                    bump(&self.counters.rate_limited);
                    continue;
                }
                // Not remembered when the queue has no room: the host may retry the event.
                let Ok(slot) = self.jobs.try_reserve() else {
                    res.unavailable += 1;
                    bump(&self.counters.dropped);
                    continue;
                };
                plan.push(Step {
                    device: id,
                    instance,
                    key,
                    slot: Some(slot),
                });
            }
        }

        if !plan.is_empty() {
            let keys: Vec<[u8; 16]> = plan.iter().map(|s| s.key).collect();
            self.append_seen(&mut seen_io, &keys, now + dur_ns(PUSH_DEDUPE_TTL))
                .map_err(|_| NotifyError::Store)?;
        }

        let need_compact_seen = {
            let mut guard = self.state();
            let st = &mut *guard;
            for step in plan {
                st.mark_seen(step.key, now);
                let closed = st.closed;
                let d = match st.device_mut(&n.account, &step.device) {
                    Some(d) if !closed && d.instance == step.instance => d,
                    _ => {
                        res.unavailable += 1;
                        continue;
                    }
                };
                let Some(slot) = step.slot else {
                    d.pending = Some(msg(&step.device));
                    if d.timer.is_none() {
                        let after = d.coalesce_until.map_or(0, |until| until - now);
                        d.timer = Some(self.arm_flush(&n.account, &step.device, after));
                    }
                    res.coalesced += 1;
                    bump(&self.counters.coalesced);
                    continue;
                };
                slot.send(job(d, &n.account, &step.device, msg(&step.device)));
                if coalescing {
                    d.coalesce_until = Some(now + dur_ns(self.cfg.coalesce_window));
                }
                res.accepted += 1;
            }
            self.cfg.store.is_some()
                && seen_io.records >= 2 * st.seen.len() + self.cfg.compact_every
        };

        if need_compact_seen && self.compact_seen(&mut seen_io).is_err() {
            bump(&self.counters.save_failures);
        }
        Ok((res, roster))
    }

    /// `enqueueLocked`: queues a delivery for `d`, or counts it dropped when the queue is full.
    fn enqueue(&self, d: &Device, account: &str, device: &str, msg: PushMessage) -> bool {
        if self.jobs.try_send(job(d, account, device, msg)).is_ok() {
            return true;
        }
        bump(&self.counters.dropped);
        false
    }

    /// Fires `device`'s coalescing flush now, as its timer does when the window ends.
    #[cfg(test)]
    pub(super) fn fire_flush(&self, account: &str, device: &str) {
        let id = self
            .state()
            .device(account, device)
            .and_then(|d| d.timer.as_ref().map(|t| t.id));
        if let Some(id) = id {
            self.flush(account, device, id);
        }
    }

    /// `armFlushLocked`: sends the device's latest coalesced bot_reply when its window ends (`after` nanoseconds).
    fn arm_flush(self: &Arc<Self>, account: &str, device: &str, after: i128) -> FlushTimer {
        let id = self.next_id();
        let shared = Arc::clone(self);
        let (account, device) = (account.to_string(), device.to_string());
        let delay = Duration::from_nanos(u64::try_from(after.max(0)).unwrap_or(u64::MAX));
        let handle = self
            .rt
            .spawn(async move {
                tokio::time::sleep(delay).await;
                shared.flush(&account, &device, id);
            })
            .abort_handle();
        FlushTimer { id, handle }
    }

    fn flush(&self, account: &str, device: &str, id: u64) {
        let mut st = self.state();
        if st.closed {
            return;
        }
        let Some(d) = st.device_mut(account, device) else {
            return;
        };
        if d.timer.as_ref().map(|t| t.id) != Some(id) {
            return;
        }
        d.timer = None;
        let Some(m) = d.pending.take() else {
            return;
        };
        let now = self.now();
        if !d
            .bucket
            .take(now, self.cfg.device_rate, self.cfg.device_burst)
        {
            bump(&self.counters.rate_limited);
            return;
        }
        d.coalesce_until = Some(now + dur_ns(self.cfg.coalesce_window));
        self.enqueue(d, account, device, m);
    }

    /// Whether the registration `job` was queued for still exists.
    fn is_registered(&self, job: &Job) -> bool {
        self.state()
            .device(&job.account, &job.device)
            .is_some_and(|d| d.instance == job.instance)
    }

    /// `deliver`: one provider call, bounded by the send timeout and cancelled by close.
    async fn deliver(self: &Arc<Self>, job: Job, stop: &mut watch::Receiver<bool>) {
        let Some(provider) = self.providers.get(&job.target.platform).cloned() else {
            bump(&self.counters.disabled);
            return;
        };
        // Queued, then unregistered or erased: the phone no longer asked for it.
        if !self.is_registered(&job) {
            bump(&self.counters.dropped);
            return;
        }
        let send =
            tokio::time::timeout(self.cfg.send_timeout, provider.send(&job.target, &job.msg));
        // Go ignores the provider's error and reads the outcome; an error, a timeout or a cancel is a failure.
        let out = tokio::select! {
            r = send => match r {
                Ok(Ok(out)) => out,
                _ => PushOutcome::Failed,
            },
            _ = stop.wait_for(|s| *s) => PushOutcome::Failed,
        };
        match out {
            PushOutcome::Delivered => bump(&self.counters.delivered),
            PushOutcome::TokenGone => {
                let shared = Arc::clone(self);
                let Job {
                    account,
                    device,
                    target,
                    ..
                } = job;
                let pruned = tokio::task::spawn_blocking(move || {
                    shared.prune(&account, &device, &target.token)
                })
                .await;
                if pruned.is_err() {
                    bump(&self.counters.failed);
                }
            }
            PushOutcome::Failed => bump(&self.counters.failed),
        }
    }
}

/// A delivery worker (`worker`): takes jobs off the queue until close.
pub(super) async fn worker(shared: Arc<Shared>) {
    let mut stop = shared.stop.subscribe();
    loop {
        let job = tokio::select! {
            biased;
            _ = stop.wait_for(|s| *s) => return,
            job = async { shared.jobs_rx.lock().await.recv().await } => match job {
                Some(job) => job,
                None => return,
            },
        };
        shared.deliver(job, &mut stop).await;
    }
}

/// `background`: sweeps expired tombstones and dedupe entries every `save_every`, and logs the aggregate counters at
/// most once a minute of the service clock, when they changed.
pub(super) async fn background(shared: Arc<Shared>) {
    let mut stop = shared.stop.subscribe();
    let period = shared.cfg.save_every;
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_log: Option<i128> = None;
    let mut last = PushStats::default();
    loop {
        tokio::select! {
            biased;
            _ = stop.wait_for(|s| *s) => return,
            _ = tick.tick() => {}
        }
        let now = shared.now();
        {
            let mut st = shared.state();
            st.tombs.retain(|_, t| now < t.until);
            st.sweep_seen(now);
        }
        if shared.erase_pending() {
            let retry = Arc::clone(&shared);
            // Awaited, so close waits for it; a panic in it was already reported by the panic hook.
            let _ = tokio::task::spawn_blocking(move || retry.retry_erase()).await;
        }
        let Some(log) = &shared.log else {
            continue;
        };
        if last_log.is_none_or(|at| now - at >= dur_ns(Duration::from_secs(60))) {
            let st = shared.stats();
            if st != last {
                log(&format!(
                    "goat2-pen relay: push registered={} delivered={} failed={} pruned={} disabled={} coalesced={} duplicate={} rate_limited={} dropped={} host_limited={}",
                    st.registered,
                    st.delivered,
                    st.failed,
                    st.pruned,
                    st.disabled,
                    st.coalesced,
                    st.duplicate,
                    st.rate_limited,
                    st.dropped,
                    st.host_limited
                ));
                last = st;
            }
            last_log = Some(now);
        }
    }
}
