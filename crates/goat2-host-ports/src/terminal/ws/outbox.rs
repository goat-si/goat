//! The bounded queue of terminal output one connection holds for its socket.
//!
//! Every subscription has its own FIFO, so its frames never change order: a snapshot, the output after
//! it, resizes and the final exit arrive as the stream sent them. Between subscriptions the frame at
//! the head of each FIFO decides whose turn it is. Small frames (typing echoes) are the live lane,
//! large ones (history replays, a burst of a noisy program) the bulk lane; live goes first, and every
//! [LIVE_PER_BULK] live frames one bulk frame passes, so neither lane starves. Inside a lane the
//! subscriptions take turns.
//!
//! Each frame is charged when it is queued, to its subscription and to its lane, and freed when it is
//! taken or its subscription ends. A sender without room waits, in order, and catches up from the
//! attach buffer later: nothing is dropped here.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

use crate::ws::{TaggedTerminal, TerminalOutFrame};

/// Largest output that counts as live.
pub const LIVE_FRAME_MAX_BYTES: usize = 8 << 10;
pub const LIVE_POOL_MAX_BYTES: usize = 512 << 10;
pub const LIVE_POOL_MAX_FRAMES: usize = 256;
pub const BULK_POOL_MAX_BYTES: usize = 2 << 20;
pub const BULK_POOL_MAX_FRAMES: usize = 64;
/// One subscription's share: it cannot fill the live lane and delay another terminal's echo.
pub const SUBSCRIPTION_MAX_BYTES: usize = 256 << 10;
pub const SUBSCRIPTION_MAX_FRAMES: usize = 64;
/// Live frames written for each waiting bulk frame.
const LIVE_PER_BULK: u8 = 4;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub live: (usize, usize),
    pub bulk: (usize, usize),
    pub subscription: (usize, usize),
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            live: (LIVE_POOL_MAX_BYTES, LIVE_POOL_MAX_FRAMES),
            bulk: (BULK_POOL_MAX_BYTES, BULK_POOL_MAX_FRAMES),
            subscription: (SUBSCRIPTION_MAX_BYTES, SUBSCRIPTION_MAX_FRAMES),
        }
    }
}

/// Room for frames, in bytes and in frames. Waiters are served in order, and a waiter that is dropped
/// gives its place back.
struct Room {
    bytes: Arc<Semaphore>,
    frames: Arc<Semaphore>,
    max_bytes: usize,
}

impl Room {
    fn new((bytes, frames): (usize, usize)) -> Self {
        Self {
            bytes: Arc::new(Semaphore::new(bytes)),
            frames: Arc::new(Semaphore::new(frames)),
            max_bytes: bytes,
        }
    }

    /// Waits for room; None once the connection ended. A frame above the whole limit waits for all of it.
    async fn take(&self, bytes: usize) -> Option<[OwnedSemaphorePermit; 2]> {
        let bytes = u32::try_from(bytes.clamp(1, self.max_bytes)).unwrap_or(u32::MAX);
        let bytes = self.bytes.clone().acquire_many_owned(bytes).await.ok()?;
        let frame = self.frames.clone().acquire_owned().await.ok()?;
        Some([bytes, frame])
    }

    fn close(&self) {
        self.bytes.close();
        self.frames.close();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Live,
    Bulk,
}

struct Queued {
    frame: TaggedTerminal,
    lane: Lane,
    _room: [[OwnedSemaphorePermit; 2]; 2],
}

#[derive(Default)]
struct Queues {
    subscriptions: HashMap<u64, VecDeque<Queued>>,
    /// Subscriptions with something queued, each once, in the lane of its head frame.
    live: VecDeque<u64>,
    bulk: VecDeque<u64>,
    /// Live frames taken since the last bulk frame while one waited.
    live_run: u8,
}

impl Queues {
    fn turns(&mut self, lane: Lane) -> &mut VecDeque<u64> {
        match lane {
            Lane::Live => &mut self.live,
            Lane::Bulk => &mut self.bulk,
        }
    }

    fn push(&mut self, key: u64, queued: Queued) {
        let lane = queued.lane;
        let queue = self.subscriptions.entry(key).or_default();
        queue.push_back(queued);
        if queue.len() == 1 {
            self.turns(lane).push_back(key);
        }
    }

    fn pop(&mut self) -> Option<TaggedTerminal> {
        loop {
            let lane = match (self.live.is_empty(), self.bulk.is_empty()) {
                (true, true) => return None,
                (true, false) => Lane::Bulk,
                (false, true) => Lane::Live,
                (false, false) if self.live_run < LIVE_PER_BULK => Lane::Live,
                (false, false) => Lane::Bulk,
            };
            self.live_run = match lane {
                Lane::Live if !self.bulk.is_empty() => self.live_run + 1,
                _ => 0,
            };
            let Some(key) = self.turns(lane).pop_front() else {
                continue;
            };
            let Some(queue) = self.subscriptions.get_mut(&key) else {
                continue;
            };
            let head = queue.pop_front();
            // An ended subscription's queue goes at once, with the room it held.
            let ended = head
                .as_ref()
                .and_then(|q| q.frame.1.as_ref())
                .is_some_and(|live| !live.load(Ordering::SeqCst));
            match queue.front().map(|next| next.lane).filter(|_| !ended) {
                Some(next) => self.turns(next).push_back(key),
                None => {
                    self.subscriptions.remove(&key);
                }
            }
            if let Some(queued) = head
                && !ended
            {
                return Some(queued.frame);
            }
        }
    }
}

struct Shared {
    queues: Mutex<Queues>,
    ready: Notify,
    live: Room,
    bulk: Room,
    subscription: (usize, usize),
    closed: AtomicBool,
    next_key: AtomicU64,
    handles: AtomicUsize,
    /// The largest output chunk a stream should read for one frame.
    chunk: AtomicUsize,
}

impl Shared {
    fn queues(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Counts who can still send, so [Receiver::recv] ends when nobody can.
struct Handle(Arc<Shared>);

impl Handle {
    fn new(shared: Arc<Shared>) -> Self {
        shared.handles.fetch_add(1, Ordering::AcqRel);
        Self(shared)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if self.0.handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.ready.notify_one();
        }
    }
}

/// The connection's side that opens subscriptions.
pub struct Outbox(Handle);

impl Outbox {
    pub fn subscription(&self) -> Sender {
        let shared = self.0.0.clone();
        Sender {
            key: shared.next_key.fetch_add(1, Ordering::Relaxed),
            room: Room::new(shared.subscription),
            shared: Handle::new(shared),
        }
    }
}

/// One subscription's side. Its frames leave in the order they were sent.
pub struct Sender {
    key: u64,
    room: Room,
    shared: Handle,
}

impl Sender {
    /// Queues a frame once there is room; false when the connection ended.
    pub async fn send(&self, frame: TaggedTerminal) -> bool {
        let shared = &self.shared.0;
        let (lane, bytes) = match &frame.0 {
            TerminalOutFrame::Output { data, .. } if data.len() > LIVE_FRAME_MAX_BYTES => {
                (Lane::Bulk, data.len())
            }
            TerminalOutFrame::Output { data, .. } => (Lane::Live, data.len()),
            TerminalOutFrame::Json(value) => (Lane::Live, value.to_string().len()),
        };
        let pool = match lane {
            Lane::Live => &shared.live,
            Lane::Bulk => &shared.bulk,
        };
        let Some(own) = self.room.take(bytes).await else {
            return false;
        };
        let Some(pooled) = pool.take(bytes).await else {
            return false;
        };
        {
            let mut queues = shared.queues();
            if self.is_closed() {
                return false;
            }
            queues.push(
                self.key,
                Queued {
                    frame,
                    lane,
                    _room: [own, pooled],
                },
            );
        }
        shared.ready.notify_one();
        true
    }

    /// The connection ended: nothing sent from now on arrives.
    pub fn is_closed(&self) -> bool {
        self.shared.0.closed.load(Ordering::Acquire)
    }

    /// The largest output to read for one frame now ([Receiver::set_chunk]).
    pub fn chunk(&self) -> usize {
        self.shared.0.chunk.load(Ordering::Relaxed)
    }
}

/// The socket writer's side.
pub struct Receiver {
    shared: Arc<Shared>,
    /// What is left of a frame that was above the size asked for, and frames put back: always next.
    rest: VecDeque<TaggedTerminal>,
}

impl Receiver {
    /// The next frame, or None when nobody can send any more. Output above `max_data` bytes comes in
    /// parts. Safe to drop while it waits: a frame is only taken when it is returned.
    pub async fn recv(&mut self, max_data: usize) -> Option<TaggedTerminal> {
        loop {
            let next = match self.rest.pop_front() {
                Some(rest) => Some(rest),
                None => self.shared.queues().pop(),
            };
            if let Some((frame, live)) = next {
                let (frame, rest) = split_output(frame, max_data);
                if let Some(rest) = rest {
                    self.rest.push_front((rest, live.clone()));
                }
                return Some((frame, live));
            }
            if self.shared.handles.load(Ordering::Acquire) == 0 {
                return None;
            }
            self.shared.ready.notified().await;
        }
    }

    /// Returns a frame that was not written: it is the next one again.
    pub fn put_back(&mut self, frame: TaggedTerminal) {
        self.rest.push_front(frame);
    }

    /// Frames queued now, across all subscriptions.
    pub fn len(&self) -> usize {
        let queued: usize = self
            .shared
            .queues()
            .subscriptions
            .values()
            .map(VecDeque::len)
            .sum();
        queued + self.rest.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Streams read at most this much for one frame from now on.
    pub fn set_chunk(&self, bytes: usize) {
        self.shared.chunk.store(bytes.max(1), Ordering::Relaxed);
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let queues = {
            let mut queues = self.shared.queues();
            self.shared.closed.store(true, Ordering::Release);
            std::mem::take(&mut *queues)
        };
        self.shared.live.close();
        self.shared.bulk.close();
        // Frees the room of queued frames: a sender waiting for it goes on and finds the lane closed.
        drop(queues);
    }
}

/// Cuts output that is longer than `max` bytes, at a character boundary. The first part keeps `gap` and
/// `reset`, and each part's position is the position after it.
pub fn split_output(
    frame: TerminalOutFrame,
    max: usize,
) -> (TerminalOutFrame, Option<TerminalOutFrame>) {
    match frame {
        TerminalOutFrame::Output {
            sub_id,
            terminal_id,
            epoch,
            position,
            seq,
            gap,
            reset,
            mut data,
        } if data.len() > max.max(1) => {
            let max = max.max(1);
            let is_boundary = |at: &usize| data[*at] & 0xc0 != 0x80;
            let cut = (max.saturating_sub(3).max(1)..=max)
                .rev()
                .find(is_boundary)
                .unwrap_or(max);
            let tail = data.split_off(cut);
            let first = TerminalOutFrame::Output {
                sub_id: sub_id.clone(),
                terminal_id: terminal_id.clone(),
                epoch,
                position: position.saturating_sub(tail.len() as u64),
                seq,
                gap,
                reset,
                data,
            };
            let rest = TerminalOutFrame::Output {
                sub_id,
                terminal_id,
                epoch,
                position,
                seq,
                gap: false,
                reset: false,
                data: tail,
            };
            (first, Some(rest))
        }
        frame => (frame, None),
    }
}

/// A connection's terminal output queue.
pub fn outbox(limits: Limits) -> (Outbox, Receiver) {
    let shared = Arc::new(Shared {
        queues: Mutex::default(),
        ready: Notify::new(),
        live: Room::new(limits.live),
        bulk: Room::new(limits.bulk),
        subscription: limits.subscription,
        closed: AtomicBool::new(false),
        next_key: AtomicU64::new(0),
        handles: AtomicUsize::new(0),
        chunk: AtomicUsize::new(super::REPLAY_CHUNK),
    });
    (
        Outbox(Handle::new(shared.clone())),
        Receiver {
            shared,
            rest: VecDeque::new(),
        },
    )
}

#[cfg(test)]
mod tests;
