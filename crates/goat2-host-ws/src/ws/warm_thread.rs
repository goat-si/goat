//! Warm thread streams: one dialed, hello-checked `/mesh/thread` stream kept ready per remote machine a UI shows.
//!
//! A Pen stream costs about 1 s over the relay before its first byte (docs/lanes/remote-open-latency.md), so every
//! click on a thread of another machine waited that long. GOAT 1 kept one connected lease per environment (v1
//! packages/client-runtime/src/connection/connectedLease.ts:17-32 @ 44c43caeaa1) and every subscription rode on it.
//! Here a machine that a UI connection holds at focus or visible interest (the sidebar holds up to 8 fleet machines
//! visible), or whose thread was opened in the last [KEEP_AFTER_USE], keeps one spare stream: the next open takes it
//! (one round trip to the owner) and the next spare is dialed behind it. A spare answers the owner's pings while it
//! waits, is handed out only while the device is still bound to the Pen node it was dialed on, and is closed when
//! nothing wants its machine any more.
use super::peer_open::{CapableStream, open_capable};
use crate::mcp::remote_dispatch::PeerDialer;
use crate::ws::peer::{MESH_CAP_UI_THREAD_VIEW, PEER_THREAD_PATH};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::MachineRef;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

/// Machines kept warm at once (the sidebar holds at most 8 fleet machines visible, fleetInterest.ts).
const MAX_WARM: usize = 8;
/// How long a machine stays warm after one of its threads was opened.
const KEEP_AFTER_USE: Duration = Duration::from_secs(600);
/// Wait before dialing a machine again after a failed dial or a spare that died.
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(30);
/// A spare that heard nothing from its owner for this long (the owner pings every 30 s) is not handed out.
const SILENT_LIMIT: Duration = Duration::from_secs(75);
/// How often an idle spare checks that its machine is still wanted.
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// A dial gives up after this.
const DIAL_WAIT: Duration = Duration::from_secs(10);
/// A dial that is not ready this long after it began may run on a path that is gone: whoever waits for it dials too,
/// beside it (over the relay a dial takes about 1.1 s, a cold one 3 s and more).
const LONE_DIAL_WAIT: Duration = Duration::from_secs(2);

type Key = (usize, String);
type Reply = oneshot::Sender<Option<CapableStream>>;

enum Slot {
    Empty,
    /// A dial is in flight. It serves one taker, who waits for it; any other opens its own stream at once.
    Filling {
        waiter: Option<Reply>,
        since: Instant,
    },
    /// A ready spare, held by its keeper task until asked for.
    Ready(oneshot::Sender<Reply>),
}

struct Entry {
    // Holds the dialer's allocation, so its address (part of the key) is never reused while the entry exists.
    dialer: Weak<dyn PeerDialer>,
    machine: MachineRef,
    conns: HashSet<u64>,
    used_until: Option<Instant>,
    retry_at: Option<Instant>,
    slot: Slot,
    /// Bumped whenever the slot is replaced, so a finished dial or keeper never touches a newer slot.
    generation: u64,
}

impl Entry {
    fn wanted(&self, now: Instant) -> bool {
        !self.conns.is_empty() || self.used_until.is_some_and(|until| until > now)
    }
}

static POOL: LazyLock<Mutex<HashMap<Key, Entry>>> = LazyLock::new(Default::default);

fn pool() -> MutexGuard<'static, HashMap<Key, Entry>> {
    POOL.lock().unwrap_or_else(|p| p.into_inner())
}

fn key(dialer: &Arc<dyn PeerDialer>, machine: &MachineRef) -> Key {
    (
        Arc::as_ptr(dialer) as *const () as usize,
        machine.node_id.clone(),
    )
}

/// The Pen node `machine`'s device is bound to now; a dialer that cannot say gets no spares.
pub(super) fn bound_node(dialer: &dyn PeerDialer, machine: &MachineRef) -> Option<String> {
    dialer.resolve_ui_device(&machine.node_id)
}

fn entry<'a>(
    map: &'a mut HashMap<Key, Entry>,
    key: &Key,
    dialer: &Arc<dyn PeerDialer>,
    machine: &MachineRef,
) -> &'a mut Entry {
    map.entry(key.clone()).or_insert_with(|| Entry {
        dialer: Arc::downgrade(dialer),
        machine: machine.clone(),
        conns: HashSet::new(),
        used_until: None,
        retry_at: None,
        slot: Slot::Empty,
        generation: 0,
    })
}

/// A UI connection's interest in a machine changed: `warm` for focus or visible.
pub(super) fn hold(dialer: &Arc<dyn PeerDialer>, conn: u64, machine: &MachineRef, warm: bool) {
    let key = key(dialer, machine);
    let mut map = pool();
    if !warm && !map.contains_key(&key) {
        return;
    }
    let e = entry(&mut map, &key, dialer, machine);
    if warm {
        e.conns.insert(conn);
    } else {
        e.conns.remove(&conn);
    }
    settle_all(&mut map);
}

/// A UI connection closed: it holds no machine any more.
pub(super) fn release_conn(conn: u64) {
    let mut map = pool();
    let mut released = false;
    for e in map.values_mut() {
        released |= e.conns.remove(&conn);
    }
    if released {
        settle_all(&mut map);
    }
}

enum Pending {
    /// The dial in flight and when it began.
    Dial(oneshot::Receiver<Option<CapableStream>>, Instant),
    Spare(oneshot::Sender<Reply>),
}

/// Takes the machine's spare stream, keeps the machine warm for [KEEP_AFTER_USE] and starts the next spare. A dial
/// already in flight is waited for, unless another taker waits for it, and from [LONE_DIAL_WAIT] on a second one runs
/// beside it. None: open a stream the usual way.
pub(super) async fn take(
    dialer: &Arc<dyn PeerDialer>,
    machine: &MachineRef,
) -> Option<CapableStream> {
    bound_node(&**dialer, machine)?;
    let key = key(dialer, machine);
    let pending = {
        let mut map = pool();
        let e = entry(&mut map, &key, dialer, machine);
        e.used_until = Some(Instant::now() + KEEP_AFTER_USE);
        let pending = match std::mem::replace(&mut e.slot, Slot::Empty) {
            Slot::Empty => None,
            Slot::Filling { waiter, since } => {
                // A waiter whose open ended does not count.
                let (waiter, pending) = match waiter.filter(|w| !w.is_closed()) {
                    Some(waiter) => (waiter, None),
                    None => {
                        let (tx, rx) = oneshot::channel();
                        (tx, Some(Pending::Dial(rx, since)))
                    }
                };
                e.slot = Slot::Filling {
                    waiter: Some(waiter),
                    since,
                };
                pending
            }
            Slot::Ready(keeper) => {
                e.generation += 1;
                Some(Pending::Spare(keeper))
            }
        };
        // Dials the next spare now, unless one is already on its way.
        settle_all(&mut map);
        pending
    };
    let stream = match pending? {
        Pending::Dial(mut rx, since) => tokio::select! {
            biased;
            dialed = &mut rx => dialed.ok().flatten(),
            () = tokio::time::sleep_until(since + LONE_DIAL_WAIT) => {
                first_of(rx, dial(&**dialer, machine, since + DIAL_WAIT)).await
            }
        },
        Pending::Spare(keeper) => {
            let (tx, rx) = oneshot::channel();
            keeper.send(tx).ok()?;
            rx.await.ok().flatten()
        }
    }?;
    // Only while the device is still bound to the Pen node the spare was dialed on.
    (bound_node(&**dialer, machine).as_deref() == Some(stream.peer_node_id.as_str()))
        .then_some(stream)
}

/// The stream of the pool's dial or of the taker's own, whichever is there first; None when neither comes. A pool dial
/// that nobody waits for any more goes on, and its stream becomes the spare.
async fn first_of(
    mut pooled: oneshot::Receiver<Option<CapableStream>>,
    own: impl Future<Output = Option<CapableStream>>,
) -> Option<CapableStream> {
    let mut own = pin!(own);
    tokio::select! {
        biased;
        dialed = &mut pooled => match dialed.ok().flatten() {
            Some(stream) => Some(stream),
            None => own.await,
        },
        dialed = &mut own => match dialed {
            Some(stream) => Some(stream),
            None => pooled.await.ok().flatten(),
        },
    }
}

/// Dials a thread stream to `machine`, given up at `until`.
async fn dial(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    until: Instant,
) -> Option<CapableStream> {
    let open = open_capable(dialer, machine, PEER_THREAD_PATH, MESH_CAP_UI_THREAD_VIEW);
    tokio::time::timeout_at(until, open).await.ok()?.ok()
}

/// Brings every entry in line with what is wanted (a spare closed or removed frees room for a machine turned away
/// at [MAX_WARM]).
fn settle_all(map: &mut HashMap<Key, Entry>) {
    let keys: Vec<Key> = map.keys().cloned().collect();
    for key in keys {
        settle(map, &key);
    }
}

/// Settles the pool again once a failed machine may be dialed again.
fn settle_after(wait: Duration) {
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        settle_all(&mut pool());
    });
}

/// Brings one entry in line with what is wanted: closes an unwanted spare, dials a missing one.
fn settle(map: &mut HashMap<Key, Entry>, key: &Key) {
    let now = Instant::now();
    let warm = map
        .values()
        .filter(|e| !matches!(e.slot, Slot::Empty))
        .count();
    let Some(e) = map.get_mut(key) else { return };
    let Some(dialer) = e.dialer.upgrade() else {
        map.remove(key);
        return;
    };
    if !e.wanted(now) {
        if matches!(e.slot, Slot::Ready(_)) {
            // Dropping the keeper's sender closes the spare.
            e.slot = Slot::Empty;
            e.generation += 1;
        }
        if matches!(e.slot, Slot::Empty) {
            map.remove(key);
        }
        return;
    }
    if !matches!(e.slot, Slot::Empty) || e.retry_at.is_some_and(|at| at > now) || warm >= MAX_WARM {
        return;
    }
    // Kept while the device is not resolved yet (the UI sends an unchanged interest only once): look again later.
    if bound_node(&*dialer, &e.machine).is_none() {
        e.retry_at = Some(now + RETRY_AFTER_FAILURE);
        settle_after(RETRY_AFTER_FAILURE);
        return;
    }
    e.generation += 1;
    e.slot = Slot::Filling {
        waiter: None,
        since: now,
    };
    tokio::spawn(fill(dialer, e.machine.clone(), key.clone(), e.generation));
}

async fn fill(dialer: Arc<dyn PeerDialer>, machine: MachineRef, key: Key, generation: u64) {
    let opened = dial(&*dialer, &machine, Instant::now() + DIAL_WAIT).await;
    drop(dialer);
    let mut map = pool();
    let Some(e) = map.get_mut(&key) else { return };
    if e.generation != generation {
        return;
    }
    let Slot::Filling { waiter, .. } = std::mem::replace(&mut e.slot, Slot::Empty) else {
        return;
    };
    e.retry_at = opened
        .is_none()
        .then(|| Instant::now() + RETRY_AFTER_FAILURE);
    if opened.is_none() {
        settle_after(RETRY_AFTER_FAILURE);
    }
    // A taker still waiting gets the stream, or hears that there is none. Otherwise it becomes the spare.
    let kept = match waiter {
        Some(waiter) => waiter.send(opened).err().flatten(),
        None => opened,
    };
    if let Some(stream) = kept
        && e.wanted(Instant::now())
    {
        let (tx, rx) = oneshot::channel();
        e.generation += 1;
        e.slot = Slot::Ready(tx);
        tokio::spawn(keep(stream, rx, key.clone(), e.generation));
    }
    settle_all(&mut map);
}

/// Holds a spare: answers the owner's pings until a taker asks for it, it dies, or its machine is unwanted.
async fn keep(
    mut stream: CapableStream,
    mut asked: oneshot::Receiver<Reply>,
    key: Key,
    generation: u64,
) {
    let mut heard = Instant::now();
    let mut check = tokio::time::interval_at(Instant::now() + CHECK_EVERY, CHECK_EVERY);
    let taker = loop {
        tokio::select! {
            reply = &mut asked => break reply.ok(),
            incoming = stream.socket.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    heard = Instant::now();
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { break None };
                    if value.get("type").and_then(|v| v.as_str()) != Some("ping") { break None; }
                    let at = value.get("at").and_then(|v| v.as_str()).unwrap_or("");
                    let pong = serde_json::json!({"type": "pong", "at": at}).to_string();
                    // A taker does not wait for a spare that stopped taking bytes: it gets the stream as it is. The
                    // rest of the pong stays queued on the socket and goes out ahead of what the taker sends.
                    let sent = tokio::select! {
                        biased;
                        sent = tokio::time::timeout(Duration::from_secs(10), stream.socket.send(Message::Text(pong.into()))) => sent,
                        reply = &mut asked => break reply.ok(),
                    };
                    if !matches!(sent, Ok(Ok(()))) { break None; }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => heard = Instant::now(),
                _ => break None,
            },
            _ = check.tick() => {
                // Also gone when its dialer was replaced or dropped (Pen restarted, host shutting down).
                let wanted = pool().get(&key).is_some_and(|e| e.generation == generation && e.wanted(Instant::now()) && e.dialer.strong_count() > 0);
                // A spare its owner stopped pinging is dead even if the socket did not say so: free its slot.
                if !wanted || heard.elapsed() >= SILENT_LIMIT { break None; }
            }
        }
    };
    match taker {
        Some(reply) => {
            let _ = reply.send((heard.elapsed() < SILENT_LIMIT).then_some(stream));
        }
        None => {
            let mut map = pool();
            if let Some(e) = map.get_mut(&key)
                && e.generation == generation
            {
                e.slot = Slot::Empty;
                e.generation += 1;
                e.retry_at = Some(Instant::now() + RETRY_AFTER_FAILURE);
                settle_after(RETRY_AFTER_FAILURE);
            }
            settle_all(&mut map);
        }
    }
}

#[cfg(test)]
#[path = "warm_thread_tests.rs"]
mod tests;
