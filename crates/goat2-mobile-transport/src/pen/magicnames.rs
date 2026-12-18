//! MagicDNS names as direct candidates (ported from the Go phone client's `magicnames.go`, deleted in mobile Pen L3-B).
//!
//! A person may give a paired machine a route by its tailnet name (`studio.tail1234.ts.net:47021`). Names never reach
//! the race or the system resolver: this cache resolves them through Tailscale's resolver only
//! ([crate::pen::client::resolve_magicdns_quad100]: 100.100.100.100, every answer a tailnet address, one address outside
//! the tailnet refuses the whole answer) and hands the checked IP literals to the dial as ordinary direct candidates, so a
//! dial is still one race with one winner. A dial never waits for a lookup unless its node has nothing else to dial.
//!
//! The process has one cache ([magic_names]); [crate::pen::pathrace::forget_paths] clears it after a network path change,
//! and a lookup that started before the clear stores nothing (its answer may belong to the old path).

use crate::svc::BoxFuture;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// How many MagicDNS names one dial keeps (the phone's form allows two; Go `maxNodeNames`).
pub const MAX_NODE_NAMES: usize = 2;
/// How long a resolved name's literals are used before they are asked for again.
pub const MAGIC_NAME_TTL: Duration = Duration::from_secs(5 * 60);
/// Bound of one lookup (both families).
pub const MAGIC_NAME_LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);
/// Names the cache holds at most, however many the phone has seen.
pub const MAX_MAGIC_NAMES: usize = 64;

/// Resolves one name to its checked tailnet literals (None: no usable answer).
pub type MagicLookup = Arc<dyn Fn(String) -> BoxFuture<'static, Option<Vec<IpAddr>>> + Send + Sync>;
/// The cache's monotonic clock.
pub type MagicClock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct Entry {
    addrs: Vec<IpAddr>,
    at: Instant,
}

struct Inflight {
    token: u64,
    done: watch::Receiver<bool>,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    inflight: HashMap<String, Inflight>,
    /// Changes on [MagicNameCache::clear], so a lookup started before it fills nothing.
    generation: u64,
    next_token: u64,
}

/// The resolved literals of MagicDNS names, with one lookup per name in flight.
pub struct MagicNameCache {
    state: Arc<Mutex<State>>,
    lookup: MagicLookup,
    now: MagicClock,
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The process cache, resolving through Quad100.
pub fn magic_names() -> &'static MagicNameCache {
    static CACHE: OnceLock<MagicNameCache> = OnceLock::new();
    CACHE.get_or_init(|| {
        MagicNameCache::new(
            Arc::new(|host: String| -> BoxFuture<'static, Option<Vec<IpAddr>>> {
                Box::pin(async move {
                    crate::pen::client::resolve_magicdns_quad100(
                        &host,
                        crate::pen::pathrace::MAGICDNS_QUAD100_ADDR,
                        MAGIC_NAME_LOOKUP_TIMEOUT,
                    )
                    .await
                })
            }),
            Arc::new(Instant::now),
        )
    })
}

/// Removes a lookup's in-flight entry however its task ends (also when the task is dropped with its runtime), so a later
/// dial can start a new lookup.
struct InflightGuard {
    state: Arc<Mutex<State>>,
    name: String,
    token: u64,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        let mut st = lock(&self.state);
        if st
            .inflight
            .get(&self.name)
            .is_some_and(|f| f.token == self.token)
        {
            st.inflight.remove(&self.name);
        }
    }
}

impl MagicNameCache {
    pub fn new(lookup: MagicLookup, now: MagicClock) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            lookup,
            now,
        }
    }

    /// Forgets every resolved name and every lookup in flight (a lookup still running stores nothing).
    pub fn clear(&self) {
        let mut st = lock(&self.state);
        st.entries.clear();
        st.inflight.clear();
        st.generation = st.generation.wrapping_add(1);
    }

    /// Whether `name` has unexpired literals.
    pub fn fresh(&self, name: &str) -> bool {
        self.cached(name).is_some()
    }

    /// Names with an entry (expired ones included).
    pub fn len(&self) -> usize {
        lock(&self.state).entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn cached(&self, name: &str) -> Option<Vec<IpAddr>> {
        let st = lock(&self.state);
        let e = st.entries.get(name)?;
        ((self.now)().saturating_duration_since(e.at) < MAGIC_NAME_TTL).then(|| e.addrs.clone())
    }

    /// Starts one lookup of `name` on the current runtime (none when one runs) and returns a receiver that turns true,
    /// or closes, when it ends. Outside a runtime nothing starts and the receiver is already closed.
    fn refresh(&self, name: &str) -> watch::Receiver<bool> {
        let mut st = lock(&self.state);
        if let Some(f) = st.inflight.get(name) {
            return f.done.clone();
        }
        let (tx, rx) = watch::channel(false);
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return rx;
        };
        let token = st.next_token;
        st.next_token = st.next_token.wrapping_add(1);
        st.inflight.insert(
            name.to_owned(),
            Inflight {
                token,
                done: rx.clone(),
            },
        );
        let generation = st.generation;
        drop(st);
        let guard = InflightGuard {
            state: Arc::clone(&self.state),
            name: name.to_owned(),
            token,
        };
        let lookup = Arc::clone(&self.lookup);
        let now = Arc::clone(&self.now);
        let name = name.to_owned();
        rt.spawn(async move {
            let addrs = tokio::time::timeout(MAGIC_NAME_LOOKUP_TIMEOUT, lookup(name.clone()))
                .await
                .ok()
                .flatten()
                .filter(|a| !a.is_empty());
            {
                let mut st = lock(&guard.state);
                if let Some(addrs) = addrs
                    && st.generation == generation
                {
                    if !st.entries.contains_key(&name) && st.entries.len() >= MAX_MAGIC_NAMES {
                        // Full: the oldest answer makes room.
                        if let Some(oldest) = st
                            .entries
                            .iter()
                            .min_by_key(|(_, e)| e.at)
                            .map(|(k, _)| k.clone())
                        {
                            st.entries.remove(&oldest);
                        }
                    }
                    st.entries.insert(name, Entry { addrs, at: now() });
                }
            }
            drop(guard);
            let _ = tx.send(true);
        });
        rx
    }

    /// The direct candidates of `names` (`(host, port)`): cached literals at once; a missing or stale name is looked up in
    /// the background and waited for (bounded by its lookup) only when `wait` is set.
    pub async fn candidates(&self, names: &[(String, u16)], wait: bool) -> Vec<SocketAddr> {
        let mut out = Vec::new();
        for (name, port) in names {
            let addrs = match self.cached(name) {
                Some(a) => a,
                None => {
                    let mut done = self.refresh(name);
                    if !wait {
                        continue;
                    }
                    let _ = done.wait_for(|d| *d).await;
                    match self.cached(name) {
                        Some(a) => a,
                        None => continue,
                    }
                }
            };
            out.extend(addrs.into_iter().map(|ip| SocketAddr::new(ip, *port)));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    struct World {
        cache: MagicNameCache,
        lookups: Arc<AtomicUsize>,
        gate: Arc<Notify>,
        now: Arc<Mutex<Instant>>,
    }

    /// A cache whose lookups answer 100.64.0.<n> for every name, after `gate` is notified when `gated`.
    fn world(gated: bool) -> World {
        let lookups = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Notify::new());
        let now = Arc::new(Mutex::new(Instant::now()));
        let (l, g, n) = (Arc::clone(&lookups), Arc::clone(&gate), Arc::clone(&now));
        let cache = MagicNameCache::new(
            Arc::new(move |_name| {
                let n = l.fetch_add(1, Ordering::SeqCst) + 1;
                let g = Arc::clone(&g);
                Box::pin(async move {
                    if gated {
                        g.notified().await;
                    }
                    Some(vec![IpAddr::V4(Ipv4Addr::new(100, 64, 0, n as u8))])
                })
            }),
            Arc::new(move || *n.lock().unwrap()),
        );
        World {
            cache,
            lookups,
            gate,
            now,
        }
    }

    fn name(n: &str) -> Vec<(String, u16)> {
        vec![(format!("{n}.tail1.ts.net"), 47021)]
    }

    #[tokio::test]
    async fn a_dial_with_other_paths_never_waits_and_the_next_one_uses_the_answer() {
        let w = world(false);
        assert!(w.cache.candidates(&name("a"), false).await.is_empty());
        // The background lookup ends; the next dial takes its literal at once.
        let mut done = w.cache.refresh("a.tail1.ts.net");
        let _ = done.wait_for(|d| *d).await;
        let got = w.cache.candidates(&name("a"), false).await;
        assert_eq!(got, vec!["100.64.0.1:47021".parse().unwrap()]);
        assert_eq!(w.lookups.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_dial_with_nothing_else_waits_for_the_lookup() {
        let w = world(false);
        let got = w.cache.candidates(&name("a"), true).await;
        assert_eq!(got, vec!["100.64.0.1:47021".parse().unwrap()]);
    }

    #[tokio::test]
    async fn one_lookup_per_name_is_in_flight() {
        let w = world(true);
        let a = w.cache.refresh("a.tail1.ts.net");
        let b = w.cache.refresh("a.tail1.ts.net");
        assert!(a.same_channel(&b));
        tokio::task::yield_now().await;
        assert_eq!(w.lookups.load(Ordering::SeqCst), 1);
        w.gate.notify_waiters();
    }

    #[tokio::test]
    async fn answers_expire_after_the_ttl() {
        let w = world(false);
        w.cache.candidates(&name("a"), true).await;
        assert!(w.cache.fresh("a.tail1.ts.net"));
        *w.now.lock().unwrap() += MAGIC_NAME_TTL;
        assert!(!w.cache.fresh("a.tail1.ts.net"));
        // A stale name is looked up again.
        let got = w.cache.candidates(&name("a"), true).await;
        assert_eq!(got, vec!["100.64.0.2:47021".parse().unwrap()]);
    }

    #[tokio::test]
    async fn a_lookup_that_started_before_a_clear_stores_nothing() {
        let w = world(true);
        let mut done = w.cache.refresh("a.tail1.ts.net");
        // Let the lookup task reach its gate before the path changes.
        while w.lookups.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        w.cache.clear();
        w.gate.notify_waiters();
        let _ = done.wait_for(|d| *d).await;
        assert!(
            !w.cache.fresh("a.tail1.ts.net"),
            "an answer from the old path"
        );
        // The clear also forgot the lookup in flight: a dial after it starts its own.
        let _ = w.cache.refresh("a.tail1.ts.net");
        assert_eq!(lock(&w.cache.state).inflight.len(), 1);
    }

    #[tokio::test]
    async fn the_cache_holds_at_most_64_names() {
        let w = world(false);
        for i in 0..(MAX_MAGIC_NAMES + 3) {
            *w.now.lock().unwrap() += Duration::from_millis(1);
            w.cache.candidates(&name(&format!("n{i}")), true).await;
        }
        assert_eq!(w.cache.len(), MAX_MAGIC_NAMES);
        assert!(
            !w.cache.fresh("n0.tail1.ts.net"),
            "the oldest answers made room"
        );
        assert!(
            w.cache
                .fresh(&format!("n{}.tail1.ts.net", MAX_MAGIC_NAMES + 2))
        );
    }

    #[test]
    fn a_lookup_dropped_with_its_runtime_frees_its_slot() {
        let w = world(true);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut done = rt.block_on(async { w.cache.refresh("a.tail1.ts.net") });
        assert_eq!(lock(&w.cache.state).inflight.len(), 1);
        drop(rt);
        assert!(lock(&w.cache.state).inflight.is_empty());
        // The waiter sees the end, not a hang.
        let rt2 = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(rt2.block_on(done.wait_for(|d| *d)).is_err());
    }
}
