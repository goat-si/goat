//! When and how many remote machines this host dials: v1's establishment gate (4 setups at a time, each slot held
//! at most 5 s, direct routes ahead of relayed ones) and v1's jittered retry delay (1 s doubling to 5 min; 125-250 ms
//! for the first retry of a connection that was up). Ported from v1
//! `packages/client-runtime/src/connection/establishmentGate.ts:15-122` and `loopbackHost.ts:17-85` (retryDelayMs,
//! remote branch) @ 916b5ccc1b2. The PRD's wake rule ("at most 4 remotes at once, jittered", perf.md #14
//! invariant 3) is these two together: every remote retries after its own jittered delay and then waits for a slot.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::oneshot;

const RETRY_BASE: Duration = Duration::from_millis(1_000);
const RETRY_MAX: Duration = Duration::from_millis(300_000);
/// Minimum delay before the first reconnect of a previously established link.
pub const ESTABLISHED_RECONNECT_MIN: Duration = Duration::from_millis(500);
/// Maximum delay before the first reconnect of a previously established link (2 s randomized spread).
pub const ESTABLISHED_RECONNECT_MAX: Duration = Duration::from_millis(2_500);

/// Jittered first reconnect delay for a previously established link: spreads simultaneous drops
/// (such as a Hub restart across 25-100 peers) over `[500 ms, 2500 ms]` instead of a tight
/// 125-250 ms thundering herd.
pub fn established_reconnect_delay(random: f64) -> Duration {
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    let min_ms = ESTABLISHED_RECONNECT_MIN.as_millis() as f64;
    let span_ms = (ESTABLISHED_RECONNECT_MAX - ESTABLISHED_RECONNECT_MIN).as_millis() as f64;
    Duration::from_millis((min_ms + span_ms * r).round() as u64)
}

/// The longest wait before dialing a machine again whose links open but do not last.
const SHORT_DROP_MAX: Duration = Duration::from_secs(15);

/// The wait after a link that opened and then dropped, when `drops` links in a row did not last.
/// The first waits like every dropped link; the next ones wait between half and all of 4, 8 and then
/// [SHORT_DROP_MAX] seconds. The cap is low because such a machine is reachable and may work for a
/// while each time.
pub(crate) fn short_drop_delay(drops: u32, random: f64) -> Duration {
    if drops <= 1 {
        return established_reconnect_delay(random);
    }
    let ceiling = SHORT_DROP_MAX.min(RETRY_BASE * 2u32.pow(drops.min(5)));
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    ceiling.mul_f64(0.5 + 0.5 * r)
}

/// v1 retryDelayMs for a remote host (loopbackHost.ts:66-85): failure n waits between half and all of
/// min(5 min, 1 s x 2^(n+1)), placed by `random` (0..=1, clamped; NaN counts as 0). The first retry of a
/// connection that was established waits 125-250 ms.
pub fn retry_delay(failures: f64, random: f64, established: bool) -> Duration {
    let step = if failures.is_nan() || failures <= 0.0 {
        0
    } else if failures >= 9.0 {
        9
    } else {
        failures.trunc() as u32
    };
    let r = if random.is_nan() {
        0.0
    } else {
        random.clamp(0.0, 1.0)
    };
    if established && step == 0 {
        return Duration::from_millis((125.0 + 125.0 * r).round() as u64);
    }
    let ceiling = RETRY_MAX.min(RETRY_BASE * 2u32.pow(step + 1)).as_millis() as f64;
    Duration::from_millis((ceiling / 2.0 + ceiling / 2.0 * r).round() as u64)
}

/// v1 EstablishmentPriority: a remote reached directly sets up before one reached only through a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DialRank {
    Direct,
    Relayed,
}

/// Default concurrent dial slots for small meshes; each slot is held at most [`DIAL_HOLD`].
pub const DIAL_SLOTS: usize = 4;
/// Upper bound on concurrent dial slots when scaling for 100-1,000 machine fleets.
pub const MAX_DIAL_SLOTS: usize = 32;
pub const DIAL_HOLD: Duration = Duration::from_secs(5);

/// Computes the scale-aware concurrent dial slot count for a mesh with `peers` remote machines.
pub fn slots_for_mesh_size(peers: usize) -> usize {
    if peers <= 32 {
        DIAL_SLOTS
    } else {
        peers.div_ceil(16).clamp(DIAL_SLOTS, MAX_DIAL_SLOTS)
    }
}

/// Grants dial slots in rank order, first come first served within a rank.
#[derive(Clone)]
pub struct DialGate {
    state: Arc<Mutex<GateState>>,
    hold: Duration,
}

struct GateState {
    capacity: usize,
    /// (rank, waiter id, where to hand the slot); a waiter that gives up removes its own entry.
    waiters: VecDeque<(DialRank, u64, oneshot::Sender<DialSlot>)>,
    next_waiter: u64,
    in_flight: usize,
    live: usize,
    max_in_flight: usize,
    /// One counter for every grant, release and [DialGate::tick], under this lock: the order /debug/mesh reports, so
    /// "at most 4 in flight" can be recounted exactly (lane D, mesh-30 phase 2).
    order: u64,
}

struct ReservedSlot {
    freed: Arc<AtomicBool>,
    granted: u64,
    released: Arc<AtomicU64>,
}

impl Default for DialGate {
    fn default() -> Self {
        Self::new(DIAL_SLOTS, DIAL_HOLD)
    }
}

impl DialGate {
    /// Creates a gate scaled for `peers` remote machines (from [`DIAL_SLOTS`] up to
    /// [`MAX_DIAL_SLOTS`]) while preserving [`DIAL_HOLD`].
    pub fn for_mesh_size(peers: usize) -> Self {
        Self::new(slots_for_mesh_size(peers), DIAL_HOLD)
    }

    pub fn new(slots: usize, hold: Duration) -> Self {
        DialGate {
            state: Arc::new(Mutex::new(GateState {
                capacity: slots,
                waiters: VecDeque::new(),
                next_waiter: 0,
                in_flight: 0,
                live: 0,
                max_in_flight: 0,
                order: 0,
            })),
            hold,
        }
    }

    /// Dynamically updates the gate's concurrent dial slot limit (clamped to `1..=MAX_DIAL_SLOTS`).
    ///
    /// Growing wakes queued waiters immediately in rank+FIFO order; shrinking lets excess in-flight
    /// slots drain naturally without underflow, deadlock, or permit leaks.
    pub fn resize(&self, target_slots: usize) {
        let target = target_slots.clamp(1, MAX_DIAL_SLOTS);
        let should_drain = {
            let mut s = self.lock();
            s.capacity = target;
            s.in_flight < s.capacity && !s.waiters.is_empty()
        };
        if should_drain {
            self.drain_waiters();
        }
    }

    /// Current concurrent slot limit of this gate.
    pub fn capacity(&self) -> usize {
        self.lock().capacity
    }

    /// The gate's state. Every section under this lock only moves counters and queue entries and
    /// calls nothing that panics, so a poisoned lock holds a whole state: recovering it keeps one
    /// panic elsewhere from failing every later dial.
    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a slot. Dropping this future while it waits takes its entry out of the queue; a slot already
    /// handed to it is dropped with it and passes on to the next waiter (establishmentGate.ts:51-59).
    pub async fn admit(&self, rank: DialRank) -> DialSlot {
        loop {
            let Some(slot) = self.wait_for_slot(rank).await else {
                continue;
            };
            // A waiter that was not scheduled for a whole hold period can receive a slot its timer already freed
            // and handed on; it must not dial on it, so it waits again (review of 2ea09e7fdd7, P2 1).
            if !slot.freed.load(Ordering::Acquire) {
                return slot;
            }
        }
    }

    /// A slot, or `None` when this waiter's queue entry went away without one (it then waits again).
    async fn wait_for_slot(&self, rank: DialRank) -> Option<DialSlot> {
        let (id, rx, should_drain) = {
            let mut s = self.lock();
            if s.in_flight < s.capacity
                && s.live < s.capacity.saturating_mul(2)
                && s.waiters.is_empty()
            {
                let reserved = Self::reserve_locked(&mut s);
                drop(s);
                return Some(self.activate(reserved));
            }
            let (tx, rx) = oneshot::channel();
            let id = s.next_waiter;
            s.next_waiter += 1;
            let at = s
                .waiters
                .iter()
                .position(|(r, _, _)| *r > rank)
                .unwrap_or(s.waiters.len());
            s.waiters.insert(at, (rank, id, tx));
            (id, rx, s.in_flight < s.capacity)
        };
        let queued = Queued { gate: self, id };
        if should_drain {
            self.drain_waiters();
        }
        let slot = rx.await.ok()?;
        std::mem::forget(queued); // handed a slot: its entry is already out of the queue
        Some(slot)
    }

    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.lock().waiters.len()
    }

    /// The most slots ever held at once (for /debug/mesh: "at most 4 dials in flight").
    pub fn max_in_flight(&self) -> usize {
        self.lock().max_in_flight
    }

    pub fn in_flight(&self) -> usize {
        self.lock().in_flight
    }

    /// The next value of the gate's order counter (a dial's connect or failure, for /debug/mesh).
    pub fn tick(&self) -> u64 {
        let mut s = self.lock();
        s.order += 1;
        s.order
    }

    fn reserve_locked(s: &mut GateState) -> ReservedSlot {
        s.in_flight += 1;
        s.live += 1;
        s.max_in_flight = s.max_in_flight.max(s.in_flight);
        s.order += 1;
        ReservedSlot {
            freed: Arc::new(AtomicBool::new(false)),
            granted: s.order,
            released: Arc::new(AtomicU64::new(0)),
        }
    }

    fn activate(&self, reserved: ReservedSlot) -> DialSlot {
        // The hold limit: a remote that never answers delays the queue by 5 s at most (establishmentGate.ts:96-103).
        // The deadline is fixed now: the timer task may first run later than the grant.
        let (gate, flag, at) = (
            self.clone(),
            reserved.freed.clone(),
            reserved.released.clone(),
        );
        let deadline = tokio::time::Instant::now() + self.hold;
        let timer = tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            gate.free(&flag, &at);
        })
        .abort_handle();
        DialSlot {
            gate: self.clone(),
            freed: reserved.freed,
            granted: reserved.granted,
            released: reserved.released,
            timer,
            suppress_drain: false,
        }
    }

    /// Hands available capacity (`capacity - in_flight`) to queued waiters in rank+FIFO order.
    /// Any waiter that dropped before receiving returns its slot cleanly without leaking or underflowing.
    fn drain_waiters(&self) {
        loop {
            let batch: Vec<(oneshot::Sender<DialSlot>, ReservedSlot)> = {
                let mut s = self.lock();
                let mut batch = Vec::new();
                while s.in_flight < s.capacity && s.live < s.capacity.saturating_mul(2) {
                    let Some((_, _, tx)) = s.waiters.pop_front() else {
                        break;
                    };
                    let reserved = Self::reserve_locked(&mut s);
                    batch.push((tx, reserved));
                }
                batch
            };
            if batch.is_empty() {
                return;
            }
            let mut any_failed = false;
            for (tx, reserved) in batch {
                let slot = self.activate(reserved);
                if let Err(mut slot) = tx.send(slot) {
                    slot.suppress_drain = true;
                    any_failed = true;
                    // That waiter gave up between leaving the queue and receiving. Whoever sets the slot's
                    // freed flag first owns freeing it: take it back under a scoped lock before `slot` drops
                    // (its Drop calls `free` which checks `freed` and returns immediately).
                    {
                        let mut s = self.lock();
                        if !slot.freed.swap(true, Ordering::AcqRel) {
                            s.in_flight -= 1;
                            s.order += 1;
                            slot.released.store(s.order, Ordering::Release);
                        }
                    }
                    drop(slot);
                }
            }
            if !any_failed {
                return;
            }
        }
    }

    /// One slot back (once: whoever sets `freed` first, the slot's drop or its hold timer), straight to the next live
    /// waiter if `in_flight < capacity`, or absorbed silently if the gate was shrunk. The flag, the count and the
    /// release's place in the order change under one lock, so a slot seen freed always shows its release (lane D
    /// review of b95bf1705fd).
    fn free(&self, freed: &AtomicBool, released: &AtomicU64) {
        let should_drain = {
            let mut s = self.lock();
            if freed.swap(true, Ordering::AcqRel) {
                return;
            }
            s.in_flight -= 1;
            s.order += 1;
            released.store(s.order, Ordering::Release);
            s.in_flight < s.capacity && !s.waiters.is_empty()
        };
        if should_drain {
            self.drain_waiters();
        }
    }
}

/// A waiter's place while it waits; dropped (the caller gave up) it leaves the queue.
struct Queued<'a> {
    gate: &'a DialGate,
    id: u64,
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        let mut s = self.gate.lock();
        if let Some(at) = s.waiters.iter().position(|(_, id, _)| *id == self.id) {
            s.waiters.remove(at);
        }
    }
}

/// A held dial slot. Dropping it (the dial finished or failed) or the hold limit frees it, whichever comes first.
pub struct DialSlot {
    gate: DialGate,
    freed: Arc<AtomicBool>,
    granted: u64,
    released: Arc<AtomicU64>,
    timer: tokio::task::AbortHandle,
    suppress_drain: bool,
}

impl DialSlot {
    /// The gate's order when this slot was granted.
    pub fn granted(&self) -> u64 {
        self.granted
    }

    /// Where the gate's order will show this slot's release (0 until it is released: on drop, or by the 5 s hold).
    pub fn released(&self) -> Arc<AtomicU64> {
        self.released.clone()
    }
}

impl Drop for DialSlot {
    fn drop(&mut self) {
        self.timer.abort();
        let should_drain = {
            let mut s = self.gate.lock();
            s.live -= 1;
            if !self.freed.swap(true, Ordering::AcqRel) {
                s.in_flight -= 1;
                s.order += 1;
                self.released.store(s.order, Ordering::Release);
            }
            s.in_flight < s.capacity && !s.waiters.is_empty()
        };
        if should_drain && !self.suppress_drain {
            self.gate.drain_waiters();
        }
    }
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "connect_s4_tests.rs"]
mod s4_tests;
