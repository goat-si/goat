//! Blobs, the per-thread write gate, deletes and small accessors.

use super::*;

impl Store {
    /// Store bytes as a blob of this thread (for attachments) and return its ref.
    pub fn put_blob(&self, id: &ThreadId, name_hint: &str, bytes: &[u8]) -> Result<BlobRef> {
        let fsync = self.opts.fsync;
        self.with_thread_write_gate(id, |dir| blob::write_blob(dir, name_hint, bytes, fsync))?
    }

    /// Run `write` on the thread's folder while this store holds the thread's lock and the thread
    /// is writable: the store is not read-only, and the hot log passes the same identity check an
    /// append makes (V + LH: on an unsupported volume, or when the identity cannot be read, it is
    /// refused). The check and the whole write happen under one hold of the lock, so no GOAT write
    /// to the thread runs in between. A refusal is the same error an append gets, and `write` is
    /// not called. This is how anything outside the store writes into a thread folder (assets,
    /// uploads, checkpoints, the terminal marker).
    ///
    /// Lock rule: `write` must not call into this store for the same thread. The thread's lock is
    /// held and is not reentrant, so such a call deadlocks.
    pub fn with_thread_write_gate<R>(
        &self,
        id: &ThreadId,
        write: impl FnOnce(&Path) -> R,
    ) -> Result<R> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        self.write_gate(&mut slot)?;
        Ok(write(&slot.dir))
    }

    /// Run `read` on the thread's folder while this store holds the thread's lock and no
    /// compaction of it is running (it waits for one to finish, as a delete does): nothing the store
    /// does changes the folder until `read` returns, so a copy of it is one consistent layout.
    /// Unlike [Self::with_thread_write_gate] it needs no writable log. For soft-delete snapshots.
    ///
    /// Lock rule: `read` must not call into this store for the same thread.
    pub fn with_thread_held<R>(&self, id: &ThreadId, read: impl FnOnce(&Path) -> R) -> Result<R> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        // A compaction writes its segment without the thread lock (a short poll, as in delete).
        while slot.compacting {
            // A compaction still queued for the worker is taken back instead of waited for.
            self.take_back_queued_compaction(&mut slot);
            if !slot.compacting {
                break;
            }
            drop(slot);
            std::thread::sleep(std::time::Duration::from_millis(5));
            slot = lock(&entry);
        }
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        Ok(read(&slot.dir))
    }

    /// V + LH for a write that is not an append, under the slot lock the caller holds.
    pub(super) fn write_gate(&self, slot: &mut Slot) -> Result<()> {
        self.read_only_refusal(&slot.id)?;
        self.ensure_ready(slot)?;
        if let Err(e) = self.writer(slot) {
            self.drop_writer(slot);
            return Err(quarantine(slot, e));
        }
        Ok(())
    }

    /// Why no thread write can succeed in this data folder now (V): the store opened read-only, or
    /// the data folder's volume is unsupported. A caller that stages thread data before handing it
    /// to the store (a restore) checks this first, so nothing is staged on such a volume.
    pub fn write_refusal(&self) -> Option<String> {
        if let Some(problem) = &self.read_only {
            return Some(format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message));
        }
        self.volume_problem(&self.threads_dir())
            .map(|problem| format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message))
    }

    /// What the store left as it found it since `open` returned: repairs a first touch found but
    /// was not allowed to make (a read-only store, or a refused identity). `open`'s own list is in
    /// [StartupReport::untouched].
    pub fn untouched(&self) -> Vec<Problem> {
        lock(&self.later_untouched).clone()
    }

    /// Read a blob by its `BlobRef.path`.
    pub fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> Result<Vec<u8>> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let slot = lock(&slot);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        blob::read_blob(&slot.dir, &blob.path)
    }

    /// Read a blob with a hard byte limit and validate its recorded length.
    pub fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> Result<Vec<u8>> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let slot = lock(&slot);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        blob::read_blob_bounded(&slot.dir, blob, max_bytes)
    }

    /// Delete a thread: its folder goes to trash, then its row is removed.
    pub fn delete_thread(&self, id: &ThreadId) -> Result<()> {
        self.delete_thread_inner(id, false).1
    }

    /// [Self::delete_thread], also answering the `cardSeq` of the card removal it published
    /// (`CardUpdate::Removed`), present whenever the thread left the index, an error reported
    /// after that included (the delete is then a fact; the error is about durability).
    pub fn delete_thread_seq(&self, id: &ThreadId) -> (Option<u64>, Result<()>) {
        self.delete_thread_inner(id, false)
    }

    pub(super) fn delete_thread_inner(
        &self,
        id: &ThreadId,
        stop_after_rename: bool,
    ) -> (Option<u64>, Result<()>) {
        match self.delete_thread_rows(id, stop_after_rename) {
            Ok((seq, result)) => (seq, result),
            Err(e) => (None, Err(e)),
        }
    }

    /// The delete itself: `Err` before anything changed; `Ok((seq, result))` once the folder is
    /// renamed away (`seq` = the removal's `cardSeq` when the row was removed).
    pub(super) fn delete_thread_rows(
        &self,
        id: &ThreadId,
        stop_after_rename: bool,
    ) -> Result<(Option<u64>, Result<()>)> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        // A compaction writes into the folder by path without the thread lock: let it finish, so it
        // can never write into a folder that a same-id create reuses.
        // (A short poll: one store-wide Condvar cannot wait on different slot mutexes.)
        while slot.compacting {
            // A compaction still queued for the worker is taken back instead of waited for.
            self.take_back_queued_compaction(&mut slot);
            if !slot.compacting {
                break;
            }
            drop(slot);
            std::thread::sleep(std::time::Duration::from_millis(5));
            slot = lock(&entry);
        }
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        // A read-only store removes nothing.
        self.read_only_refusal(id)?;
        let pause = lock(&self.delete_pause).clone();
        if let Some(b) = &pause {
            b[0].wait();
            b[1].wait();
        }
        lock(&self.shared)
            .index
            .mark_durable(id.as_str(), true, false)?;
        slot.durable_dirty = true;
        // Closed before the folder moves (Windows cannot move a folder with an open file in it).
        #[cfg(windows)]
        slot.wait_for_log_snapshots();
        self.drop_writer(&mut slot);
        let trash = self
            .threads_dir()
            .join(format!(".trash-{}-{}", id.as_str(), random_hex(8)));
        // Retried for a moment: a virus scanner or a reader may have a file in it open right now.
        crate::fsutil::rename_durable(&slot.dir, &trash)?;
        self.cold_log.deleted(&self.root, id);
        // From here on, anyone who was waiting for this lock must not touch the path again, and the
        // delete is a fact: the in-memory removal always completes. Durability errors after this
        // point are reported at the end; the row is already marked dirty, so a start that finds it
        // without a folder finishes the delete.
        slot.health = Health::Deleted;
        let mut first_error: Option<StoreError> = None;
        let dir_sync = if self.faults().fail_delete_dir_sync {
            Err(injected("delete dir sync"))
        } else if self.opts.fsync {
            sync_dir(&self.threads_dir())
        } else {
            Ok(())
        };
        if let Err(e) = dir_sync {
            first_error = Some(e.into());
        }
        if stop_after_rename {
            return Ok((None, first_error.map_or(Ok(()), Err)));
        }
        let removal_seq;
        {
            let mut shared = lock(&self.shared);
            // Remove the row only once the rename is durable. If the directory sync failed, a power
            // loss could undo the rename; the dirty row then lets the next start find the folder
            // again instead of hiding it behind a complete index.
            let removed = if first_error.is_some() {
                Ok(())
            } else if self.faults().fail_delete_index {
                Err(StoreError::Io(injected("delete index row")))
            } else {
                shared.index.delete(id.as_str())
            };
            if let Err(e) = removed
                && first_error.is_none()
            {
                first_error = Some(e);
            }
            shared.forget(id);
            shared.lineage_cache.invalidate(id);
            let seq = shared.next_card_seq;
            shared.next_card_seq += 1;
            shared.last_deletion_seq = seq;
            removal_seq = seq;
            let update = CardUpdate::Removed {
                thread_id: id.clone(),
                card_seq: seq,
            };
            shared.subs.retain(|tx| tx.try_send(update.clone()).is_ok());
        }
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        if let Some(b) = &pause {
            b[2].wait();
            b[3].wait();
        }
        drop(slot);
        // Remove the contents only once the rename is durable; a power loss that undid an
        // unsynced rename must find the folder whole.
        if first_error.is_none() {
            let _ = fs::remove_dir_all(&trash);
        }
        Ok((Some(removal_seq), first_error.map_or(Ok(()), Err)))
    }

    /// The card index epoch (new for every `open`).
    pub fn index_epoch(&self) -> Epoch {
        lock(&self.shared).epoch.clone()
    }

    /// Data directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The last failed card.json / index write of a thread, while its cache is behind.
    pub fn cache_error(&self, id: &ThreadId) -> Option<String> {
        self.slot(id).and_then(|s| lock(&s).cache_error.clone())
    }
}
