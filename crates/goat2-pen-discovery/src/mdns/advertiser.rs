//! The advertiser (`pen/internal/mdns/discovery.go:800-1340`): announces the local record, answers matching queries
//! (multicast announcement, or an RFC 6762 §6.7 legacy unicast reply to an ephemeral-port querier), honours known
//! answer suppression, rate-limits per source and for multicast, re-announces at TTL/2, and says goodbye on stop.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::Error;
use super::record::Record;
use super::source::{
    PacketSource, Prefix, is_unicast_query_source, is_valid_on_link_source, source_rate_key,
};
use super::transport::{RECV_ERROR_BACKOFF, Transport, until_true};
use super::wire::{
    DEFAULT_TTL, MAX_QUESTIONS_PER_PACKET, Message, Question, SERVICE_TYPE, TYPE_PTR, TYPE_SRV,
    TYPE_TXT, build_announcement, build_goodbye, build_legacy_unicast_reply, decode_message,
    full_instance_name, normalize_name,
};
use crate::directaddrs::go_to_lower;

/// The most sources the per-source limiter tracks; the least recently seen one is dropped beyond it.
pub const RATE_LIMIT_MAX_SOURCES: usize = 256;
/// Token-bucket burst per source (and for multicast replies).
pub const RATE_LIMIT_BURST: f64 = 4.0;
/// Token-bucket refill per second.
pub const RATE_LIMIT_REFILL_PER_SEC: f64 = 2.0;

/// A clock override (tests).
pub type NowFn = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Advertiser settings (the public fields of Go's `Advertiser`).
#[derive(Clone, Default)]
pub struct AdvertiserOptions {
    /// The DNS-SD service; blank is `SERVICE_TYPE`.
    pub service_type: String,
    /// The re-announce interval; zero is TTL/2 (at least one second).
    pub reannounce_interval: Duration,
    /// When non-empty, replaces the host's interface prefixes for on-link source checks (tests).
    pub local_prefixes: Vec<Prefix>,
    /// Replaces `Instant::now` for rate limiting (tests).
    pub now: Option<NowFn>,
}

impl std::fmt::Debug for AdvertiserOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdvertiserOptions")
            .field("service_type", &self.service_type)
            .field("reannounce_interval", &self.reannounce_interval)
            .field("local_prefixes", &self.local_prefixes)
            .field("now", &self.now.is_some())
            .finish()
    }
}

#[derive(Debug, Default, Clone)]
struct TokenBucket {
    tokens: f64,
    last_tick: Option<Instant>,
    last_seen: Option<Instant>,
}

impl TokenBucket {
    fn allow(&mut self, now: Instant) -> bool {
        match self.last_tick {
            None => {
                self.tokens = RATE_LIMIT_BURST;
                self.last_tick = Some(now);
            }
            Some(last) if now > last => {
                let elapsed = (now - last).as_secs_f64();
                self.tokens =
                    (self.tokens + elapsed * RATE_LIMIT_REFILL_PER_SEC).min(RATE_LIMIT_BURST);
                self.last_tick = Some(now);
            }
            Some(_) => {}
        }
        self.last_seen = Some(now);
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

/// The per-serve-loop state: the source and multicast rate limiters (`discovery.go:860`).
#[derive(Debug, Default)]
pub(crate) struct ServeState {
    buckets: HashMap<String, TokenBucket>,
    mcast: TokenBucket,
}

impl ServeState {
    fn allow_source(&mut self, key: &str, now: Instant) -> bool {
        if let Some(b) = self.buckets.get_mut(key) {
            return b.allow(now);
        }
        if self.buckets.len() >= RATE_LIMIT_MAX_SOURCES
            && let Some(oldest) = self
                .buckets
                .iter()
                .min_by_key(|(_, b)| b.last_seen)
                .map(|(k, _)| k.clone())
        {
            self.buckets.remove(&oldest);
        }
        self.buckets.entry(key.to_owned()).or_default().allow(now)
    }
}

/// Clears the running mark unless disarmed, so a start that fails or is cancelled mid-announcement leaves the
/// advertiser stopped.
struct StartGuard<'a, T: Transport> {
    adv: &'a Advertiser<T>,
    armed: bool,
}

impl<T: Transport> Drop for StartGuard<'_, T> {
    fn drop(&mut self) {
        if self.armed {
            *self.adv.running() = None;
        }
    }
}

/// The serve loop of `Advertiser::start`: queries, re-announces at the interval, and an end on `stop`, on the
/// transport closing or once no handle is left.
async fn serve<T: Transport>(weak: Weak<Inner<T>>, mut stop: watch::Receiver<bool>) {
    let upgrade = |w: &Weak<Inner<T>>| w.upgrade().map(|inner| Advertiser { inner });
    let Some(adv) = upgrade(&weak) else {
        return;
    };
    let transport = Arc::clone(&adv.inner.transport);
    let interval = adv.reannounce_interval();
    drop(adv);
    let mut state = ServeState::default();
    let mut next = Instant::now() + interval;
    let mut buf = vec![0u8; 4096];
    loop {
        tokio::select! {
            _ = until_true(&mut stop) => return,
            _ = tokio::time::sleep_until(next) => {
                let Some(adv) = upgrade(&weak) else { return };
                let _ = adv.announce().await;
                next = Instant::now() + interval;
            }
            r = transport.recv_from(&mut buf) => match r {
                Ok((n, src)) => {
                    let Some(adv) = upgrade(&weak) else { return };
                    let pkt = buf[..n].to_vec();
                    adv.handle_query(&pkt, &src, &mut state).await;
                }
                Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => return,
                Err(_) => tokio::time::sleep(RECV_ERROR_BACKOFF).await,
            },
        }
    }
}

struct Running {
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

struct Inner<T> {
    transport: Arc<T>,
    opts: AdvertiserOptions,
    record: Mutex<Record>,
    running: Mutex<Option<Running>>,
}

/// Announces a local Pen 2 node record and answers matching mDNS queries.
pub struct Advertiser<T: Transport> {
    inner: Arc<Inner<T>>,
}

impl<T: Transport> Clone for Advertiser<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T: Transport> std::fmt::Debug for Advertiser<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Advertiser")
            .field("record", &self.current())
            .field("opts", &self.inner.opts)
            .finish()
    }
}

/// Whether the querier already holds every record it asks about with at least half its TTL left (RFC 6762 §7.1,
/// `discovery.go:1009`).
fn known_answer_suppressed(
    rec: &Record,
    msg: &Message,
    matched: &[Question],
    want_svc: &str,
    full: &str,
) -> bool {
    if msg.answers.is_empty() || matched.is_empty() {
        return false;
    }
    let eff_ttl = if rec.ttl == 0 { DEFAULT_TTL } else { rec.ttl };
    let min_known = eff_ttl / 2;
    let (mut want_ptr, mut want_srv, mut want_txt) = (false, false, false);
    for q in matched {
        if q.qtype == TYPE_PTR && q.name == want_svc {
            want_ptr = true;
        } else if q.name == full && q.qtype == TYPE_SRV {
            want_srv = true;
        } else if q.name == full && q.qtype == TYPE_TXT {
            want_txt = true;
        } else if q.name == full {
            want_srv = true;
            want_txt = true;
        }
    }
    if !want_ptr && !want_srv && !want_txt {
        return false;
    }
    let (mut known_ptr, mut known_srv, mut known_txt) = (false, false, false);
    for rr in &msg.answers {
        if rr.ttl < min_known {
            continue;
        }
        let name = normalize_name(&rr.name);
        match rr.rtype {
            TYPE_PTR if name == want_svc && normalize_name(&rr.target) == full => known_ptr = true,
            TYPE_SRV
                if name == full
                    && rr
                        .srv
                        .as_ref()
                        .is_none_or(|s| s.port == 0 || s.port == rec.port) =>
            {
                known_srv = true;
            }
            TYPE_TXT if name == full => known_txt = true,
            _ => {}
        }
    }
    (known_ptr || !want_ptr) && (known_srv || !want_srv) && (known_txt || !want_txt)
}

impl<T: Transport> Advertiser<T> {
    /// Checks rec (a non-blank instance) and builds an advertiser on transport.
    pub fn new(rec: Record, transport: Arc<T>, opts: AdvertiserOptions) -> Result<Self, Error> {
        if rec.instance.trim().is_empty() {
            return Err(Error::EmptyInstance);
        }
        Ok(Self {
            inner: Arc::new(Inner {
                transport,
                opts,
                record: Mutex::new(rec),
                running: Mutex::new(None),
            }),
        })
    }

    fn service(&self) -> &str {
        if self.inner.opts.service_type.trim().is_empty() {
            SERVICE_TYPE
        } else {
            &self.inner.opts.service_type
        }
    }

    fn now(&self) -> Instant {
        self.inner
            .opts
            .now
            .as_ref()
            .map_or_else(Instant::now, |f| f())
    }

    fn running(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.inner.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A copy of the record served.
    pub fn current(&self) -> Record {
        self.inner
            .record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replaces the record. When running and the mesh or instance changed, a goodbye for the old record goes out
    /// before the new record is announced (`discovery.go:1088`).
    pub async fn set_record(&self, rec: Record) -> Result<(), Error> {
        if rec.instance.trim().is_empty() {
            return Err(Error::EmptyInstance);
        }
        let old = std::mem::replace(
            &mut *self.inner.record.lock().unwrap_or_else(|e| e.into_inner()),
            rec.clone(),
        );
        if self.running().is_none() {
            return Ok(());
        }
        if !old.instance.trim().is_empty()
            && (old.mesh_id != rec.mesh_id
                || go_to_lower(&old.instance) != go_to_lower(&rec.instance))
        {
            let _ = self.goodbye_record(&old).await;
        }
        self.announce_record(&rec, None).await
    }

    async fn announce_record(&self, rec: &Record, dst: Option<&PacketSource>) -> Result<(), Error> {
        // A record without an address is never sent: the node is not on a network it may advertise on.
        if rec.addresses.is_empty() {
            return Ok(());
        }
        let ttl = if rec.ttl == 0 { DEFAULT_TTL } else { rec.ttl };
        let pkt = build_announcement(rec, self.service(), ttl)?;
        self.inner.transport.send_to(&pkt, dst).await?;
        Ok(())
    }

    /// Multicasts one announcement of the record.
    pub async fn announce(&self) -> Result<(), Error> {
        self.announce_record(&self.current(), None).await
    }

    async fn goodbye_record(&self, rec: &Record) -> Result<(), Error> {
        // Never announced, so there is nothing to withdraw.
        if rec.addresses.is_empty() {
            return Ok(());
        }
        let pkt = build_goodbye(rec, self.service())?;
        self.inner.transport.send_to(&pkt, None).await?;
        Ok(())
    }

    /// Multicasts a TTL 0 goodbye for the record.
    pub async fn goodbye(&self) -> Result<(), Error> {
        self.goodbye_record(&self.current()).await
    }

    async fn reply_legacy_unicast(
        &self,
        dst: &PacketSource,
        id: u16,
        questions: &[Question],
    ) -> Result<(), Error> {
        let rec = self.current();
        if rec.addresses.is_empty() {
            return Ok(());
        }
        let ttl = if rec.ttl == 0 { DEFAULT_TTL } else { rec.ttl };
        let pkt = build_legacy_unicast_reply(id, questions, &rec, self.service(), ttl)?;
        self.inner.transport.send_to(&pkt, Some(dst)).await?;
        Ok(())
    }

    /// The re-announce interval: the configured one, else TTL/2 with a one-second floor.
    pub fn reannounce_interval(&self) -> Duration {
        if !self.inner.opts.reannounce_interval.is_zero() {
            return self.inner.opts.reannounce_interval;
        }
        let ttl = self.current().ttl;
        let ttl = if ttl == 0 { DEFAULT_TTL } else { ttl };
        (Duration::from_secs(u64::from(ttl)) / 2).max(Duration::from_secs(1))
    }

    /// Handles one received packet as the serve loop does: a query from a valid on-link source that asks for this
    /// record gets a legacy unicast reply or, unless known-answer suppressed, a multicast announcement, within the
    /// rate limits (`discovery.go:1259`). Responses and anything else are ignored.
    pub(crate) async fn handle_query(
        &self,
        pkt: &[u8],
        src: &PacketSource,
        state: &mut ServeState,
    ) {
        let Ok(msg) = decode_message(pkt) else {
            return;
        };
        if msg.is_response() || !is_valid_on_link_source(src, &self.inner.opts.local_prefixes) {
            return;
        }
        let rec = self.current();
        let want_svc = normalize_name(self.service());
        let full = full_instance_name(&rec.instance, &want_svc);
        let mut seen = HashSet::new();
        let mut matched = Vec::new();
        for q in msg.questions.iter().take(MAX_QUESTIONS_PER_PACKET) {
            let name = normalize_name(&q.name);
            if (q.qtype == TYPE_PTR && name == want_svc) || name == full {
                let class = q.class & 0x7FFF;
                if seen.insert((name.clone(), q.qtype, class)) {
                    matched.push(Question {
                        name,
                        qtype: q.qtype,
                        class,
                    });
                }
            }
        }
        if matched.is_empty() {
            return;
        }
        let unicast = is_unicast_query_source(src);
        if !unicast && known_answer_suppressed(&rec, &msg, &matched, &want_svc, &full) {
            return;
        }
        let now = self.now();
        if !state.allow_source(&source_rate_key(src), now) {
            return;
        }
        if unicast {
            let _ = self
                .reply_legacy_unicast(src, msg.header.id, &matched)
                .await;
        } else if state.mcast.allow(now) {
            let _ = self.announce().await;
        }
    }

    fn mark_running(
        &self,
        task: Option<JoinHandle<()>>,
        stop: watch::Sender<bool>,
    ) -> Result<(), Error> {
        let mut g = self.running();
        if g.is_some() {
            return Err(Error::AlreadyStarted);
        }
        *g = Some(Running { stop, task });
        Ok(())
    }

    /// Sends the first announcement and answers queries until `stop` (`discovery.go:1220`). A failed or cancelled
    /// first announcement leaves the advertiser stopped. The loop holds the advertiser only weakly, so dropping every
    /// handle (which drops the stop sender) ends it too.
    pub async fn start(&self) -> Result<(), Error> {
        let (stop, stop_rx) = watch::channel(false);
        self.mark_running(None, stop)?;
        let mut guard = StartGuard {
            adv: self,
            armed: true,
        };
        self.announce().await?;
        guard.armed = false;
        let task = tokio::spawn(serve(Arc::downgrade(&self.inner), stop_rx));
        if let Some(r) = self.running().as_mut() {
            r.task = Some(task);
        }
        Ok(())
    }

    /// Marks the advertiser running and sends the first announcement, for a caller that reads the socket itself and
    /// passes queries to `handle_query` (the shared-socket runtime).
    pub(crate) async fn start_external(&self) -> Result<(), Error> {
        let (stop, _) = watch::channel(false);
        self.mark_running(None, stop)?;
        let mut guard = StartGuard {
            adv: self,
            armed: true,
        };
        self.announce().await?;
        guard.armed = false;
        Ok(())
    }

    /// Stops answering and multicasts a goodbye (`discovery.go:1340`).
    pub async fn stop(&self) -> Result<(), Error> {
        let running = self.running().take();
        if let Some(r) = running {
            r.stop.send_replace(true);
            if let Some(task) = r.task {
                let _ = task.await;
            }
        }
        self.goodbye().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limits_per_source_and_for_multicast() {
        let t0 = Instant::now();
        let mut st = ServeState::default();
        // A burst of 4 per source, then nothing until 2 tokens a second refill it.
        assert_eq!(
            (0..5)
                .map(|_| st.allow_source("10.0.0.1", t0))
                .collect::<Vec<_>>(),
            [true, true, true, true, false]
        );
        assert!(
            st.allow_source("10.0.0.2", t0),
            "another source has its own bucket"
        );
        assert!(!st.allow_source("10.0.0.1", t0 + Duration::from_millis(499)));
        assert!(st.allow_source("10.0.0.1", t0 + Duration::from_millis(500)));
        assert!(!st.allow_source("10.0.0.1", t0 + Duration::from_millis(500)));
        // A clock that goes back refills nothing.
        assert!(!st.allow_source("10.0.0.1", t0));
        // The multicast bucket has the same shape.
        assert_eq!(
            (0..5).map(|_| st.mcast.allow(t0)).collect::<Vec<_>>(),
            [true, true, true, true, false]
        );
    }

    #[test]
    fn the_least_recently_seen_source_leaves_a_full_table() {
        let t0 = Instant::now();
        let mut st = ServeState::default();
        for i in 0..RATE_LIMIT_MAX_SOURCES {
            for _ in 0..4 {
                st.allow_source(&format!("s{i}"), t0 + Duration::from_millis(i as u64));
            }
        }
        assert_eq!(st.buckets.len(), RATE_LIMIT_MAX_SOURCES);
        // s1 was last seen at t0 + 1 ms, so this is exactly one second later for it.
        let late = t0 + Duration::from_millis(1001);
        assert!(st.allow_source("new", late));
        assert_eq!(st.buckets.len(), RATE_LIMIT_MAX_SOURCES);
        assert!(
            !st.buckets.contains_key("s0"),
            "the oldest source was dropped"
        );
        // s1 kept its empty bucket: one second refilled 2 tokens, so 2 more then a refusal.
        assert_eq!(
            (0..3)
                .map(|_| st.allow_source("s1", late))
                .collect::<Vec<_>>(),
            [true, true, false]
        );
    }

    #[test]
    fn reannounce_interval_is_half_the_ttl_with_a_floor() {
        let adv = |ttl: u32, every: Duration| {
            let rec = Record {
                instance: "a".into(),
                ttl,
                ..Default::default()
            };
            let opts = AdvertiserOptions {
                reannounce_interval: every,
                ..Default::default()
            };
            Advertiser::new(
                rec,
                Arc::new(super::super::MemoryBus::new().join("a")),
                opts,
            )
            .unwrap()
        };
        assert_eq!(
            adv(0, Duration::ZERO).reannounce_interval(),
            Duration::from_secs(60)
        );
        assert_eq!(
            adv(120, Duration::ZERO).reannounce_interval(),
            Duration::from_secs(60)
        );
        assert_eq!(
            adv(1, Duration::ZERO).reannounce_interval(),
            Duration::from_secs(1)
        );
        assert_eq!(
            adv(3, Duration::ZERO).reannounce_interval(),
            Duration::from_millis(1500)
        );
        assert_eq!(
            adv(120, Duration::from_secs(7)).reannounce_interval(),
            Duration::from_secs(7)
        );
    }
}
