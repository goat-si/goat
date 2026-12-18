//! The traffic log: payload bytes the relay delivered per session, relay-wide totals, and for the node ids the
//! operator lists, per-node totals and one JSON line per answered session. Lines carry an 8-character node id prefix
//! and counts only. Session lines are rate-limited (burst 120, 1 per second); past that, or past a queue of 1024 lines
//! waiting on a slow log, a line is dropped and counted while the totals stay exact. One writer thread owns the log.
//!
//! The core (P3-A) gives each admitted client a [`SessionTally`], adds delivered bytes to it from both queues, and
//! collects the live sessions' new bytes for [`Traffic::summarize`] every [`super::SUMMARY_EVERY`] (the timer that
//! [`Traffic::start`] arms calls back into it) and at Close ([`Traffic::stop`]).
//!
//! Ports: `pen/internal/relayserver/traffic.go` and `controlOver` (`meter.go`).

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use goat2_pen_proto::strictjson::Value;

use super::SUMMARY_EVERY;
use super::observe::ObserveSnapshot;
use crate::clock::Clock;
use crate::policy::gojson;
use crate::policy::gotime::{GoTime, duration_seconds};

/// `NodePrefixLen`.
pub const NODE_PREFIX_LEN: usize = 8;
/// `SessionLineBurst`, `SessionLinesPerSecond`.
pub const SESSION_LINE_BURST: f64 = 120.0;
pub const SESSION_LINES_PER_SECOND: f64 = 1.0;
/// `LogQueue`.
pub const LOG_QUEUE: usize = 1024;
/// `finalSummaries`.
const FINAL_SUMMARIES: usize = 3;

/// `prefix`: what lines show of a node id.
pub fn prefix(node_id: &str) -> String {
    let b = node_id.as_bytes();
    String::from_utf8_lossy(&b[..b.len().min(NODE_PREFIX_LEN)]).into_owned()
}

/// `stamp`.
pub fn stamp(t: GoTime) -> String {
    t.format_rfc3339()
}

#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    to_node: u64,
    from_node: u64,
    sessions: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct NodeTally {
    t: Tally,
    since: GoTime,
    changed: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct RelayTally {
    t: Tally,
    unanswered: u64,
    lines_dropped: u64,
    control_over: u64,
}

enum Item {
    Line(Vec<u8>),
    Ack(mpsc::Sender<()>),
}

/// A bounded queue whose push can wait until a deadline (the log's `lines` channel).
struct LineQueue {
    q: Mutex<(VecDeque<Item>, bool)>,
    not_empty: Condvar,
    not_full: Condvar,
    cap: usize,
}

impl LineQueue {
    fn lock(&self) -> MutexGuard<'_, (VecDeque<Item>, bool)> {
        self.q.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn try_push(&self, it: Item) -> bool {
        let mut q = self.lock();
        if q.1 || q.0.len() >= self.cap {
            return false;
        }
        q.0.push_back(it);
        self.not_empty.notify_one();
        true
    }

    fn push_until(&self, it: Item, deadline: Instant) -> bool {
        let mut q = self.lock();
        loop {
            if q.1 {
                return false;
            }
            if q.0.len() < self.cap {
                q.0.push_back(it);
                self.not_empty.notify_one();
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            q = self
                .not_full
                .wait_timeout(q, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn pop(&self) -> Option<Item> {
        let mut q = self.lock();
        loop {
            if let Some(it) = q.0.pop_front() {
                self.not_full.notify_one();
                return Some(it);
            }
            if q.1 {
                return None;
            }
            q = self.not_empty.wait(q).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn close(&self) {
        self.lock().1 = true;
        self.not_empty.notify_all();
        self.not_full.notify_all();
    }
}

/// Supplies the entitlement observe snapshot for relay lines (set when the relay takes entitlements).
pub type ObserveSource = Box<dyn Fn() -> ObserveSnapshot + Send + Sync>;

/// The core's pass over its live sessions (Go's `Summarize` walk of every room): each open session's new bytes
/// ([`SessionTally::take_live`]).
pub type Collect = Box<dyn Fn() -> Vec<LiveBytes> + Send + Sync>;

struct Inner {
    since: GoTime,
    tokens: f64,
    refilled: GoTime,
    nodes: BTreeMap<String, NodeTally>,
    relay: RelayTally,
    changed: bool,
    closed: bool,
    started: bool,
    lines: Option<Arc<LineQueue>>,
    written: Option<mpsc::Receiver<()>>,
    observe: Option<ObserveSource>,
    timer: Option<Arc<(Mutex<bool>, Condvar)>>,
}

/// Test settings (Go's unexported `burst`, `rate` and `queue`); zero means the default.
#[derive(Clone, Copy, Debug, Default)]
pub struct TrafficOptions {
    pub burst: f64,
    pub rate: f64,
    pub queue: usize,
}

/// The traffic accounting (`traffic`).
pub struct Traffic {
    clock: Arc<dyn Clock>,
    opts: TrafficOptions,
    /// Serializes summaries from collection to output (Go's `summary` mutex).
    summary: Mutex<()>,
    inner: Arc<Mutex<Inner>>,
}

fn lock_inner(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What an open session delivered since it was last counted (`liveBytes`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveBytes {
    pub node: String,
    pub listed: bool,
    pub to: u64,
    pub from: u64,
}

impl Traffic {
    /// A log on `clock`, not started.
    pub fn new(clock: Arc<dyn Clock>) -> Arc<Self> {
        Self::with_options(clock, TrafficOptions::default())
    }

    /// [`Traffic::new`] with test settings.
    pub fn with_options(clock: Arc<dyn Clock>, opts: TrafficOptions) -> Arc<Self> {
        Arc::new(Traffic {
            clock,
            opts,
            summary: Mutex::new(()),
            inner: Arc::new(Mutex::new(Inner {
                since: GoTime::ZERO,
                tokens: 0.0,
                refilled: GoTime::ZERO,
                nodes: BTreeMap::new(),
                relay: RelayTally::default(),
                changed: false,
                closed: false,
                started: false,
                lines: None,
                written: None,
                observe: None,
                timer: None,
            })),
        })
    }

    fn now(&self) -> GoTime {
        GoTime::from_system(self.clock.now())
    }

    /// `trafficStart`, once: the writer thread on `log`, and a timer running `Summarize` with `collect` (the core's walk of its sessions) every
    /// [`SUMMARY_EVERY`] until [`Traffic::stop`]. Nothing starts after a stop.
    pub fn start(
        self: &Arc<Self>,
        log: Box<dyn Write + Send>,
        observe: Option<ObserveSource>,
        collect: Option<Collect>,
    ) {
        let mut t = lock_inner(&self.inner);
        if t.started {
            return;
        }
        t.started = true;
        t.observe = observe;
        if t.closed {
            return;
        }
        let q = Arc::new(LineQueue {
            q: Mutex::new((VecDeque::new(), false)),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            cap: crate::contract::or_default(self.opts.queue, LOG_QUEUE),
        });
        let (done_tx, done_rx) = mpsc::channel::<()>();
        t.lines = Some(Arc::clone(&q));
        t.written = Some(done_rx);
        let inner = Arc::clone(&self.inner);
        std::thread::spawn(move || {
            let _done = done_tx;
            let mut log = log;
            while let Some(it) = q.pop() {
                match it {
                    Item::Ack(a) => {
                        let _ = a.send(());
                    }
                    Item::Line(b) => {
                        if log.write_all(&b).is_err() {
                            let mut t = lock_inner(&inner);
                            t.relay.lines_dropped += 1;
                            t.changed = true;
                            for n in t.nodes.values_mut() {
                                n.changed = true;
                            }
                        }
                    }
                }
            }
        });
        if let Some(collect) = collect {
            let timer = Arc::new((Mutex::new(false), Condvar::new()));
            t.timer = Some(Arc::clone(&timer));
            let traffic = Arc::downgrade(self);
            std::thread::spawn(move || {
                let (stopped, cv) = &*timer;
                let mut s = stopped.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let (g, res) = cv
                        .wait_timeout_while(s, SUMMARY_EVERY, |s| !*s)
                        .unwrap_or_else(|e| e.into_inner());
                    s = g;
                    if *s {
                        return;
                    }
                    if res.timed_out() {
                        drop(s);
                        let Some(traffic) = traffic.upgrade() else {
                            return;
                        };
                        traffic.summarize_from(&*collect);
                        s = stopped.lock().unwrap_or_else(|e| e.into_inner());
                    }
                }
            });
        }
    }

    fn take_token(&self, t: &mut Inner, at: GoTime) -> bool {
        let burst = if self.opts.burst > 0.0 {
            self.opts.burst
        } else {
            SESSION_LINE_BURST
        };
        let rate = if self.opts.rate > 0.0 {
            self.opts.rate
        } else {
            SESSION_LINES_PER_SECOND
        };
        if t.refilled.is_zero() {
            (t.tokens, t.refilled) = (burst, at);
        } else {
            let d = at.nanos_since(t.refilled);
            if d > 0 {
                t.tokens = burst.min(t.tokens + duration_seconds(d) * rate);
                t.refilled = at;
            }
        }
        if t.tokens < 1.0 {
            return false;
        }
        t.tokens -= 1.0;
        true
    }

    fn emit(t: &mut Inner, v: &Value) -> bool {
        let Some(q) = t.lines.as_ref().filter(|_| !t.closed) else {
            t.relay.lines_dropped += 1;
            return false;
        };
        let mut b = gojson::marshal(v);
        b.push(b'\n');
        if q.try_push(Item::Line(b)) {
            return true;
        }
        t.relay.lines_dropped += 1;
        t.changed = true;
        false
    }

    fn add(t: &mut Inner, node: &str, listed: bool, to: u64, from: u64, sessions: u64, at: GoTime) {
        t.relay.t.to_node += to;
        t.relay.t.from_node += from;
        t.relay.t.sessions += sessions;
        t.changed = true;
        if !listed {
            return;
        }
        let n = t.nodes.entry(node.to_owned()).or_insert(NodeTally {
            since: at,
            ..NodeTally::default()
        });
        n.t.to_node += to;
        n.t.from_node += from;
        n.t.sessions += sessions;
        n.changed = true;
    }

    /// `controlOver`: a control session ran past its account's allowance; a listed node also gets a line.
    pub fn control_over(&self, node_id: &str, listed: bool, at: GoTime) {
        let mut t = lock_inner(&self.inner);
        if t.since.is_zero() {
            t.since = at;
        }
        t.relay.control_over += 1;
        t.changed = true;
        if !listed {
            return;
        }
        if !self.take_token(&mut t, at) {
            t.relay.lines_dropped += 1;
            return;
        }
        let v = Value::Object(vec![
            ("event".into(), Value::str("control-over")),
            ("node".into(), Value::str(prefix(node_id))),
            ("at".into(), Value::str(stamp(at))),
        ]);
        Self::emit(&mut t, &v);
    }

    fn ended(&self, s: &SessionTally) {
        let (to, from) = (
            take(&s.to_node, &s.counted_to),
            take(&s.from_node, &s.counted_from),
        );
        let end = s.end.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut t = lock_inner(&self.inner);
        let at = end.ended;
        if t.since.is_zero() {
            t.since = at;
        }
        let sessions = u64::from(end.answered);
        if !end.answered {
            t.relay.unanswered += 1;
        }
        Self::add(&mut t, &s.node, s.listed, to, from, sessions, at);
        if !end.answered || !s.listed {
            return;
        }
        if !self.take_token(&mut t, at) {
            t.relay.lines_dropped += 1;
            return;
        }
        let ms = at.nanos_since(end.admitted) / 1_000_000;
        let v = Value::Object(vec![
            ("event".into(), Value::str("session")),
            ("node".into(), Value::str(s.node.as_str())),
            (
                "toNode".into(),
                Value::int(s.to_node.load(Ordering::Acquire)),
            ),
            (
                "fromNode".into(),
                Value::int(s.from_node.load(Ordering::Acquire)),
            ),
            ("ms".into(), Value::int(ms)),
            ("end".into(), Value::str(end.by.as_str())),
            ("code".into(), Value::int(end.code)),
            ("at".into(), Value::str(stamp(at))),
        ]);
        Self::emit(&mut t, &v);
    }

    /// `summarize`: add the live sessions' new bytes, then queue a line per listed node that changed and one for the
    /// relay; nothing when nothing changed (a relay that takes entitlements always writes its line).
    pub fn summarize(&self, live: &[LiveBytes]) {
        self.summarize_from(&|| live.to_vec());
    }

    /// Go's `Summarize`: collect the live sessions' new bytes and write the summary under one lock, so no other summary
    /// (the timer's, or Close's last) runs while bytes taken from sessions are not counted yet.
    pub fn summarize_from(&self, collect: &dyn Fn() -> Vec<LiveBytes>) {
        let _serial = self.summary.lock().unwrap_or_else(|e| e.into_inner());
        let live = collect();
        let at = self.now();
        let mut t = lock_inner(&self.inner);
        if t.since.is_zero() {
            t.since = at;
        }
        for l in &live {
            if l.to != 0 || l.from != 0 {
                Self::add(&mut t, &l.node, l.listed, l.to, l.from, 0, at);
            }
        }
        if !t.changed && t.observe.is_none() {
            return;
        }
        t.changed = false;
        let keys: Vec<String> = t
            .nodes
            .iter()
            .filter(|(_, n)| n.changed)
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            let n = t.nodes[&k];
            let v = Value::Object(vec![
                ("event".into(), Value::str("node")),
                ("node".into(), Value::str(k.as_str())),
                ("toNode".into(), Value::int(n.t.to_node)),
                ("fromNode".into(), Value::int(n.t.from_node)),
                ("sessions".into(), Value::int(n.t.sessions)),
                ("since".into(), Value::str(stamp(n.since))),
                ("at".into(), Value::str(stamp(at))),
            ]);
            let sent = Self::emit(&mut t, &v);
            if let Some(n) = t.nodes.get_mut(&k) {
                n.changed = !sent;
            }
        }
        let r = t.relay;
        let mut m = vec![
            ("event".into(), Value::str("relay")),
            ("toNode".into(), Value::int(r.t.to_node)),
            ("fromNode".into(), Value::int(r.t.from_node)),
            ("sessions".into(), Value::int(r.t.sessions)),
            ("unanswered".into(), Value::int(r.unanswered)),
            ("linesDropped".into(), Value::int(r.lines_dropped)),
        ];
        if r.control_over != 0 {
            m.push(("controlOver".into(), Value::int(r.control_over)));
        }
        m.push(("nodes".into(), Value::int(t.nodes.len())));
        m.push(("since".into(), Value::str(stamp(t.since))));
        m.push(("at".into(), Value::str(stamp(at))));
        if let Some(o) = &t.observe {
            m.push(("entitlementObserve".into(), o().to_json()));
        }
        Self::emit(&mut t, &Value::Object(m));
    }

    /// `flushed`: whether the writer took every line queued so far before `deadline`, and whether it passed.
    fn flushed(&self, deadline: Instant) -> (bool, bool) {
        let Some(q) = lock_inner(&self.inner).lines.clone() else {
            return (false, false);
        };
        let (tx, rx) = mpsc::channel();
        if !q.push_until(Item::Ack(tx), deadline) {
            return (false, Instant::now() >= deadline);
        }
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(()) => (true, false),
            Err(_) => (false, true),
        }
    }

    /// `trafficStop`: write the totals one last time (again while the log fails some of them, at most three times),
    /// stop the timer and wait for the writer, all within `write_timeout`. `collect` is the core's live-bytes pass. Call it
    /// only on a relay with a traffic log, as Go's `Summarize` does nothing without one.
    pub fn stop(&self, write_timeout: Duration, collect: &dyn Fn() -> Vec<LiveBytes>) {
        let deadline = Instant::now() + write_timeout;
        let mut expired = false;
        for _ in 0..FINAL_SUMMARIES {
            self.summarize_from(collect);
            let (taken, late) = self.flushed(deadline);
            expired = late;
            if !taken || !lock_inner(&self.inner).changed {
                break;
            }
        }
        let written = {
            let mut t = lock_inner(&self.inner);
            t.closed = true;
            if let Some(timer) = t.timer.take() {
                *timer.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
                timer.1.notify_all();
            }
            if let Some(q) = &t.lines {
                q.close();
            }
            t.written.take()
        };
        if let Some(w) = written
            && !expired
        {
            let _ = w.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
    }

    /// Lines dropped so far.
    pub fn lines_dropped(&self) -> u64 {
        lock_inner(&self.inner).relay.lines_dropped
    }
}

/// `take`: what `total` grew by since it was last taken.
fn take(total: &AtomicU64, counted: &AtomicU64) -> u64 {
    let cur = total.load(Ordering::Acquire);
    loop {
        let prev = counted.load(Ordering::Acquire);
        if cur <= prev {
            return 0;
        }
        if counted
            .compare_exchange(prev, cur, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return cur - prev;
        }
    }
}

/// How a session ended, set by its client socket before it lets go.
#[derive(Clone, Debug, Default)]
pub struct SessionEnd {
    pub answered: bool,
    pub admitted: GoTime,
    pub ended: GoTime,
    /// Who ended it (`client`, `node`, `relay`).
    pub by: String,
    pub code: u16,
}

/// One session's delivered bytes (`sessionTally`). The client socket holds one reference and the uplink's queue
/// another while it may hold the session's frames; the session is counted once both let go.
pub struct SessionTally {
    traffic: Arc<Traffic>,
    node: String,
    listed: bool,
    to_node: AtomicU64,
    from_node: AtomicU64,
    counted_to: AtomicU64,
    counted_from: AtomicU64,
    refs: AtomicI32,
    end: Mutex<SessionEnd>,
}

impl SessionTally {
    /// `trackSession`'s tally for a session of `node_id`, held once (by the client socket).
    pub fn new(traffic: &Arc<Traffic>, node_id: &str, listed: bool) -> Arc<Self> {
        Arc::new(SessionTally {
            traffic: Arc::clone(traffic),
            node: prefix(node_id),
            listed,
            to_node: AtomicU64::new(0),
            from_node: AtomicU64::new(0),
            counted_to: AtomicU64::new(0),
            counted_from: AtomicU64::new(0),
            refs: AtomicI32::new(1),
            end: Mutex::new(SessionEnd::default()),
        })
    }

    /// Payload bytes written toward the node.
    pub fn add_to_node(&self, n: u64) {
        self.to_node.fetch_add(n, Ordering::AcqRel);
    }

    /// Payload bytes written toward the client.
    pub fn add_from_node(&self, n: u64) {
        self.from_node.fetch_add(n, Ordering::AcqRel);
    }

    /// One more holder (the uplink's queue).
    pub fn retain(&self) {
        self.refs.fetch_add(1, Ordering::AcqRel);
    }

    /// `release`: one holder lets go; the last one counts the session.
    pub fn release(&self) {
        if self.refs.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.traffic.ended(self);
        }
    }

    /// `sessionDone`: the client socket records how the session ended and lets go.
    pub fn finish(&self, end: SessionEnd) {
        *self.end.lock().unwrap_or_else(|e| e.into_inner()) = end;
        self.release();
    }

    /// The new bytes of a live session for [`Traffic::summarize`].
    pub fn take_live(&self) -> LiveBytes {
        LiveBytes {
            node: self.node.clone(),
            listed: self.listed,
            to: take(&self.to_node, &self.counted_to),
            from: take(&self.from_node, &self.counted_from),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    struct Fixed(SystemTime);
    impl Clock for Fixed {
        fn now(&self) -> SystemTime {
            self.0
        }
    }

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn sessions_summaries_and_stop_write_go_lines() {
        let clock = Arc::new(Fixed(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600),
        ));
        let t = Traffic::new(clock);
        let sink = Sink::default();
        t.start(Box::new(sink.clone()), None, None);
        let at = GoTime::unix(1_767_225_600, 0);
        let s = SessionTally::new(&t, "abcdefghijklmnopqrstuvwxyz", true);
        s.add_to_node(5);
        s.add_from_node(7);
        s.retain();
        s.finish(SessionEnd {
            answered: true,
            admitted: at.add_duration(Duration::from_millis(0)),
            ended: at.add_duration(Duration::from_millis(1500)),
            by: "client".into(),
            code: 1000,
        });
        s.release();
        t.control_over("zzzzzzzzzz", false, at);
        t.stop(Duration::from_secs(5), &Vec::new);
        let out = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines,
            [
                r#"{"event":"session","node":"abcdefgh","toNode":5,"fromNode":7,"ms":1500,"end":"client","code":1000,"at":"2026-01-01T00:00:01Z"}"#,
                r#"{"event":"node","node":"abcdefgh","toNode":5,"fromNode":7,"sessions":1,"since":"2026-01-01T00:00:01Z","at":"2026-01-01T00:00:00Z"}"#,
                r#"{"event":"relay","toNode":5,"fromNode":7,"sessions":1,"unanswered":0,"linesDropped":0,"controlOver":1,"nodes":1,"since":"2026-01-01T00:00:01Z","at":"2026-01-01T00:00:00Z"}"#,
            ]
        );
        t.summarize(&[]);
        assert_eq!(
            t.lines_dropped(),
            0,
            "nothing changed, so nothing is written"
        );
        t.control_over("zzzzzzzzzz", false, at);
        t.summarize(&[]);
        assert_eq!(t.lines_dropped(), 1, "a line after stop is dropped");
    }

    #[test]
    fn close_waits_for_a_summary_holding_taken_bytes() {
        // Go's summary lock spans collection to output (traffic.go:43-45,396-419): Close's last summary cannot run
        // while a timer summary holds bytes it took from sessions, so those bytes reach the log.
        let clock = Arc::new(Fixed(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600),
        ));
        let t = Traffic::new(clock);
        let sink = Sink::default();
        t.start(Box::new(sink.clone()), None, None);
        let (taken_tx, taken_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let go_rx = Mutex::new(go_rx);
        let timer = {
            let t = Arc::clone(&t);
            std::thread::spawn(move || {
                t.summarize_from(&|| {
                    taken_tx.send(()).unwrap();
                    go_rx.lock().unwrap().recv().unwrap();
                    vec![LiveBytes {
                        node: "n".into(),
                        listed: false,
                        to: 23,
                        from: 0,
                    }]
                });
            })
        };
        taken_rx.recv().unwrap();
        let closer = {
            let t = Arc::clone(&t);
            std::thread::spawn(move || t.stop(Duration::from_secs(10), &Vec::new))
        };
        std::thread::sleep(Duration::from_millis(100));
        go_tx.send(()).unwrap();
        timer.join().unwrap();
        closer.join().unwrap();
        let out = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(out.contains("\"event\":\"relay\",\"toNode\":23,"), "{out}");
        assert_eq!(t.lines_dropped(), 0);
    }

    #[test]
    fn session_lines_are_rate_limited_and_counted() {
        let clock = Arc::new(Fixed(SystemTime::UNIX_EPOCH));
        let t = Traffic::with_options(
            clock,
            TrafficOptions {
                burst: 1.0,
                rate: 1.0,
                queue: 0,
            },
        );
        t.start(Box::new(Sink::default()), None, None);
        let at = GoTime::unix(0, 0);
        for _ in 0..3 {
            let s = SessionTally::new(&t, "n", true);
            s.finish(SessionEnd {
                answered: true,
                ended: at,
                ..SessionEnd::default()
            });
        }
        assert_eq!(t.lines_dropped(), 2);
        t.stop(Duration::from_secs(5), &Vec::new);
    }
}
