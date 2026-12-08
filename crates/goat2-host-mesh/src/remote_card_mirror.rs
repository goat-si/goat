//! Serial, off-thread persistence for the remote card projection.
use std::collections::HashSet;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use goat2_mesh::cards::MirrorChange;
use goat2_mesh::remote::CardMirror;
use goat2_thread_store::remote_card_cache::{CacheError, RemoteCardCache};

use crate::remote_links::REMOTE_CARDS_CAP;

enum Message {
    Change(MirrorChange),
    Flush(mpsc::SyncSender<()>),
    Stop,
}

/// Card changes the writer may fall behind by. Past it a machine's card change is dropped and the machine's cache
/// rows are purged until its next snapshot (a restart then replays it), so a slow disk never grows memory.
pub(crate) const WRITER_QUEUE: usize = 4096;

pub(crate) struct Writer {
    sender: mpsc::SyncSender<Message>,
    /// Machines whose card change did not fit in the queue.
    overflowed: Arc<Mutex<HashSet<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub(crate) fn start(cache: RemoteCardCache) -> std::io::Result<Arc<Self>> {
        Self::start_with_queue(cache, WRITER_QUEUE)
    }

    fn start_with_queue(cache: RemoteCardCache, queue: usize) -> std::io::Result<Arc<Self>> {
        let (sender, receiver) = mpsc::sync_channel(queue);
        let overflowed = Arc::new(Mutex::new(HashSet::<String>::new()));
        let lost = overflowed.clone();
        let thread = std::thread::Builder::new()
            .name("remote-card-cache".into())
            .spawn(move || {
                let mut cache = cache;
                let mut untrusted = HashSet::new();
                while let Ok(message) = receiver.recv() {
                    let batch = std::iter::once(message).chain(receiver.try_iter());
                    for message in batch {
                        match message {
                            Message::Stop => return,
                            Message::Flush(done) => {
                                let _ = done.send(());
                            }
                            Message::Change(change) => apply(&mut cache, &mut untrusted, change),
                        }
                    }
                    // A machine that lost a change is behind on disk: purge it until its next snapshot.
                    let lost: Vec<String> = lost
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .drain()
                        .collect();
                    for node in lost {
                        invalidate(
                            &mut cache,
                            &mut untrusted,
                            &node,
                            &CacheError::SnapshotRequired,
                        );
                    }
                }
            })?;
        Ok(Arc::new(Self {
            sender,
            overflowed,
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
        let node = match &change {
            // card changes never wait on the disk: one that does not fit marks its machine
            MirrorChange::Snapshot { machine, .. } | MirrorChange::Delta { machine, .. } => {
                Some(machine.node_id.clone())
            }
            // detach and purge are rare and must not be lost: they wait for room
            MirrorChange::Detached { .. } | MirrorChange::Purge { .. } => None,
        };
        let sent = match node {
            Some(node) => match self.sender.try_send(Message::Change(change)) {
                Err(mpsc::TrySendError::Full(_)) => {
                    let mut lost = self.overflowed.lock().unwrap_or_else(|p| p.into_inner());
                    if lost.insert(node.clone()) {
                        tracing::warn!(node_id = %node, "remote card cache writer behind: this machine waits for its next snapshot");
                    }
                    true
                }
                other => other.is_ok(),
            },
            None => self.sender.send(Message::Change(change)).is_ok(),
        };
        if !sent {
            tracing::warn!("remote card cache writer stopped; persistence unavailable");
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

fn apply(cache: &mut RemoteCardCache, untrusted: &mut HashSet<String>, change: MirrorChange) {
    match change {
        MirrorChange::Snapshot {
            machine,
            epoch,
            seq,
            cards,
        } => {
            let node = &machine.node_id;
            let result = cache
                .atomic_replace_machine_with_generation(
                    node,
                    epoch.as_str(),
                    epoch.as_str(),
                    seq,
                    &cards,
                )
                .and_then(|_| cache.set_machine_name(node, &machine.name))
                .and_then(|_| cache.evict_lru_cards(node, REMOTE_CARDS_CAP).map(|_| ()));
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
            let result = cache
                .load_machine_cursor(node)
                .and_then(|cursor| {
                    let generation = cursor
                        .and_then(|c| c.generation)
                        .filter(|g| !g.is_empty())
                        .ok_or(CacheError::SnapshotRequired)?;
                    cache.apply_delta(node, &generation, epoch.as_str(), seq, &cards, &removals)
                })
                .and_then(|_| cache.set_machine_name(node, &machine.name))
                .and_then(|_| cache.evict_lru_cards(node, REMOTE_CARDS_CAP).map(|_| ()));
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

    #[test]
    fn a_full_queue_drops_card_changes_and_purges_that_machine_until_its_next_snapshot() {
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
        let cursor = |path: &std::path::Path| {
            RemoteCardCache::open(path)
                .unwrap()
                .load_machine_cursor("node")
                .unwrap()
        };
        assert_eq!(cursor(&path).unwrap().remote_seq, 4);
        // park the writer on a flush nobody answers yet, so the one-place queue fills deterministically
        let (parked, release) = mpsc::sync_channel(0);
        writer.sender.send(Message::Flush(parked)).unwrap();
        // a burst larger than the queue: bounded memory, the machine is purged rather than left half written
        for seq in 5..20 {
            writer.enqueue(MirrorChange::Delta {
                machine: machine.clone(),
                epoch: Epoch::new("one"),
                seq,
                cards: vec![],
                removals: vec![],
            });
        }
        assert!(writer.overflowed.lock().unwrap().contains("node"));
        release.recv().unwrap();
        writer.flush();
        assert!(cursor(&path).is_none());
        // the next snapshot is trusted again
        writer.enqueue(snapshot(300));
        writer.flush();
        assert_eq!(cursor(&path).unwrap().remote_seq, 300);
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
}
