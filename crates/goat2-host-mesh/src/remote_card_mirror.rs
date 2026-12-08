//! Serial, off-thread persistence for the remote card projection.
use std::collections::HashSet;
use std::sync::{Arc, mpsc};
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

pub(crate) struct Writer {
    sender: mpsc::Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub(crate) fn start(cache: RemoteCardCache) -> std::io::Result<Arc<Self>> {
        let (sender, receiver) = mpsc::channel();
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
                }
            })?;
        Ok(Arc::new(Self {
            sender,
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
        if self.sender.send(Message::Change(change)).is_err() {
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
