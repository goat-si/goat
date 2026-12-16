//! In-memory log store and the state-machine store.
//!
//! Shapes adapted from openraft 0.10.1 `examples/log-mem/src/log_store.rs` and
//! `examples/sm-mem/src/lib.rs` (MIT/Apache-2.0). [`MemLogStore`] serves tests; the host uses
//! [`crate::disk::DiskLogStore`]. The state machine stays in memory; opened on a control folder
//! it writes each snapshot there and starts from the newest one, then openraft replays the log.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::io;
use std::io::Cursor;
use std::ops::RangeBounds;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use futures_util::{Stream, TryStreamExt};
use openraft::entry::RaftEntry;
use openraft::storage::{EntryResponder, IOFlushed, RaftLogStorage, RaftStateMachine};
use openraft::type_config::alias::{
    LogIdOf, SnapshotMetaOf, SnapshotOf, StoredMembershipOf, VoteOf,
};
use openraft::{EntryPayload, LogState, OptionalSend, RaftLogReader, RaftSnapshotBuilder};
use tokio::sync::Mutex;

use crate::disk::{ControlDir, load_snapshot, save_snapshot};
use crate::state::{ControlState, Response, decode_snapshot, try_encode_snapshot};
use crate::types::{SnapshotData, TypeConfig};

type C = TypeConfig;
type Entry = <C as openraft::RaftTypeConfig>::Entry;

/// The Raft log and vote, in memory. Clones share one store (a restart in tests keeps it, as a
/// disk would).
#[derive(Debug, Clone, Default)]
pub struct MemLogStore {
    inner: Arc<Mutex<LogInner>>,
}

#[derive(Debug, Default)]
struct LogInner {
    last_purged: Option<LogIdOf<C>>,
    log: BTreeMap<u64, Entry>,
    committed: Option<LogIdOf<C>>,
    vote: Option<VoteOf<C>>,
}

impl RaftLogReader<C> for MemLogStore {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug>(
        &mut self,
        range: RB,
    ) -> Result<Vec<Entry>, io::Error> {
        let inner = self.inner.lock().await;
        Ok(inner.log.range(range).map(|(_, e)| e.clone()).collect())
    }

    async fn read_vote(&mut self) -> Result<Option<VoteOf<C>>, io::Error> {
        Ok(self.inner.lock().await.vote)
    }
}

impl RaftLogStorage<C> for MemLogStore {
    type LogReader = Self;

    async fn get_log_state(&mut self) -> Result<LogState<C>, io::Error> {
        let inner = self.inner.lock().await;
        let last = inner.log.values().next_back().map(|e| e.log_id());
        Ok(LogState {
            last_purged_log_id: inner.last_purged,
            last_log_id: last.or(inner.last_purged),
        })
    }

    async fn save_committed(&mut self, committed: Option<LogIdOf<C>>) -> Result<(), io::Error> {
        self.inner.lock().await.committed = committed;
        Ok(())
    }

    async fn read_committed(&mut self) -> Result<Option<LogIdOf<C>>, io::Error> {
        Ok(self.inner.lock().await.committed)
    }

    async fn save_vote(&mut self, vote: &VoteOf<C>) -> Result<(), io::Error> {
        self.inner.lock().await.vote = Some(*vote);
        Ok(())
    }

    async fn append<I>(&mut self, entries: I, callback: IOFlushed<C>) -> Result<(), io::Error>
    where
        I: IntoIterator<Item = Entry> + OptionalSend,
    {
        let mut inner = self.inner.lock().await;
        for entry in entries {
            inner.log.insert(entry.index(), entry);
        }
        callback.io_completed(Ok(()));
        Ok(())
    }

    async fn truncate_after(&mut self, last: Option<LogIdOf<C>>) -> Result<(), io::Error> {
        let start = last.map_or(0, |id| id.index() + 1);
        self.inner.lock().await.log.split_off(&start);
        Ok(())
    }

    async fn purge(&mut self, log_id: LogIdOf<C>) -> Result<(), io::Error> {
        let mut inner = self.inner.lock().await;
        let keep = inner.log.split_off(&(log_id.index() + 1));
        inner.log = keep;
        inner.last_purged = Some(log_id);
        Ok(())
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }
}

#[derive(Debug, Default)]
struct SmInner {
    last_applied: Option<LogIdOf<C>>,
    membership: StoredMembershipOf<C>,
    // Readers pin one applied version without holding the lock during their callback.
    // Apply mutates in place unless a reader or snapshot still needs that version.
    state: Arc<ControlState>,
    snapshot: Option<(SnapshotMetaOf<C>, Vec<u8>)>,
    /// Cached encoded watch snapshot `(applied_index, compressed_bytes)` so repeated watchers
    /// avoid re-compressing or holding the state-machine lock during zstd work.
    watch_cache: Option<(u64, Vec<u8>)>,
    /// Where snapshots are written; None keeps them in memory only.
    folder: Option<PathBuf>,
}

/// The applied [`ControlState`]. Clones share it; [`Self::read`] is how the host looks at it.
#[derive(Debug, Clone, Default)]
pub struct StateMachineStore {
    inner: Arc<RwLock<SmInner>>,
    /// Serializes snapshot publication (file, retention, current snapshot): openraft runs builds
    /// in their own task while its worker may install a newer snapshot (openraft 0.10.1
    /// core/sm/worker.rs:137,244).
    publish: Arc<Mutex<()>>,
}

impl StateMachineStore {
    fn current(&self) -> std::sync::RwLockReadGuard<'_, SmInner> {
        self.inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn exclusive(&self) -> std::sync::RwLockWriteGuard<'_, SmInner> {
        self.inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A state machine that keeps its snapshots in `dir` and starts from the newest one.
    pub fn open(dir: &ControlDir) -> io::Result<Self> {
        let folder = dir.snapshots();
        let mut inner = SmInner {
            folder: Some(folder.clone()),
            ..SmInner::default()
        };
        if let Some((meta, data)) = load_snapshot(&folder)? {
            inner.state = Arc::new(decode_snapshot(&data)?);
            inner.last_applied = meta.last_log_id;
            inner.membership = meta.last_membership.clone();
            // A seed snapshot (a new lineage's starting state, no log position) restores the state
            // but is never offered to openraft as a snapshot to send or install.
            if meta.last_log_id.is_some() {
                inner.snapshot = Some((meta, data));
            }
        }
        Ok(Self {
            inner: Arc::new(RwLock::new(inner)),
            publish: Arc::default(),
        })
    }

    pub(crate) async fn bind_auto_lineage(
        &self,
        lineage: &crate::state::LineageId,
    ) -> io::Result<()> {
        let mut inner = self.exclusive();
        if inner.last_applied.is_none() && *inner.state == ControlState::default() {
            inner.state = Arc::new(ControlState {
                lineage: lineage.clone(),
                ..ControlState::default()
            });
        }
        if &inner.state.lineage != lineage {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "auto control snapshot belongs to another cluster",
            ));
        }
        Ok(())
    }

    pub(crate) async fn applied_member(&self, node: u64, machine: &str) -> bool {
        let inner = self.current();
        inner
            .membership
            .nodes()
            .any(|(id, n)| *id == node && n.addr == machine)
    }

    pub async fn read<R>(&self, f: impl FnOnce(&ControlState) -> R) -> R {
        self.read_applied(f)
    }

    // Never hold the lock across an await, I/O or compression. An authority
    // check must see the applied record even when another reader is sampling it.
    pub(crate) fn read_applied<R>(&self, f: impl FnOnce(&ControlState) -> R) -> R {
        let state = self.current().state.clone();
        f(&state)
    }

    /// A best-effort sample for observers that may skip a concurrent apply.
    pub fn try_read<R>(&self, f: impl FnOnce(&ControlState) -> R) -> Option<R> {
        let state = self.inner.try_read().ok()?.state.clone();
        Some(f(&state))
    }

    /// Reads the applied log index and, when strictly greater than `since_index`, returns a
    /// bounded binary zstd snapshot of the state. Reuses cached bytes for the same `applied_index`
    /// and performs serialization/compression outside the state-machine lock so `apply` is never
    /// stalled by watchers.
    pub async fn snapshot_since(&self, since_index: u64) -> io::Result<(u64, Option<Vec<u8>>)> {
        let (applied, state_clone) = {
            let inner = self.current();
            let applied = inner.last_applied.map_or(0, |id| id.index());
            if applied <= since_index {
                return Ok((applied, None));
            }
            if let Some((cached_index, cached_bytes)) = &inner.watch_cache
                && *cached_index == applied
            {
                return Ok((applied, Some(cached_bytes.clone())));
            }
            (applied, inner.state.clone())
        };
        let bytes = tokio::task::spawn_blocking(move || try_encode_snapshot(&state_clone))
            .await
            .map_err(io::Error::other)??;
        let mut inner = self.exclusive();
        if inner.last_applied.map_or(0, |id| id.index()) == applied {
            inner.watch_cache = Some((applied, bytes.clone()));
        }
        Ok((applied, Some(bytes)))
    }

    /// Replaces the state of an empty store (a new lineage's first state); nothing is applied yet.
    pub async fn seed(&self, state: ControlState) {
        let mut inner = self.exclusive();
        inner.state = Arc::new(state);
        inner.last_applied = None;
        inner.snapshot = None;
        inner.watch_cache = None;
    }

    /// [`Self::seed`], and on a control folder also writes the state as a seed snapshot file (no
    /// log position), so it survives a crash before the new record's first real snapshot.
    pub async fn seed_durable(&self, state: ControlState) -> io::Result<()> {
        let _publishing = self.publish.lock().await;
        let data = try_encode_snapshot(&state)?;
        let folder = self.current().folder.clone();
        persist(folder, SnapshotMetaOf::<C>::default(), data).await?;
        self.seed(state).await;
        Ok(())
    }
}

/// Writes the snapshot to the control folder, if there is one, on the blocking pool.
async fn persist(
    folder: Option<PathBuf>,
    meta: SnapshotMetaOf<C>,
    data: Vec<u8>,
) -> Result<(), io::Error> {
    let Some(folder) = folder else { return Ok(()) };
    tokio::task::spawn_blocking(move || save_snapshot(&folder, &meta, &data))
        .await
        .map_err(io::Error::other)?
}

impl RaftSnapshotBuilder<C> for StateMachineStore {
    type SnapshotData = SnapshotData;

    async fn build_snapshot(&mut self) -> Result<SnapshotOf<C, SnapshotData>, io::Error> {
        let _publishing = self.publish.lock().await;
        let (meta, state, folder) = {
            let inner = self.current();
            let meta = SnapshotMetaOf::<C> {
                last_log_id: inner.last_applied,
                last_membership: inner.membership.clone(),
            };
            (meta, inner.state.clone(), inner.folder.clone())
        };
        // Encode outside the state lock: readers must never wait on (or miss) the state while a
        // snapshot compresses.
        let data = tokio::task::spawn_blocking(move || try_encode_snapshot(&state))
            .await
            .map_err(io::Error::other)??;
        // An install may have published a newer snapshot already: never go back to an older one.
        let newer_exists = self
            .current()
            .snapshot
            .as_ref()
            .is_some_and(|(cur, _)| cur.last_log_id > meta.last_log_id);
        if !newer_exists {
            persist(folder, meta.clone(), data.clone()).await?;
            let mut inner = self.exclusive();
            inner.snapshot = Some((meta.clone(), data.clone()));
        }
        Ok(SnapshotOf::<C, SnapshotData> {
            meta,
            snapshot: Cursor::new(data),
        })
    }
}

impl RaftStateMachine<C> for StateMachineStore {
    type SnapshotData = SnapshotData;
    type SnapshotBuilder = Self;

    async fn applied_state(
        &mut self,
    ) -> Result<(Option<LogIdOf<C>>, StoredMembershipOf<C>), io::Error> {
        let inner = self.current();
        Ok((inner.last_applied, inner.membership.clone()))
    }

    async fn apply<S>(&mut self, mut entries: S) -> Result<(), io::Error>
    where
        S: Stream<Item = Result<EntryResponder<C>, io::Error>> + Unpin + OptionalSend,
    {
        // Take the state lock per entry and answer after releasing it: a waiter woken by its
        // response must find the applied state readable, and the lock is never held across the
        // stream's await (#6135).
        while let Some((entry, responder)) = entries.try_next().await? {
            let mut inner = self.exclusive();
            let index = entry.log_id.index();
            inner.last_applied = Some(entry.log_id);
            let response = match &entry.payload {
                EntryPayload::Blank => {
                    Arc::make_mut(&mut inner.state).apply_blank();
                    Response::None
                }
                EntryPayload::Normal(cmd) if cmd.v == crate::state::HUB_ENTRY_VERSION => {
                    // Use the membership at this log position, never a leader's local view.
                    let SmInner {
                        state, membership, ..
                    } = &mut *inner;
                    let members: Vec<_> = membership
                        .nodes()
                        .map(|(id, n)| {
                            (
                                *id,
                                n.addr.as_str(),
                                membership.voter_ids().any(|v| v == *id),
                            )
                        })
                        .collect();
                    Arc::make_mut(state).apply_with_members(index, cmd, &members)
                }
                EntryPayload::Normal(cmd) => Arc::make_mut(&mut inner.state).apply(index, cmd),
                EntryPayload::Membership(m) => {
                    inner.membership = StoredMembershipOf::<C>::new(Some(entry.log_id), m.clone());
                    Response::None
                }
            };
            drop(inner);
            if let Some(responder) = responder {
                responder.send(response);
            }
        }
        Ok(())
    }

    async fn install_snapshot(
        &mut self,
        meta: &SnapshotMetaOf<C>,
        snapshot: SnapshotData,
    ) -> Result<(), io::Error> {
        let data = snapshot.into_inner();
        let state = decode_snapshot(&data)?;
        let _publishing = self.publish.lock().await;
        let folder = {
            let inner = self.current();
            if inner.state.lineage.is_auto() && state.lineage != inner.state.lineage {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "auto snapshot lineage mismatch",
                ));
            }
            inner.folder.clone()
        };
        persist(folder, meta.clone(), data.clone()).await?;
        let mut inner = self.exclusive();
        inner.last_applied = meta.last_log_id;
        inner.membership = meta.last_membership.clone();
        inner.state = Arc::new(state);
        inner.snapshot = Some((meta.clone(), data));
        inner.watch_cache = None;
        Ok(())
    }

    async fn get_current_snapshot(
        &mut self,
    ) -> Result<Option<SnapshotOf<C, SnapshotData>>, io::Error> {
        let inner = self.current();
        Ok(inner
            .snapshot
            .as_ref()
            .map(|(meta, data)| SnapshotOf::<C, SnapshotData> {
                meta: meta.clone(),
                snapshot: Cursor::new(data.clone()),
            }))
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn applied_reader_does_not_hide_the_record_from_other_readers() {
        let store = StateMachineStore::default();
        store
            .read(|state| {
                let observed = std::thread::scope(|scope| {
                    scope
                        .spawn(|| store.try_read(|current| current.lineage.clone()))
                        .join()
                        .unwrap()
                });
                assert_eq!(observed.as_ref(), Some(&state.lineage));
            })
            .await;
    }
}
