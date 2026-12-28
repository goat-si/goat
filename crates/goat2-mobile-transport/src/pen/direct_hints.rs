//! Process-local owner of the mobile Pen v1 direct-address file. The handoff
//! protocol was shared with the Go cache (direct_addrs_share.go, deleted in mobile Pen L3-B). Only the writer
//! and explicit cleanup operations ever wait on the file mutex.

use super::dial_policy::DialPolicy;
use super::identity::{encode_b64url, valid_node_id};
use super::standby_backoff::{STANDBY_OFFLINE_FILE, StandbyFile};
use super::wire::{ChannelTag, allowed_relays, is_allowed_qr_direct_ip};
use base64::{
    Engine, alphabet,
    engine::{GeneralPurpose, general_purpose::NO_PAD},
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

pub const MAX_NODES: usize = 256;
/// Keep every file readable without eviction by the 32-node Go rollback cache.
pub const PERSIST_MAX_NODES: usize = 32;
pub const TTL: Duration = Duration::from_secs(7 * 24 * 3600);
pub const REFRESH_GAP: Duration = Duration::from_secs(30);
pub const REFRESH_AGE: Duration = Duration::from_secs(24 * 3600);
pub const ASK_HOLD: Duration = Duration::from_secs(15);
pub const LOAD_WAIT: Duration = Duration::from_millis(300);
pub const MAX_CANDIDATES: usize = 16;
pub const EMPTY_BACKOFF_START: Duration = Duration::from_secs(600);
pub const EMPTY_BACKOFF_MAX: Duration = Duration::from_secs(24 * 3600);
pub const WRITE_DEBOUNCE: Duration = Duration::from_secs(1);
const BARRIER_WAIT: Duration = Duration::from_secs(5);
const MAX_TRACKED: usize = 4 * MAX_NODES;
static NEXT_INC: AtomicU64 = AtomicU64::new(1);

fn ms(d: Duration) -> i64 {
    d.as_millis() as i64
}
/// Wall-clock Unix milliseconds, used only when the configured clock itself panicked during the load.
fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
// strconv.ParseUint (incarnation and reservation sequence) rejects signs.
fn unsigned(part: &str) -> Option<u64> {
    if part.starts_with('+') {
        return None;
    }
    part.parse().ok()
}

fn fresh(at: i64, now: i64) -> bool {
    at != 0 && now.saturating_sub(at) < ms(TTL) && at <= now.saturating_add(60_000)
}

// Go's RawURLEncoding tolerates trailing bits and ignores CR/LF. Normalize
// keys at the handoff, leaving the wire protocol's strict decoder alone.
fn canonical_key(key: &str) -> Option<String> {
    const B64: GeneralPurpose = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        NO_PAD.with_decode_allow_trailing_bits(true),
    );
    let key = key.replace(['\r', '\n'], "");
    if key.len() != 43 {
        return None;
    }
    let bytes = B64.decode(key).ok()?;
    (bytes.len() == 32).then(|| encode_b64url(&bytes))
}

/// Go parseDirectCandidate: literal endpoints only. Parsing the authority
/// directly avoids URL host rewriting (octal IPv4, DNS, default ports).
pub fn canonical_direct_candidate(raw: &str, allow_loopback: bool) -> Option<String> {
    let (scheme, authority) = match raw.split_once("://") {
        Some((s, host)) => {
            let scheme = if s.eq_ignore_ascii_case("ws") {
                "ws"
            } else if s.eq_ignore_ascii_case("wss") {
                "wss"
            } else {
                return None;
            };
            // url.Parse allows an empty fragment or query.
            let host = host.strip_suffix('#').unwrap_or(host);
            (scheme, host.strip_suffix('?').unwrap_or(host))
        }
        None => ("ws", raw),
    };
    let (host, port) = authority.rsplit_once(':')?;
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<u16>().ok()?;
    let ip = if let Some(host) = host.strip_prefix('[') {
        IpAddr::V6(host.strip_suffix(']')?.parse().ok()?).to_canonical()
    } else {
        IpAddr::V4(host.parse().ok()?)
    };
    if port == 0 || !(is_allowed_qr_direct_ip(ip) || allow_loopback && ip.is_loopback()) {
        return None;
    }
    Some(format!("{scheme}://{}", SocketAddr::new(ip, port)))
}

fn lines(raw: &str) -> impl Iterator<Item = &str> {
    raw.split('\n').map(str::trim).filter(|s| !s.is_empty())
}
fn candidates(raw: &str, loopback: bool) -> Vec<String> {
    let mut seen = HashSet::new();
    lines(raw)
        .filter_map(|a| canonical_direct_candidate(a, loopback))
        .filter(|a| seen.insert(a.clone()))
        .take(MAX_CANDIDATES)
        .collect()
}

pub struct DirectHintStoreConfig {
    pub path: Option<PathBuf>,
    pub channel: ChannelTag,
    pub allow_loopback: bool,
    pub now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Entry {
    node: String,
    key: String,
    // Go writes a nil slice as null for a relay-only answer.
    addrs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    relays: Vec<String>,
    at: i64,
    #[serde(skip_serializing_if = "is_zero")]
    relays_at: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    phone: String,
    #[serde(skip)]
    dial_at: i64,
}
fn is_zero(n: &i64) -> bool {
    *n == 0
}
impl Entry {
    fn direct(&self) -> &[String] {
        self.addrs.as_deref().unwrap_or_default()
    }
    fn validate(&mut self, cfg: &DirectHintStoreConfig, now: i64) -> bool {
        self.relays = allowed_relays(cfg.channel, &self.relays);
        if !fresh(self.relays_at, now) {
            self.relays.clear();
            self.relays_at = 0;
        }
        if !self.phone.is_empty() && canonical_key(&self.phone).is_none() {
            self.phone.clear();
        }
        valid_node_id(&self.node)
            && fresh(self.at, now)
            && canonical_key(&self.key).is_some()
            && (!self.direct().is_empty() || !self.relays.is_empty())
            && self.direct().len() <= MAX_CANDIDATES
            && self
                .direct()
                .iter()
                .all(|a| canonical_direct_candidate(a, cfg.allow_loopback).as_ref() == Some(a))
    }
}
#[derive(Deserialize, Serialize)]
struct FileData {
    v: i64,
    nodes: Vec<Entry>,
}
impl FileData {
    fn load(path: &Path, cfg: &DirectHintStoreConfig) -> Vec<Entry> {
        let now = (cfg.now_ms)();
        let Some(mut file) = fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice::<Self>(&data).ok())
            .filter(|f| f.v == 1)
        else {
            return Vec::new();
        };
        file.nodes.retain_mut(|e| e.validate(cfg, now));
        file.nodes
    }
}

type Writer = dyn Fn(&Path, Option<&[u8]>) -> io::Result<()> + Send + Sync;
/// Replaces `path` whole and owner-only (0600 on Unix), or removes it without `data`.
pub(super) fn write_file(path: &Path, data: Option<&[u8]>) -> io::Result<()> {
    let Some(data) = data else {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    };
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| io::Error::other("cannot name direct hints file"))?;
    let tmp = path.with_file_name(format!(".direct-addrs-{}", encode_b64url(&random)));
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    let result = (|| {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

struct Hold {
    seq: u64,
    at: i64,
}
struct Cooldown {
    until: i64,
    delay: Duration,
}
#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    node_gen: HashMap<String, u64>,
    clear_gen: u64,
    inflight: HashMap<String, Hold>,
    last_ask: HashMap<String, i64>,
    ask_seq: u64,
    empty: HashMap<(String, String), Cooldown>,
    /// Network path changes seen ([DirectHintStore::note_network_changed]). Tokens carry `clear_gen + net_gen`, so a dial
    /// token from before a change reports nothing: a race on the old path never drops hints, starts a cooldown or
    /// completes a refresh on the new one.
    net_gen: u64,
    loading: bool,
    touched: HashSet<String>,
    cleared: bool,
    save_seq: u64,
    writer_running: bool,
    due: Option<Instant>,
    stopping: bool,
}

impl State {
    fn touch(&mut self, node: &str) {
        if self.loading {
            self.touched.insert(node.to_owned());
        }
    }
    fn merge(&mut self, entries: Vec<Entry>, now: i64) {
        if !self.cleared {
            for e in entries {
                if !self.touched.contains(&e.node) {
                    self.entries.insert(e.node.clone(), e);
                }
            }
        }
        self.evict(now);
        self.loading = false;
        self.touched.clear();
        self.cleared = false;
    }
    fn evict(&mut self, now: i64) -> bool {
        let mut changed = false;
        self.entries.retain(|_, e| {
            if !e.relays.is_empty() && now.saturating_sub(e.relays_at) >= ms(TTL) {
                e.relays.clear();
                e.relays_at = 0;
                changed = true;
            }
            let keep = now.saturating_sub(e.at) < ms(TTL)
                && (!e.direct().is_empty() || !e.relays.is_empty());
            changed |= !keep;
            keep
        });
        if self.entries.len() > MAX_NODES {
            let mut ages: Vec<_> = self
                .entries
                .values()
                .map(|e| (e.at, e.node.clone()))
                .collect();
            ages.sort_unstable();
            for (_, node) in ages.into_iter().take(self.entries.len() - MAX_NODES) {
                self.entries.remove(&node);
            }
            changed = true;
        }
        changed
    }
    // Equal-age eviction removes the lexicographically smallest node first,
    // just like Go. Wire order is always ascending node ID.
    fn file(&self) -> FileData {
        let mut nodes: Vec<_> = self.entries.values().collect();
        nodes.sort_unstable_by_key(|e| std::cmp::Reverse((e.at, &e.node)));
        nodes.truncate(PERSIST_MAX_NODES);
        nodes.sort_unstable_by_key(|e| &e.node);
        FileData {
            v: 1,
            nodes: nodes.into_iter().cloned().collect(),
        }
    }
    fn generation(&self, node: &str) -> u64 {
        self.node_gen.get(node).copied().unwrap_or_default()
    }
    /// The generation a dial token must carry: moved by a clear and by a network path change.
    fn fence_gen(&self) -> u64 {
        self.clear_gen.wrapping_add(self.net_gen)
    }
    fn issued(&self, inc: u64, token: &str, node: &str) -> Option<i64> {
        let mut parts = token.split('.');
        if parts.next()? != "v1"
            || unsigned(parts.next()?)? != inc
            || parts.next()?.parse::<u64>().ok()? != self.fence_gen()
            || parts.next()?.parse::<u64>().ok()? != self.generation(node)
        {
            return None;
        }
        let at = parts.next()?.parse::<i64>().ok()?;
        (at >= 0 && parts.next().is_none()).then_some(at)
    }
    fn forget(&mut self, node: &str, cutoff: Option<i64>) {
        if self.node_gen.len() >= MAX_TRACKED && !self.node_gen.contains_key(node) {
            self.clear_gen += 1;
            self.node_gen.clear();
        }
        *self.node_gen.entry(node.to_owned()).or_default() += 1;
        self.touch(node);
        self.empty.retain(|(n, _), _| n != node);
        if cutoff.is_none_or(|at| {
            self.entries
                .get(node)
                .is_some_and(|e| e.at <= at || e.dial_at != 0 && e.dial_at <= at)
        }) {
            self.entries.remove(node);
        }
    }
    fn clear(&mut self) {
        self.clear_gen += 1;
        self.node_gen.clear();
        self.entries.clear();
        self.empty.clear();
        self.cleared = self.loading;
    }
    fn reserve(&mut self, node: &str, now: i64) -> Option<u64> {
        if self
            .inflight
            .get(node)
            .is_some_and(|h| now.saturating_sub(h.at) < ms(ASK_HOLD))
            || self
                .last_ask
                .get(node)
                .is_some_and(|t| now.saturating_sub(*t) < ms(REFRESH_GAP))
        {
            return None;
        }
        if self.last_ask.len() >= MAX_TRACKED {
            self.last_ask
                .retain(|_, t| now.saturating_sub(*t) < ms(REFRESH_GAP));
            if self.last_ask.len() >= MAX_TRACKED
                && let Some((key, _)) = self.last_ask.iter().min_by_key(|(_, t)| **t)
            {
                self.last_ask.remove(&key.clone());
            }
        }
        if self.inflight.len() >= MAX_TRACKED {
            self.inflight
                .retain(|_, h| now.saturating_sub(h.at) < ms(ASK_HOLD));
        }
        self.ask_seq += 1;
        self.inflight.insert(
            node.into(),
            Hold {
                seq: self.ask_seq,
                at: now,
            },
        );
        self.last_ask.insert(node.into(), now);
        Some(self.ask_seq)
    }
    fn apply_answer(&mut self, mut e: Entry) -> bool {
        let pair = (e.node.clone(), e.key.clone());
        if e.direct().is_empty() {
            let delay = self.empty.get(&pair).map_or(EMPTY_BACKOFF_START, |c| {
                (c.delay * 2).min(EMPTY_BACKOFF_MAX)
            });
            if self.empty.len() >= MAX_TRACKED
                && !self.empty.contains_key(&pair)
                && let Some((key, _)) = self.empty.iter().min_by_key(|(_, c)| c.until)
            {
                self.empty.remove(&key.clone());
            }
            self.empty.insert(
                pair,
                Cooldown {
                    until: e.at.saturating_add(ms(delay)),
                    delay,
                },
            );
        } else {
            self.empty.remove(&pair);
        }
        self.touch(&e.node);
        if e.relays.is_empty() {
            if let Some(old) = self.entries.get(&e.node).filter(|o| o.key == e.key) {
                e.relays.clone_from(&old.relays);
                e.relays_at = old.relays_at;
            }
        } else {
            e.relays_at = e.at;
        }
        if e.direct().is_empty() && e.relays.is_empty() {
            return self.entries.remove(&e.node).is_some() || self.loading;
        }
        let now = e.at;
        self.entries.insert(e.node.clone(), e);
        self.evict(now);
        true
    }
}

struct Inner {
    cfg: DirectHintStoreConfig,
    inc: u64,
    state: Mutex<State>,
    ready: Condvar,
    wrote: Mutex<u64>,
    write: Arc<Writer>,
    /// How long a cleanup barrier waits for the file load before it reports a timeout (BARRIER_WAIT; tests shorten it).
    barrier_wait: Duration,
}
impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn loaded(&self, limit: Duration) -> MutexGuard<'_, State> {
        self.ready
            .wait_timeout_while(self.lock(), limit, |s| s.loading)
            .unwrap_or_else(|e| e.into_inner())
            .0
    }

    // Take the file lock before taking a snapshot. A late worker can only
    // write newer state or discover that a barrier already covered its work.
    fn persist(&self, seq: u64) -> io::Result<()> {
        let Some(path) = &self.cfg.path else {
            return Ok(());
        };
        let mut wrote = self.wrote.lock().unwrap_or_else(|e| e.into_inner());
        if *wrote >= seq {
            return Ok(());
        }
        let (upto, file) = {
            let s = self.lock();
            (s.save_seq, s.file())
        };
        let bytes = if file.nodes.is_empty() {
            None
        } else {
            Some(serde_json::to_vec(&file)?)
        };
        (self.write)(path, bytes.as_deref())?;
        *wrote = upto;
        Ok(())
    }

    fn schedule(self: &Arc<Self>, s: &mut State) {
        if self.cfg.path.is_none() {
            return;
        }
        s.save_seq += 1;
        s.due.get_or_insert_with(|| Instant::now() + WRITE_DEBOUNCE);
        if !s.writer_running {
            let inner = self.clone();
            s.writer_running = std::thread::Builder::new()
                .name("pen-hint-writer".into())
                .spawn(move || inner.writer())
                .is_ok();
        }
        self.ready.notify_all();
    }
    fn writer(&self) {
        let mut s = self.lock();
        loop {
            if s.stopping && s.due.is_none() {
                return;
            }
            if !s.loading
                && let Some(due) = s.due
            {
                let wait = due.saturating_duration_since(Instant::now());
                if !s.stopping && !wait.is_zero() {
                    s = self
                        .ready
                        .wait_timeout(s, wait)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                    continue;
                }
                s.due = None;
                let seq = s.save_seq;
                drop(s);
                // Dial writes are best effort. A failed write never advances wrote,
                // and every explicit cleanup retries synchronously.
                let _ = self.persist(seq);
                s = self.lock();
            } else {
                s = self.ready.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

pub struct DirectHintStore(Arc<Inner>);
impl Drop for DirectHintStore {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.stopping = true;
        self.0.ready.notify_all();
    }
}

impl DirectHintStore {
    /// Start the loader without waiting on storage. Reads wait up to
    /// LOAD_WAIT and cleanup waits up to BARRIER_WAIT for the merge.
    pub fn open(cfg: DirectHintStoreConfig) -> Arc<Self> {
        Self::open_with_writer(cfg, Arc::new(write_file))
    }
    fn open_with_writer(cfg: DirectHintStoreConfig, write: Arc<Writer>) -> Arc<Self> {
        Self::open_inner(cfg, write, BARRIER_WAIT)
    }
    fn open_inner(
        cfg: DirectHintStoreConfig,
        write: Arc<Writer>,
        barrier_wait: Duration,
    ) -> Arc<Self> {
        let state = State {
            loading: cfg.path.is_some(),
            ..State::default()
        };
        let inner = Arc::new(Inner {
            cfg,
            inc: NEXT_INC.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(state),
            ready: Condvar::new(),
            wrote: Mutex::new(0),
            write,
            barrier_wait,
        });
        if let Some(path) = inner.cfg.path.clone() {
            let loader = inner.clone();
            DialPolicy::process().standby().expect_store();
            std::thread::spawn(move || {
                // A load that panics must never leave the store loading forever or unwind out of the thread: it
                // merges nothing, so the store starts empty and still honors every fence and write.
                let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // The standby waits live beside this file and are read first. A dial that needs
                    // them waits for a moment.
                    let standby = path.with_file_name(STANDBY_OFFLINE_FILE);
                    DialPolicy::process()
                        .standby()
                        .attach(Arc::new(StandbyFile::new(standby)));
                    let entries = FileData::load(&path, &loader.cfg);
                    (entries, (loader.cfg.now_ms)())
                }));
                let (entries, now) = loaded.unwrap_or_else(|_| (Vec::new(), unix_now_ms()));
                loader.lock().merge(entries, now);
                loader.ready.notify_all();
            });
        }
        Arc::new(Self(inner))
    }
    pub fn dial_token(&self, node: &str) -> String {
        let s = self.0.lock();
        format!(
            "v1.{}.{}.{}.{}",
            self.0.inc,
            s.fence_gen(),
            s.generation(node),
            (self.0.cfg.now_ms)()
        )
    }
    pub fn snapshot(&self, token: &str, node: &str, key_b64: &str) -> (Vec<String>, Vec<String>) {
        let Some(key) = canonical_key(key_b64).filter(|_| valid_node_id(node)) else {
            return Default::default();
        };
        let mut s = self.0.loaded(LOAD_WAIT);
        if s.evict((self.0.cfg.now_ms)()) {
            self.0.schedule(&mut s);
        }
        let Some(entry) = s
            .entries
            .get(node)
            .filter(|e| e.key == key && s.issued(self.0.inc, token, node).is_some())
        else {
            return Default::default();
        };
        (
            entry
                .direct()
                .iter()
                .filter_map(|a| a.strip_prefix("ws://").map(str::to_owned))
                .collect(),
            entry.relays.clone(),
        )
    }
    pub fn shared_hints(&self, token: &str, node: &str, key_b64: &str) -> String {
        let (direct, relays) = self.snapshot(token, node, key_b64);
        serde_json::json!({"direct":direct,"relays":relays}).to_string()
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "dial report protocol shared with the Swift and Kotlin bridges"
    )]
    pub fn observe_shared(
        &self,
        token: &str,
        node: &str,
        key_b64: &str,
        phone_b64: &str,
        winner: &str,
        raced: &str,
        refused: bool,
    ) -> String {
        let Some(key) = canonical_key(key_b64).filter(|_| valid_node_id(node)) else {
            return String::new();
        };
        let phone = canonical_key(phone_b64).unwrap_or_default();
        let mut s = self.0.lock();
        let Some(issued) = s.issued(self.0.inc, token, node) else {
            return String::new();
        };
        let now = (self.0.cfg.now_ms)();
        let entry = s.entries.get(node).filter(|e| e.key == key);
        if refused {
            if entry.is_some_and(|e| e.phone.is_empty() || e.phone == phone) {
                s.forget(node, None);
                self.0.schedule(&mut s);
            }
            return String::new();
        }
        match winner {
            "relay" => {
                if let Some(e) = entry.filter(|e| e.at <= issued) {
                    let raced = candidates(raced, self.0.cfg.allow_loopback);
                    if e.direct().iter().any(|a| raced.contains(a)) {
                        if e.relays.is_empty() {
                            s.entries.remove(node);
                        } else if let Some(e) = s.entries.get_mut(node) {
                            e.addrs = None;
                        }
                        s.touch(node);
                        self.0.schedule(&mut s);
                    }
                }
                if s.empty
                    .get(&(node.into(), key))
                    .is_some_and(|c| now < c.until)
                {
                    return String::new();
                }
            }
            "direct" if entry.is_none_or(|e| now.saturating_sub(e.at) >= ms(REFRESH_AGE)) => {}
            _ => return String::new(),
        }
        s.reserve(node, now)
            .map(|seq| format!("{}.{}", self.0.inc, seq))
            .unwrap_or_default()
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "keep the answer fields in the exact order used by Go CompleteShared"
    )]
    pub fn complete_shared(
        &self,
        reservation: &str,
        token: &str,
        node: &str,
        key_b64: &str,
        phone_b64: &str,
        answered: bool,
        direct: &str,
        relays: &str,
    ) {
        let Some((inc, seq)) = reservation.split_once('.') else {
            return;
        };
        let Some(seq) = unsigned(seq) else { return };
        if unsigned(inc) != Some(self.0.inc) {
            return;
        }
        let mut s = self.0.lock();
        let Some(hold) = s.inflight.get(node).filter(|h| h.seq == seq) else {
            return;
        };
        let reserved_at = hold.at;
        s.inflight.remove(node);
        let now = (self.0.cfg.now_ms)();
        if !answered || now.saturating_sub(reserved_at) >= ms(ASK_HOLD) {
            return;
        }
        let Some(dial_at) = s.issued(self.0.inc, token, node) else {
            return;
        };
        let Some(key) = canonical_key(key_b64) else {
            return;
        };
        let addrs = candidates(direct, self.0.cfg.allow_loopback);
        let relays = allowed_relays(
            self.0.cfg.channel,
            &lines(relays).map(str::to_owned).collect::<Vec<_>>(),
        );
        if s.apply_answer(Entry {
            node: node.into(),
            key,
            at: now,
            dial_at,
            phone: canonical_key(phone_b64).unwrap_or_default(),
            addrs: (!addrs.is_empty()).then_some(addrs),
            relays,
            relays_at: 0,
        }) {
            self.0.schedule(&mut s);
        }
    }

    // Always allocate a change, including for an absent node. This flushes
    // earlier dial mutations and retries a previously failed persistence.
    fn barrier(&self, change: impl FnOnce(&mut State)) -> io::Result<()> {
        {
            // The fence applies at once, as Go's forgetLocked, Clear and ForgetStoredBefore do: generations move,
            // the load's touched/cleared fence records it and memory drops the entry, even while the file is still
            // being read. Only the durable write waits for the load.
            let mut s = self.0.lock();
            change(&mut s);
            s.save_seq += 1;
            self.0.ready.notify_all();
        }
        let seq = {
            let mut s = self.0.loaded(self.0.barrier_wait);
            if s.loading {
                // The deletion stays pending: the load fence keeps the entry out of memory and the writer persists
                // the removal once the load has merged.
                self.0.schedule(&mut s);
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "direct hint load timed out",
                ));
            }
            // This write covers the pending batch, so the idle writer can
            // sleep indefinitely. Any subsequent change schedules a new batch.
            s.due = None;
            s.save_seq
        };
        self.0.persist(seq)
    }
    pub fn forget(&self, node: &str) -> io::Result<()> {
        self.forget_nodes(&[node.to_owned()])
    }
    pub fn forget_nodes(&self, nodes: &[String]) -> io::Result<()> {
        self.forget_batch(nodes, None)
    }
    pub fn forget_stored_before(&self, node: &str, at_ms: i64) -> io::Result<()> {
        self.forget_nodes_stored_before(&[node.to_owned()], at_ms)
    }
    pub fn forget_nodes_stored_before(&self, nodes: &[String], at_ms: i64) -> io::Result<()> {
        if at_ms < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative cutoff",
            ));
        }
        self.forget_batch(nodes, Some(at_ms))
    }
    // A single barrier fences the entire sign-out before the loader or writer can block it.
    fn forget_batch(&self, nodes: &[String], cutoff: Option<i64>) -> io::Result<()> {
        for node in nodes {
            DialPolicy::process().forget_node(node);
        }
        self.barrier(|s| {
            for node in nodes {
                s.forget(node, cutoff);
            }
        })
    }
    pub fn clear(&self) -> io::Result<()> {
        DialPolicy::process().forget_all();
        self.barrier(State::clear)
    }
    pub fn note_network_changed(&self) {
        let mut s = self.0.lock();
        s.empty.clear();
        // A refresh reserved on the old path completes nothing, and no dial token from before reports anything.
        s.inflight.clear();
        s.net_gen = s.net_gen.wrapping_add(1);
    }
    /// Whether the file has been read (and merged), waiting at most `limit`.
    pub fn wait_loaded(&self, limit: Duration) -> bool {
        !self.0.loaded(limit).loading
    }
}
#[cfg(test)]
#[path = "direct_hints_tests.rs"]
mod tests;
