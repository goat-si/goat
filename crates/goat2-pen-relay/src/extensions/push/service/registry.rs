//! Registrations: ownership, replay timestamps, tombstones and capacity (`push.go:442-669`), and the token buckets
//! behind every rate limit (`push.go:189-216, 671-690`).

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::atomic::Ordering;

use super::store::JournalEntry;
use super::{
    MAX_PUSH_SRC_BUCKETS, PUSH_TOMBSTONE_TTL, Shared, bump, dur_ns, lock, sat_i64, unix_ms,
};
use crate::extensions::push::provider::PushMessage;

/// A plain token bucket (`pushBucket`); the zero value starts full on first use. Times are signed Unix nanoseconds.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Bucket {
    tokens: f64,
    last: i128,
    init: bool,
}

/// Go's `Duration.Seconds` of `a - b` (`Time.Sub` saturates at the int64 range).
fn seconds(a: i128, b: i128) -> f64 {
    let d = sat_i64(a - b);
    let (sec, nsec) = (d / 1_000_000_000, d % 1_000_000_000);
    sec as f64 + nsec as f64 / 1e9
}

impl Bucket {
    pub(super) fn take(&mut self, now: i128, rate: f64, burst: f64) -> bool {
        if !self.init {
            (self.tokens, self.last, self.init) = (burst, now, true);
        }
        let dt = seconds(now, self.last);
        if dt > 0.0 {
            self.tokens += dt * rate;
            if self.tokens > burst {
                self.tokens = burst;
            }
            self.last = now;
        }
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }

    pub(super) fn full(&self, now: i128, rate: f64, burst: f64) -> bool {
        !self.init || self.tokens + seconds(now, self.last) * rate >= burst
    }
}

/// `takeKeyed`: takes one token from `m[key]`, creating it; a full map first drops idle (full) buckets, and refuses
/// when every bucket is busy.
pub(super) fn take_keyed<K: Hash + Eq>(
    m: &mut HashMap<K, Bucket>,
    key: K,
    now: i128,
    rate: f64,
    burst: f64,
    max: usize,
) -> bool {
    if !m.contains_key(&key) && m.len() >= max {
        m.retain(|_, b| !b.full(now, rate, burst));
        if m.len() >= max {
            return false;
        }
    }
    m.entry(key).or_default().take(now, rate, burst)
}

/// The pre-auth source buckets (Go's `srcs` and `notifySrcs` under `sourceMu`, a leaf lock).
#[derive(Default)]
pub(super) struct Sources {
    register: HashMap<String, Bucket>,
    notify: HashMap<String, Bucket>,
}

/// An (account id, device id) pair (`pushKey`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) account: String,
    pub(super) device: String,
}

impl Key {
    pub(super) fn new(account: &str, device: &str) -> Self {
        Self {
            account: account.into(),
            device: device.into(),
        }
    }
}

/// A coalescing flush timer: the task that sends a device's latest bot_reply when its window ends. `id` stands in
/// for Go's timer identity (`cur.timer != t`).
pub(super) struct FlushTimer {
    pub(super) id: u64,
    pub(super) handle: tokio::task::AbortHandle,
}

/// One registration (`pushDevice`).
pub(super) struct Device {
    pub(super) platform: String,
    pub(super) env: String,
    /// The gateway token; never logged.
    pub(super) token: String,
    /// The owner's raw Ed25519 public key.
    pub(super) owner: [u8; 32],
    pub(super) last_ts: i64,
    pub(super) registered_ms: i64,
    /// Which registration this is: a notify that planned against one does not act on its replacement (Go compares
    /// the device pointer).
    pub(super) instance: u64,
    // Runtime only.
    pub(super) bucket: Bucket,
    pub(super) coalesce_until: Option<i128>,
    pub(super) pending: Option<PushMessage>,
    pub(super) timer: Option<FlushTimer>,
}

impl Device {
    pub(super) fn stop_timer(&mut self) {
        if let Some(t) = self.timer.take() {
            t.handle.abort();
        }
        self.pending = None;
    }
}

/// A deleted registration's last timestamp, kept until `until` so an older register stays refused (`pushTomb`).
pub(super) struct Tomb {
    pub(super) last_ts: i64,
    pub(super) until: i128,
}

/// Everything under Go's `mu`.
#[derive(Default)]
pub(super) struct State {
    pub(super) closed: bool,
    /// Account id to device id to registration (Go's `devices` and `byAccount` in one).
    pub(super) accounts: HashMap<String, HashMap<String, Device>>,
    /// How many registrations `accounts` holds.
    pub(super) devices: usize,
    pub(super) tombs: HashMap<Key, Tomb>,
    /// Per signing host key.
    pub(super) hosts: HashMap<[u8; 32], Bucket>,
    /// Dedupe key to expiry; `seen_order` keeps insertion order, which is expiry order (one TTL).
    pub(super) seen: HashMap<[u8; 16], i128>,
    pub(super) seen_order: VecDeque<[u8; 16]>,
}

impl State {
    pub(super) fn device(&self, account: &str, device: &str) -> Option<&Device> {
        self.accounts.get(account)?.get(device)
    }

    pub(super) fn device_mut(&mut self, account: &str, device: &str) -> Option<&mut Device> {
        self.accounts.get_mut(account)?.get_mut(device)
    }

    pub(super) fn account_len(&self, account: &str) -> usize {
        self.accounts.get(account).map_or(0, HashMap::len)
    }

    /// `putLocked`: installs `d`, replacing any registration or tombstone for its key.
    pub(super) fn put(&mut self, account: &str, device: &str, d: Device) {
        self.remove(account, device);
        self.tombs.remove(&Key::new(account, device));
        self.accounts
            .entry(account.to_string())
            .or_default()
            .insert(device.to_string(), d);
        self.devices += 1;
    }

    /// `dropLocked`: removes the registration and stops its coalescing timer.
    pub(super) fn remove(&mut self, account: &str, device: &str) -> Option<Device> {
        let acct = self.accounts.get_mut(account)?;
        let mut d = acct.remove(device)?;
        if acct.is_empty() {
            self.accounts.remove(account);
        }
        self.devices -= 1;
        d.stop_timer();
        Some(d)
    }

    /// Close's sweep: every coalescing timer stopped, every pending notification dropped.
    pub(super) fn stop_timers(&mut self) {
        for d in self.accounts.values_mut().flat_map(HashMap::values_mut) {
            d.stop_timer();
        }
    }

    /// `tombRoomLocked`: whether a tombstone for `k` fits, sweeping expired ones when the table is full. Unexpired
    /// tombstones are never evicted: they are what stops a replayed register.
    pub(super) fn tomb_room(&mut self, k: &Key, now: i128, max: usize) -> bool {
        if self.tombs.contains_key(k) || self.tombs.len() < max {
            return true;
        }
        self.tombs.retain(|_, t| now < t.until);
        self.tombs.len() < max
    }
}

/// A register request after its checks (`pushRegistration`). No `Debug`: it holds the device token.
#[derive(Clone)]
pub(crate) struct Registration {
    pub(crate) account: String,
    pub(crate) device: String,
    pub(crate) platform: String,
    pub(crate) env: String,
    pub(crate) token: String,
    pub(crate) owner: [u8; 32],
    pub(crate) ts_ms: i64,
    /// `PushService::erasures` before the entitlement was checked.
    pub(crate) erasures: u64,
}

/// Why a register or unregister was refused (`errPush*`, with Go's texts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RegistryError {
    #[error("device registered to another key")]
    Hijack,
    #[error("stale timestamp")]
    Stale,
    #[error("too many devices for this account")]
    AccountFull,
    #[error("push registry full")]
    Full,
    #[error("device not registered")]
    NotFound,
    #[error("push service closed")]
    Closed,
    #[error("push store write failed")]
    Store,
    #[error("an account was erased since the entitlement check")]
    Erased,
}

impl Shared {
    /// `register`: adds or refreshes a registration and returns its registration time (Unix ms). With a store the
    /// change is fsynced to the journal before it is applied.
    pub(super) fn register(&self, r: Registration) -> Result<i64, RegistryError> {
        let now = self.now();
        let mut journal = lock(&self.journal);
        if self.erasures.load(Ordering::Acquire) != r.erasures {
            return Err(RegistryError::Erased);
        }
        {
            let st = self.state();
            if st.closed {
                return Err(RegistryError::Closed);
            }
            match st.device(&r.account, &r.device) {
                Some(existing) => {
                    if existing.owner != r.owner {
                        return Err(RegistryError::Hijack);
                    }
                    if r.ts_ms <= existing.last_ts {
                        return Err(RegistryError::Stale);
                    }
                }
                None => {
                    if let Some(t) = st.tombs.get(&Key::new(&r.account, &r.device))
                        && now < t.until
                        && r.ts_ms <= t.last_ts
                    {
                        return Err(RegistryError::Stale);
                    }
                    if st.account_len(&r.account) >= self.cfg.max_devices_per_account {
                        return Err(RegistryError::AccountFull);
                    }
                    if st.devices >= self.cfg.max_devices {
                        return Err(RegistryError::Full);
                    }
                }
            }
        }

        let at = unix_ms(now);
        self.append_journal(&mut journal, &JournalEntry::put(&r, at))
            .map_err(|_| RegistryError::Store)?;

        {
            let mut st = self.state();
            // The journal lock is still held, so no register, unregister or prune ran since the checks above.
            if let Some(d) = st.device_mut(&r.account, &r.device) {
                d.platform = r.platform;
                d.env = r.env;
                d.token = r.token;
                d.last_ts = r.ts_ms;
                d.registered_ms = at;
            } else {
                let d = Device {
                    platform: r.platform,
                    env: r.env,
                    token: r.token,
                    owner: r.owner,
                    last_ts: r.ts_ms,
                    registered_ms: at,
                    instance: self.next_id(),
                    bucket: Bucket::default(),
                    coalesce_until: None,
                    pending: None,
                    timer: None,
                };
                st.put(&r.account, &r.device, d);
            }
        }

        self.maybe_compact_store(&mut journal);
        Ok(at)
    }

    /// `unregister`: deletes a registration owned by `owner` and leaves a tombstone with `ts_ms`.
    pub(super) fn unregister(
        &self,
        account: &str,
        device: &str,
        owner: &[u8; 32],
        ts_ms: i64,
    ) -> Result<(), RegistryError> {
        let now = self.now();
        let k = Key::new(account, device);
        let mut journal = lock(&self.journal);
        {
            let mut st = self.state();
            if st.closed {
                return Err(RegistryError::Closed);
            }
            let Some(d) = st.device(account, device) else {
                return Err(RegistryError::NotFound);
            };
            if d.owner != *owner {
                return Err(RegistryError::Hijack);
            }
            if ts_ms <= d.last_ts {
                return Err(RegistryError::Stale);
            }
            let max = self.cfg.max_devices;
            if !st.tomb_room(&k, now, max) {
                return Err(RegistryError::Full);
            }
        }

        let until = now + dur_ns(PUSH_TOMBSTONE_TTL);
        self.append_journal(
            &mut journal,
            &JournalEntry::del(account, device, ts_ms, unix_ms(until)),
        )
        .map_err(|_| RegistryError::Store)?;

        {
            let mut st = self.state();
            st.remove(account, device);
            st.tombs.insert(
                k,
                Tomb {
                    last_ts: ts_ms,
                    until,
                },
            );
        }

        self.maybe_compact_store(&mut journal);
        Ok(())
    }

    /// `prune`: removes the registration when the gateway reported its token dead and it still holds that token.
    /// A pruned device leaves a tombstone with its last timestamp, durably, so its older registers stay refused.
    /// Without room for one, or if the journal write fails, the device is kept (its next delivery fails again) rather
    /// than forgetting the timestamp.
    pub(super) fn prune(&self, account: &str, device: &str, token: &str) {
        let mut journal = lock(&self.journal);
        let now = self.now();
        let until = now + dur_ns(PUSH_TOMBSTONE_TTL);
        let k = Key::new(account, device);
        let last_ts = {
            let mut st = self.state();
            if st.closed {
                return;
            }
            let last_ts = match st.device(account, device) {
                Some(d) if d.token == token => d.last_ts,
                _ => return,
            };
            let max = self.cfg.max_devices;
            if !st.tomb_room(&k, now, max) {
                drop(st);
                bump(&self.counters.failed);
                return;
            }
            last_ts
        };

        if self
            .append_journal(
                &mut journal,
                &JournalEntry::del(account, device, last_ts, unix_ms(until)),
            )
            .is_err()
        {
            bump(&self.counters.failed);
            return;
        }

        {
            let mut st = self.state();
            st.remove(account, device);
            st.tombs.insert(k, Tomb { last_ts, until });
        }
        bump(&self.counters.pruned);
        self.maybe_compact_store(&mut journal);
    }

    /// `allowSource`: rate-limits register and unregister requests per source address (1/s, burst 20).
    pub(super) fn allow_source(&self, src: &str) -> bool {
        let now = self.now();
        let mut s = lock(&self.sources);
        take_keyed(
            &mut s.register,
            src.to_string(),
            now,
            1.0,
            20.0,
            MAX_PUSH_SRC_BUCKETS,
        )
    }

    /// `allowNotifySource`: rate-limits pre-auth notify requests per source address.
    pub(super) fn allow_notify_source(&self, src: &str) -> bool {
        let now = self.now();
        let (rate, burst) = (self.cfg.notify_source_rate, self.cfg.notify_source_burst);
        let mut s = lock(&self.sources);
        take_keyed(
            &mut s.notify,
            src.to_string(),
            now,
            rate,
            burst,
            MAX_PUSH_SRC_BUCKETS,
        )
    }
}
