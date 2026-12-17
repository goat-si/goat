//! Traffic meter and 24-hour window per member and relay.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/traffic/meter.go`, `window.go`.

use crate::clock::SharedClock;
use crate::conn::{Link, LinkError};
use crate::limits::{TRAFFIC_BUCKETS, TRAFFIC_MAX_ENTRIES, TRAFFIC_SPAN};
use crate::splice::TYPE_DATA;
use futures_util::future::BoxFuture;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

/// The counter a [`Metered`] link reports to: `(in, out)` DATA payload bytes.
pub type AddFn = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// A link that counts the DATA payload of every record it sends (out) and receives (in); framing, CREDIT and FIN
/// records and the bytes of the layers below are not counted (Go `traffic.Metered`).
pub struct Metered<L: Link> {
    link: L,
    add: AddFn,
    state: Mutex<MeterState>,
}

/// The calls in flight and the settles waiting for the next time none is.
#[derive(Default)]
struct MeterState {
    inflight: usize,
    idle: Vec<oneshot::Sender<()>>,
}

impl<L: Link> Metered<L> {
    /// Wraps `link`.
    pub fn new(link: L, add: AddFn) -> Self {
        Self {
            link,
            add,
            state: Mutex::default(),
        }
    }

    fn enter(&self) -> InFlight<'_, L> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .inflight += 1;
        InFlight(self)
    }

    /// Waits until no send or receive is in progress: a splice returns on an error without waiting for its workers,
    /// so a send that completed just before the end is counted once its call returns.
    pub async fn settle(&self) {
        // Released at the first time no call is in flight, as Go's waiters are (meter.go:34-42): calls that start later
        // do not hold it.
        let rx = {
            let mut st = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if st.inflight == 0 {
                return;
            }
            let (tx, rx) = oneshot::channel();
            // Waiters that gave up are dropped as new ones come, so a long call in flight holds no pile of them.
            st.idle.retain(|w| !w.is_closed());
            st.idle.push(tx);
            rx
        };
        let _ = rx.await;
    }

    /// The wrapped link.
    pub fn inner(&self) -> &L {
        &self.link
    }
}

struct InFlight<'a, L: Link>(&'a Metered<L>);

impl<L: Link> Drop for InFlight<'_, L> {
    fn drop(&mut self) {
        let mut st = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.inflight -= 1;
        if st.inflight == 0 {
            for tx in st.idle.drain(..) {
                let _ = tx.send(());
            }
        }
    }
}

impl<L: Link> Link for Metered<L> {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            let _g = self.enter();
            let r = self.link.send(p).await;
            if r.is_ok() && p.len() > 1 && p[0] == TYPE_DATA {
                (self.add)(0, (p.len() - 1) as u64);
            }
            r
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(async move {
            let _g = self.enter();
            let r = self.link.recv().await;
            if let Ok(p) = &r
                && p.len() > 1
                && p[0] == TYPE_DATA
            {
                (self.add)((p.len() - 1) as u64, 0);
            }
            r
        })
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.link.close(code)
    }
}

/// A new (member, relay) pair refused while [`TRAFFIC_MAX_ENTRIES`] pairs still hold bytes (Go `traffic.ErrFull`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("traffic: too many members and relays counted")]
pub struct ErrFull;

/// One member's bytes over one relay in the last 24 hours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Total {
    /// The member.
    pub member: String,
    /// The relay URL or the direct label.
    pub relay: String,
    /// Bytes in.
    pub r#in: u64,
    /// Bytes out.
    pub out: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct Bucket {
    idx: i64,
    r#in: u64,
    out: u64,
}

type Entry = [Bucket; TRAFFIC_BUCKETS];

/// Adds without wrapping (Go `traffic.AddSat`).
pub fn add_sat(a: u64, b: u64) -> u64 {
    a.saturating_add(b)
}

fn buckets() -> i64 {
    TRAFFIC_BUCKETS as i64
}

fn bucket_of(t: SystemTime) -> i64 {
    let span = TRAFFIC_SPAN.as_nanos() as i64;
    let nanos = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_nanos()).unwrap_or(i64::MAX),
    };
    // Go: t.UnixNano() / int64(Span), truncating toward zero.
    nanos / span
}

fn sum(e: &Entry, now: i64) -> (u64, u64) {
    let (mut i, mut o) = (0u64, 0u64);
    for b in e {
        if b.idx > now - buckets() && b.idx < now + buckets() {
            i = add_sat(i, b.r#in);
            o = add_sat(o, b.out);
        }
    }
    (i, o)
}

/// Bytes in and out per member and relay over the last 24 hours, in fixed buckets on the wall clock (Go
/// `traffic.Window`).
pub struct Window {
    clock: SharedClock,
    made: SystemTime,
    st: Mutex<WindowState>,
}

struct WindowState {
    entries: HashMap<(String, String), Box<Entry>>,
    pruned: i64,
}

impl std::fmt::Debug for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Window").finish_non_exhaustive()
    }
}

impl Window {
    /// A window on `clock`'s wall reading.
    pub fn new(clock: SharedClock) -> Self {
        let made = clock.wall();
        Self {
            clock,
            made,
            st: Mutex::new(WindowState {
                entries: HashMap::new(),
                pruned: i64::MIN,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, WindowState> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Where the totals start: when the window was made, or 24 hours ago if that is later.
    pub fn since(&self) -> SystemTime {
        let day_ago = self
            .clock
            .wall()
            .checked_sub(Duration::from_secs(24 * 3600));
        match day_ago {
            Some(s) if s > self.made => s,
            _ => self.made,
        }
    }

    /// Counts `in` and `out` bytes for `member` over `relay` now.
    pub fn add(&self, member: &str, relay: &str, r#in: u64, out: u64) -> Result<(), ErrFull> {
        if r#in == 0 && out == 0 {
            return Ok(());
        }
        let now = bucket_of(self.clock.wall());
        let mut st = self.lock();
        let k = (member.to_owned(), relay.to_owned());
        if !st.entries.contains_key(&k) {
            if st.entries.len() >= TRAFFIC_MAX_ENTRIES && !Self::prune(&mut st, now) {
                return Err(ErrFull);
            }
            st.entries
                .insert(k.clone(), Box::new([Bucket::default(); TRAFFIC_BUCKETS]));
        }
        let Some(e) = st.entries.get_mut(&k) else {
            return Ok(());
        };
        let b = &mut e[usize::try_from(now.rem_euclid(buckets())).unwrap_or(0)];
        if b.idx != now {
            *b = Bucket {
                idx: now,
                r#in: 0,
                out: 0,
            };
        }
        b.r#in = add_sat(b.r#in, r#in);
        b.out = add_sat(b.out, out);
        Ok(())
    }

    fn prune(st: &mut WindowState, now: i64) -> bool {
        if st.pruned != now {
            st.pruned = now;
            st.entries.retain(|_, e| sum(e, now) != (0, 0));
        }
        st.entries.len() < TRAFFIC_MAX_ENTRIES
    }

    /// The pairs with bytes in the last 24 hours, by member then relay.
    pub fn totals(&self) -> Vec<Total> {
        let now = bucket_of(self.clock.wall());
        let st = self.lock();
        let mut out: Vec<Total> = st
            .entries
            .iter()
            .filter_map(|((m, r), e)| {
                let (i, o) = sum(e, now);
                (i != 0 || o != 0).then(|| Total {
                    member: m.clone(),
                    relay: r.clone(),
                    r#in: i,
                    out: o,
                })
            })
            .collect();
        out.sort_by(|a, b| a.member.cmp(&b.member).then_with(|| a.relay.cmp(&b.relay)));
        out
    }

    /// The pairs held, empty ones not yet swept included.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Whether no pair is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;

    #[test]
    fn bytes_leave_the_total_when_the_clock_passes_24_hours() {
        let clock = ManualClock::new();
        let w = Window::new(clock.clone());
        w.add("m", "r", 10, 20).expect("add");
        clock.advance(Duration::from_secs(23 * 3600));
        assert_eq!(
            w.totals(),
            vec![Total {
                member: "m".into(),
                relay: "r".into(),
                r#in: 10,
                out: 20
            }]
        );
        clock.advance(Duration::from_secs(3600));
        assert!(w.totals().is_empty());
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn a_full_window_refuses_new_pairs_until_old_ones_empty_out() {
        let clock = ManualClock::new();
        let w = Window::new(clock.clone());
        for i in 0..TRAFFIC_MAX_ENTRIES {
            w.add(&format!("m{i}"), "r", 1, 0).expect("room");
        }
        assert_eq!(w.add("new", "r", 1, 0), Err(ErrFull));
        assert_eq!(w.add("m0", "r", 1, 0), Ok(()));
        clock.advance(Duration::from_secs(24 * 3600));
        assert_eq!(w.add("new", "r", 1, 0), Ok(()));
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn sums_saturate_and_zero_reports_take_no_entry() {
        let clock = ManualClock::new();
        let w = Window::new(clock.clone());
        w.add("m", "r", 0, 0).expect("zero");
        assert!(w.is_empty());
        w.add("m", "r", u64::MAX, 1).expect("add");
        w.add("m", "r", 5, 1).expect("add");
        assert_eq!(w.totals()[0].r#in, u64::MAX);
    }

    #[test]
    fn a_wall_clock_set_back_neither_hides_nor_drops_recent_bytes() {
        let clock = ManualClock::new();
        let w = Window::new(clock.clone());
        w.add("m", "r", 7, 0).expect("add");
        clock.rewind_wall(Duration::from_secs(20 * 3600));
        assert_eq!(w.totals()[0].r#in, 7);
    }

    #[tokio::test]
    async fn the_meter_counts_data_payload_only() {
        let (a, b) = crate::conn::pipe();
        let seen = Arc::new(Mutex::new((0u64, 0u64)));
        let s2 = seen.clone();
        let m = Metered::new(
            a,
            Arc::new(move |i, o| {
                let mut s = s2.lock().expect("seen");
                s.0 += i;
                s.1 += o;
            }),
        );
        m.send(&[TYPE_DATA, 1, 2, 3]).await.expect("send");
        m.send(&[crate::splice::TYPE_FIN]).await.expect("fin");
        m.send(&[TYPE_DATA]).await.expect("empty data");
        b.send(&[TYPE_DATA, 9]).await.expect("peer");
        m.recv().await.expect("recv");
        m.settle().await;
        assert_eq!(*seen.lock().expect("seen"), (1, 3));
    }
}
