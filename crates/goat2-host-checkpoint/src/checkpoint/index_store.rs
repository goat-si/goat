//! The thread's checkpoint files: the index, revert markers and gated writes.

use super::lifecycle::lock_in;
use super::*;

impl CheckpointService {
    pub(super) fn thread_dir(&self, thread: &ThreadId) -> PathBuf {
        self.data_dir.join("threads").join(thread.as_str())
    }

    /// Create only the checkpoint directory. Recreating a deleted thread would orphan it.
    pub(super) fn checkpoints_dir(
        &self,
        thread: &ThreadId,
    ) -> Result<PathBuf, CheckpointWriteError> {
        let dir = self.thread_dir(thread).join("checkpoints");
        match std::fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(CheckpointWriteError::ThreadGone);
            }
            Err(e) => return Err(e.into()),
        }
        if dir.is_dir() {
            Ok(dir)
        } else if self.thread_dir(thread).is_dir() {
            Err(std::io::Error::other("checkpoints is not a folder").into())
        } else {
            Err(CheckpointWriteError::ThreadGone)
        }
    }

    /// Atomically write under the store's thread lock and hot-log identity check.
    pub(super) fn write_checkpoint_file(
        &self,
        thread: &ThreadId,
        name: &str,
        tmp_stem: &str,
        bytes: &[u8],
    ) -> Result<(), CheckpointWriteError> {
        let mut written = None;
        if !self.gated(thread, || {
            written = Some(self.write_checkpoint_file_gated(thread, name, tmp_stem, bytes));
        }) {
            return Err(if self.thread_dir(thread).is_dir() {
                CheckpointWriteError::Refused
            } else {
                CheckpointWriteError::ThreadGone
            });
        }
        written.unwrap_or(Err(CheckpointWriteError::Refused))
    }

    /// Rename in place without recreating parents. A concurrent deletion yields `ThreadGone`.
    pub(super) fn write_checkpoint_file_gated(
        &self,
        thread: &ThreadId,
        name: &str,
        tmp_stem: &str,
        bytes: &[u8],
    ) -> Result<(), CheckpointWriteError> {
        #[cfg(test)]
        self.run_write_hook();
        let dir = self.checkpoints_dir(thread)?;
        let tmp = dir.join(format!(".{tmp_stem}-{}.json", uuid::Uuid::new_v4()));
        let written =
            std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, dir.join(name)));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(if self.thread_dir(thread).is_dir() {
                e.into()
            } else {
                CheckpointWriteError::ThreadGone
            });
        }
        Ok(())
    }

    /// Write failures never interrupt a run or restore.
    pub(super) fn note_write(
        thread: &ThreadId,
        what: &str,
        written: Result<(), CheckpointWriteError>,
    ) {
        match written {
            Ok(()) => {}
            Err(CheckpointWriteError::ThreadGone) => {
                tracing::info!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), file = what, "checkpoint file not written: the thread was deleted");
            }
            Err(e) => {
                tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), file = what, error = %e, "checkpoint file write failed");
            }
        }
    }

    #[cfg(test)]
    pub(super) fn run_write_hook(&self) {
        let hook = self
            .write_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    pub(super) fn index_path(&self, thread: &ThreadId) -> PathBuf {
        self.thread_dir(thread)
            .join("checkpoints")
            .join("index.json")
    }

    pub(super) fn reverts_path(&self, thread: &ThreadId) -> PathBuf {
        self.thread_dir(thread)
            .join("checkpoints")
            .join(reverts::FILE)
    }

    /// The thread's revert markers; a missing file is none, an unreadable one too (one warning).
    pub(super) fn read_reverts(&self, thread: &ThreadId) -> reverts::Reverts {
        let path = self.reverts_path(thread);
        let read = || -> std::io::Result<Option<Vec<u8>>> {
            use std::io::Read;
            let file = std::fs::File::open(&path)?;
            let mut text = Vec::new();
            file.take(reverts::MAX_FILE_BYTES + 1)
                .read_to_end(&mut text)?;
            Ok((text.len() as u64 <= reverts::MAX_FILE_BYTES).then_some(text))
        };
        let bad = match read() {
            Ok(Some(text)) => match reverts::Reverts::parse(&text) {
                Some(markers) => return markers,
                None => "it is not a version 1 markers file".to_owned(),
            },
            Ok(None) => format!("it is larger than {} bytes", reverts::MAX_FILE_BYTES),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return reverts::Reverts::empty(),
            Err(e) => e.to_string(),
        };
        if self
            .reverts_warned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread.clone())
        {
            tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), error = %bad, "checkpoint revert markers unreadable; none are shown");
        }
        reverts::Reverts::empty()
    }

    /// Atomically persist changed markers under the index lock.
    pub(super) fn update_reverts(
        &self,
        thread: &ThreadId,
        change: impl FnOnce(&mut reverts::Reverts) -> bool,
    ) {
        let lock = lock_in(&self.index_locks, thread.clone());
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut markers = self.read_reverts(thread);
        if !change(&mut markers) {
            return;
        }
        let written = serde_json::to_vec(&markers)
            .map_err(|e| std::io::Error::other(e).into())
            .and_then(|bytes| self.write_checkpoint_file(thread, reverts::FILE, "reverts", &bytes));
        Self::note_write(thread, reverts::FILE, written);
    }

    pub(super) fn read_index_file(&self, thread: &ThreadId) -> Option<ThreadIndex> {
        let text = std::fs::read(self.index_path(thread)).ok()?;
        let index: ThreadIndex = serde_json::from_slice(&text).ok()?;
        (index.v == INDEX_VERSION).then_some(index)
    }

    /// Reconciled run id owning `turn` in this thread's checkpoint index, if any.
    pub async fn turn_run_id(&self, thread: &ThreadId, cwd: &str, turn: u32) -> Option<RunId> {
        self.index(thread, Path::new(cwd))
            .await
            .turns
            .into_iter()
            .find(|t| t.turn == turn)
            .and_then(|t| t.run_id)
    }

    /// Hold the file lock across read, change and atomic save to prevent lost updates.
    pub(super) fn update_index<R>(
        &self,
        thread: &ThreadId,
        change: impl FnOnce(&mut ThreadIndex) -> R,
    ) -> R {
        let lock = lock_in(&self.index_locks, thread.clone());
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut index = self.read_index_file(thread).unwrap_or(ThreadIndex {
            v: INDEX_VERSION,
            turns: Vec::new(),
        });
        let result = change(&mut index);
        let written = serde_json::to_vec(&index)
            .map_err(|e| std::io::Error::other(e).into())
            .and_then(|bytes| self.write_checkpoint_file(thread, "index.json", "index", &bytes));
        Self::note_write(thread, "index.json", written);
        result
    }

    /// Refs determine commits. Match by run and preserve another run's reservation even
    /// when it shares the same number.
    pub(super) async fn index(&self, thread: &ThreadId, cwd: &Path) -> ThreadIndex {
        self.index_with_reverts(thread, cwd).await.0
    }

    /// [Self::index], also returning the revert-related refs and the turn numbers confirmed present
    /// in git refs from the same single `for-each-ref` call.
    pub(super) async fn index_with_reverts(
        &self,
        thread: &ThreadId,
        cwd: &Path,
    ) -> (
        ThreadIndex,
        ThreadRevertRefs,
        std::collections::HashSet<u32>,
    ) {
        let mut index = self.read_index_file(thread).unwrap_or(ThreadIndex {
            v: INDEX_VERSION,
            turns: Vec::new(),
        });
        let (rebuilt, reverts) = rebuild_index_and_reverts(thread, cwd).await;
        let mut ref_turns = std::collections::HashSet::with_capacity(rebuilt.turns.len());
        for from_ref in rebuilt.turns {
            ref_turns.insert(from_ref.turn);
            let own = from_ref.run_id.as_ref().and_then(|run| {
                index
                    .turns
                    .iter()
                    .position(|t| t.run_id.as_ref() == Some(run))
            });
            let same_turn = || {
                index.turns.iter().position(|t| {
                    t.turn == from_ref.turn
                        && !(t.commit.is_none()
                            && t.run_id.is_some()
                            && t.run_id != from_ref.run_id)
                })
            };
            match own.or_else(same_turn) {
                Some(at) => {
                    let known = index.turns[at].clone();
                    if known.commit == from_ref.commit && known.turn == from_ref.turn {
                        continue;
                    }
                    let same_commit = known.commit == from_ref.commit;
                    index.turns[at] = IndexTurn {
                        run_id: from_ref.run_id.clone().or(known.run_id),
                        reserved_at: known.reserved_at,
                        start: from_ref.start.or(known.start),
                        files: known.files.filter(|_| same_commit),
                        files_ws: known.files_ws.filter(|_| same_commit),
                        binary_stats: same_commit && known.binary_stats,
                        local_commits: known.local_commits.filter(|_| same_commit),
                        totals: known.totals.filter(|_| same_commit),
                        ..from_ref
                    };
                }
                None => index.turns.push(from_ref),
            }
        }
        index.turns.sort_by_key(|t| t.turn);
        (index, reverts, ref_turns)
    }

    /// The run whose seal is alive in this host and not finished, if any.
    pub(super) fn pending_run(&self, thread: &ThreadId) -> Option<RunId> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending
            .get(thread)
            .filter(|p| !*p.sealed.borrow())
            .map(|p| p.run_id.clone())
    }

    /// Caller holds the thread lock. Preserve concurrent reservations by run and baselines by turn.
    pub(super) fn persist_merged(&self, thread: &ThreadId, merged: &ThreadIndex) {
        self.update_index(thread, |index| {
            let mut turns = merged.turns.clone();
            for entry in &index.turns {
                let known = turns.iter().any(|t| match &entry.run_id {
                    Some(run) => t.run_id.as_ref() == Some(run),
                    None => t.run_id.is_none() && t.turn == entry.turn,
                });
                if !known {
                    turns.push(entry.clone());
                }
            }
            turns.sort_by_key(|t| t.turn);
            index.turns = turns;
        });
    }
}
