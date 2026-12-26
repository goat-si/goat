//! Serial, off-thread persistence for the remote card projection.
//!
//! One writer thread owns the [RemoteCardCache]. Card changes (snapshots and deltas) go through a bounded queue and
//! never wait on the disk: when one does not fit, its machine is blocked, and no later delta of that machine is
//! queued until one of its snapshots is. The disk then keeps the last cursor it committed, which is behind the
//! dropped change, so a restart resumes from there and the change comes again; a cursor past a lost change is never
//! written. Detach and purge go through a small lifecycle lane that never blocks (callers hold the hub's locks) and
//! is drained before every queued message; each card change carries its machine's purge count from when it was
//! queued, so a change queued before a purge cannot write the machine back after it.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use goat2_mesh::cards::MirrorChange;
use goat2_mesh::remote::CardMirror;
use goat2_thread_store::remote_card_cache::{CacheError, PeerDeltaBatchItem, RemoteCardCache};

use crate::remote_links::REMOTE_CARDS_CAP;

/// Maximum consecutive queued deltas committed in a single SQLite write transaction.
const MAX_DELTA_BATCH: usize = 64;

enum Message {
    /// A card change and its machine's purge count when it was queued.
    Change(MirrorChange, u64),
    /// The lifecycle lane has work.
    Wake,
    Flush(mpsc::SyncSender<()>),
    /// Tests: say the writer took this message, then wait to be released.
    #[cfg(test)]
    Park(mpsc::SyncSender<()>, mpsc::Receiver<()>),
    Stop,
}

/// Card changes the writer may fall behind by (see the module docs for what happens past it).
pub(crate) const WRITER_QUEUE: usize = 4096;

#[derive(Default)]
struct Shared {
    /// Machines whose card change did not fit: their deltas are not queued until a snapshot is.
    blocked: HashSet<String>,
    /// Purges queued per machine.
    purges: HashMap<String, u64>,
    /// Detach and purge, in the order they happened.
    lifecycle: VecDeque<MirrorChange>,
}

pub(crate) struct Writer {
    sender: mpsc::SyncSender<Message>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<JoinHandle<()>>,
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|p| p.into_inner())
}

impl Writer {
    pub(crate) fn start(cache: RemoteCardCache) -> std::io::Result<Arc<Self>> {
        Self::start_with_queue(cache, WRITER_QUEUE)
    }

    fn start_with_queue(cache: RemoteCardCache, queue: usize) -> std::io::Result<Arc<Self>> {
        let (sender, receiver) = mpsc::sync_channel(queue);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let lanes = shared.clone();
        let thread = std::thread::Builder::new()
            .name("remote-card-cache".into())
            .spawn(move || {
                let mut cache = cache;
                let mut untrusted = HashSet::new();
                let mut carry: Option<Message> = None;
                loop {
                    let message = match carry.take() {
                        Some(msg) => msg,
                        None => match receiver.recv() {
                            Ok(msg) => msg,
                            Err(_) => return,
                        },
                    };
                    let lifecycle: Vec<MirrorChange> = lock(&lanes).lifecycle.drain(..).collect();
                    for change in lifecycle {
                        apply(&mut cache, &mut untrusted, change);
                    }
                    match message {
                        Message::Stop => return,
                        Message::Wake => {}
                        Message::Flush(done) => {
                            let _ = done.send(());
                        }
                        #[cfg(test)]
                        Message::Park(parked, release) => {
                            let _ = parked.send(());
                            let _ = release.recv();
                        }
                        Message::Change(change @ MirrorChange::Delta { .. }, purges) => {
                            let mut batch = Vec::with_capacity(MAX_DELTA_BATCH);
                            batch.push((change, purges));
                            while batch.len() < MAX_DELTA_BATCH {
                                if !lock(&lanes).lifecycle.is_empty() {
                                    break;
                                }
                                match receiver.try_recv() {
                                    Ok(Message::Change(
                                        next @ MirrorChange::Delta { .. },
                                        next_purges,
                                    )) => {
                                        batch.push((next, next_purges));
                                    }
                                    Ok(other) => {
                                        carry = Some(other);
                                        break;
                                    }
                                    Err(mpsc::TryRecvError::Empty) => break,
                                    Err(mpsc::TryRecvError::Disconnected) => {
                                        carry = Some(Message::Stop);
                                        break;
                                    }
                                }
                            }
                            apply_delta_batch(&mut cache, &mut untrusted, &lanes, batch);
                        }
                        Message::Change(change, purges) => {
                            let node = match &change {
                                MirrorChange::Snapshot { machine, .. }
                                | MirrorChange::Delta { machine, .. } => machine.node_id.as_str(),
                                MirrorChange::Detached { node_id, .. }
                                | MirrorChange::Purge { node_id } => node_id.as_str(),
                            };
                            // queued before a purge of its machine: the machine is gone on disk
                            if lock(&lanes).purges.get(node).copied().unwrap_or(0) == purges {
                                apply(&mut cache, &mut untrusted, change);
                            }
                        }
                    }
                }
            })?;
        Ok(Arc::new(Self {
            sender,
            shared,
            thread: Some(thread),
        }))
    }

    pub(crate) fn flush(&self) {
        let (tx, rx) = mpsc::sync_channel(1);
        if self.sender.send(Message::Flush(tx)).is_err() || rx.recv().is_err() {
            tracing::warn!("could not flush remote card cache writer");
        }
    }
}

impl CardMirror for Writer {
    fn enqueue(&self, change: MirrorChange) {
        let mut shared = lock(&self.shared);
        let (node, snapshot) = match &change {
            MirrorChange::Snapshot { machine, .. } => (machine.node_id.clone(), true),
            MirrorChange::Delta { machine, .. } => (machine.node_id.clone(), false),
            MirrorChange::Detached { .. } | MirrorChange::Purge { .. } => {
                if let MirrorChange::Purge { node_id } = &change {
                    *shared.purges.entry(node_id.clone()).or_default() += 1;
                    shared.blocked.remove(node_id);
                }
                shared.lifecycle.push_back(change);
                drop(shared);
                // a full queue means the writer is busy and drains the lane before its next message
                if let Err(mpsc::TrySendError::Disconnected(_)) =
                    self.sender.try_send(Message::Wake)
                {
                    tracing::warn!("remote card cache writer stopped; persistence unavailable");
                }
                return;
            }
        };
        if !snapshot && shared.blocked.contains(&node) {
            return;
        }
        let purges = shared.purges.get(&node).copied().unwrap_or(0);
        // queued under the lock: a blocked mark and the queue order never disagree
        match self.sender.try_send(Message::Change(change, purges)) {
            Ok(()) => {
                if snapshot {
                    shared.blocked.remove(&node);
                }
            }
            Err(mpsc::TrySendError::Full(_)) => {
                if shared.blocked.insert(node.clone()) {
                    tracing::warn!(node_id = %node, "remote card cache writer behind: this machine is saved again from its next snapshot");
                }
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                tracing::warn!("remote card cache writer stopped; persistence unavailable");
            }
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Stop);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::warn!("remote card cache writer panicked");
        }
    }
}

fn apply_delta_batch(
    cache: &mut RemoteCardCache,
    untrusted: &mut HashSet<String>,
    lanes: &Mutex<Shared>,
    raw_batch: Vec<(MirrorChange, u64)>,
) {
    let valid: Vec<MirrorChange> = {
        let shared = lock(lanes);
        raw_batch
            .into_iter()
            .filter_map(|(change, purges)| {
                let MirrorChange::Delta { ref machine, .. } = change else {
                    return None;
                };
                if shared.purges.get(&machine.node_id).copied().unwrap_or(0) != purges {
                    return None;
                }
                if untrusted.contains(&machine.node_id) {
                    return None;
                }
                Some(change)
            })
            .collect()
    };
    if valid.is_empty() {
        return;
    }
    let items: Vec<PeerDeltaBatchItem<'_>> = valid
        .iter()
        .filter_map(|change| match change {
            MirrorChange::Delta {
                machine,
                epoch,
                seq,
                cards,
                removals,
            } => Some(PeerDeltaBatchItem {
                node_id: &machine.node_id,
                remote_epoch: epoch.as_str(),
                remote_seq: *seq,
                cards,
                removals,
                name: &machine.name,
                max_cards: REMOTE_CARDS_CAP,
            }),
            _ => None,
        })
        .collect();
    match cache.apply_peer_delta_batch(&items) {
        Ok(failures) => {
            for (node, error) in failures {
                if untrusted.insert(node.clone()) {
                    tracing::warn!(
                        node_id = %node,
                        %error,
                        "remote card cache lost trust; waiting for a snapshot"
                    );
                }
            }
        }
        Err(error) => {
            let mut seen = HashSet::new();
            for item in &items {
                if seen.insert(item.node_id) {
                    invalidate(cache, untrusted, item.node_id, &error);
                }
            }
        }
    }
}

fn apply(cache: &mut RemoteCardCache, untrusted: &mut HashSet<String>, change: MirrorChange) {
    match change {
        MirrorChange::Snapshot {
            machine,
            epoch,
            seq,
            cards,
        } => {
            let node = &machine.node_id;
            let result = cache.replace_peer_snapshot(
                node,
                epoch.as_str(),
                epoch.as_str(),
                seq,
                &cards,
                &machine.name,
                REMOTE_CARDS_CAP,
            );
            if let Err(error) = result {
                invalidate(cache, untrusted, node, &error);
            } else {
                untrusted.remove(node);
            }
        }
        MirrorChange::Delta {
            machine,
            epoch,
            seq,
            cards,
            removals,
        } => {
            let node = &machine.node_id;
            if untrusted.contains(node) {
                return;
            }
            let result = cache.load_machine_cursor(node).and_then(|cursor| {
                let generation = cursor
                    .and_then(|c| c.generation)
                    .filter(|g| !g.is_empty())
                    .ok_or(CacheError::SnapshotRequired)?;
                cache.apply_peer_delta(
                    node,
                    &generation,
                    epoch.as_str(),
                    seq,
                    &cards,
                    &removals,
                    &machine.name,
                    REMOTE_CARDS_CAP,
                )
            });
            if let Err(error) = result {
                invalidate(cache, untrusted, node, &error);
            }
        }
        MirrorChange::Detached { node_id, at_ms } => {
            if let Err(error) = cache.mark_detached(&node_id, at_ms) {
                tracing::warn!(node_id, %error, "could not mark remote card cache detached");
            }
        }
        MirrorChange::Purge { node_id } => {
            untrusted.insert(node_id.clone());
            if let Err(error) = cache.purge_machine(&node_id) {
                tracing::warn!(node_id, %error, "could not purge remote card cache");
            }
        }
    }
}

fn invalidate(
    cache: &mut RemoteCardCache,
    untrusted: &mut HashSet<String>,
    node: &str,
    error: &CacheError,
) {
    if untrusted.insert(node.to_owned()) {
        tracing::warn!(node_id = node, %error, "remote card cache lost trust; waiting for a snapshot");
    }
    if let Err(error) = cache.purge_machine(node) {
        tracing::warn!(node_id = node, %error, "could not purge untrusted remote card cache");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{Epoch, MachineRef};

    fn delta(machine: &MachineRef, seq: u64) -> MirrorChange {
        MirrorChange::Delta {
            machine: machine.clone(),
            epoch: Epoch::new("one"),
            seq,
            cards: vec![],
            removals: vec![],
        }
    }

    fn cursor(path: &std::path::Path) -> Option<u64> {
        RemoteCardCache::open(path)
            .unwrap()
            .load_machine_cursor("node")
            .unwrap()
            .map(|c| c.remote_seq)
    }

    /// Parks the writer with its queue empty; sending on the returned channel releases it.
    fn park(writer: &Writer) -> mpsc::SyncSender<()> {
        let (parked_tx, parked) = mpsc::sync_channel(0);
        let (release, release_rx) = mpsc::sync_channel(1);
        writer
            .sender
            .send(Message::Park(parked_tx, release_rx))
            .unwrap();
        parked.recv().unwrap();
        release
    }

    #[test]
    fn after_a_dropped_change_no_later_delta_moves_the_disk_cursor_until_a_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite");
        let machine = MachineRef {
            node_id: "node".into(),
            name: "name".into(),
        };
        let snapshot = |seq| MirrorChange::Snapshot {
            machine: machine.clone(),
            epoch: Epoch::new("one"),
            seq,
            cards: vec![],
        };
        let writer = Writer::start_with_queue(RemoteCardCache::open(&path).unwrap(), 1).unwrap();
        writer.enqueue(snapshot(4));
        writer.flush();
        assert_eq!(cursor(&path), Some(4));
        // one place: 5 is queued, 6 does not fit and is lost
        let release = park(&writer);
        writer.enqueue(delta(&machine, 5));
        writer.enqueue(delta(&machine, 6));
        release.send(()).unwrap();
        writer.flush();
        assert_eq!(cursor(&path), Some(5));
        // the queue has room again, but 7 would put the cursor past the lost 6: it is never written
        writer.enqueue(delta(&machine, 7));
        writer.flush();
        assert_eq!(
            cursor(&path),
            Some(5),
            "the disk keeps the cursor behind the lost change"
        );
        // a snapshot is trusted again, and deltas after it are saved
        writer.enqueue(snapshot(300));
        // one place: let the writer take the snapshot first, or the delta would not fit and be dropped
        writer.flush();
        writer.enqueue(delta(&machine, 301));
        writer.flush();
        assert_eq!(cursor(&path), Some(301));
    }

    #[test]
    fn a_purge_never_waits_and_a_change_queued_before_it_does_not_write_the_machine_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite");
        let machine = MachineRef {
            node_id: "node".into(),
            name: "name".into(),
        };
        let writer = Writer::start_with_queue(RemoteCardCache::open(&path).unwrap(), 1).unwrap();
        writer.enqueue(MirrorChange::Snapshot {
            machine: machine.clone(),
            epoch: Epoch::new("one"),
            seq: 4,
            cards: vec![],
        });
        writer.flush();
        let release = park(&writer);
        writer.enqueue(delta(&machine, 5));
        // the queue is full and the writer parked: a waiting send would hang this test here
        writer.enqueue(MirrorChange::Detached {
            node_id: "node".into(),
            at_ms: 1,
        });
        writer.enqueue(MirrorChange::Purge {
            node_id: "node".into(),
        });
        release.send(()).unwrap();
        writer.flush();
        assert_eq!(cursor(&path), None);
    }

    #[test]
    fn stale_stream_is_purged_and_ignored_until_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite");
        let writer = Writer::start(RemoteCardCache::open(&path).unwrap()).unwrap();
        let machine = MachineRef {
            node_id: "node".into(),
            name: "name".into(),
        };
        writer.enqueue(MirrorChange::Snapshot {
            machine: machine.clone(),
            epoch: Epoch::new("one"),
            seq: 4,
            cards: vec![],
        });
        writer.enqueue(MirrorChange::Delta {
            machine: machine.clone(),
            epoch: Epoch::new("two"),
            seq: 5,
            cards: vec![],
            removals: vec![],
        });
        writer.enqueue(MirrorChange::Delta {
            machine: machine.clone(),
            epoch: Epoch::new("one"),
            seq: 6,
            cards: vec![],
            removals: vec![],
        });
        writer.flush();
        assert!(
            RemoteCardCache::open(&path)
                .unwrap()
                .load_machine_cursor("node")
                .unwrap()
                .is_none()
        );
        writer.enqueue(MirrorChange::Snapshot {
            machine: machine.clone(),
            epoch: Epoch::new("two"),
            seq: 8,
            cards: vec![],
        });
        writer.flush();
        assert_eq!(
            RemoteCardCache::open(&path)
                .unwrap()
                .load_machine_cursor("node")
                .unwrap()
                .unwrap()
                .remote_seq,
            8
        );
        writer.enqueue(MirrorChange::Delta {
            machine,
            epoch: Epoch::new("two"),
            seq: 7,
            cards: vec![],
            removals: vec![],
        });
        writer.flush();
        assert!(
            RemoteCardCache::open(&path)
                .unwrap()
                .load_machine_cursor("node")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn batched_deltas_commit_healthy_machines_and_isolate_stale_machine_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("batch.sqlite");
        let writer = Writer::start(RemoteCardCache::open(&path).unwrap()).unwrap();
        let healthy = MachineRef {
            node_id: "healthy".into(),
            name: "Healthy".into(),
        };
        let failing = MachineRef {
            node_id: "failing".into(),
            name: "Failing".into(),
        };
        for m in [&healthy, &failing] {
            writer.enqueue(MirrorChange::Snapshot {
                machine: m.clone(),
                epoch: Epoch::new("one"),
                seq: 1,
                cards: vec![],
            });
        }
        writer.flush();

        // Park writer so a burst of deltas across both machines drains into one batch.
        let release = park(&writer);
        writer.enqueue(delta(&healthy, 2));
        writer.enqueue(delta(&failing, 2));
        // Wrong epoch for `failing`, followed by a valid-looking seq 4 for `failing` (must NOT advance!)
        writer.enqueue(MirrorChange::Delta {
            machine: failing.clone(),
            epoch: Epoch::new("wrong"),
            seq: 3,
            cards: vec![],
            removals: vec![],
        });
        writer.enqueue(delta(&failing, 4));
        writer.enqueue(delta(&healthy, 3));
        release.send(()).unwrap();
        writer.flush();

        let reopened = RemoteCardCache::open(&path).unwrap();
        assert_eq!(
            reopened
                .load_machine_cursor("healthy")
                .unwrap()
                .unwrap()
                .remote_seq,
            3
        );
        assert!(
            reopened.load_machine_cursor("failing").unwrap().is_none(),
            "failing machine must be purged and later same-batch deltas ignored"
        );
    }
}
