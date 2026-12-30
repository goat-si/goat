//! Erase from memory immediately and disk before answering revocation. Retry failed rewrites on sweep
//! (`push_erase.go`).

use std::io;
use std::sync::atomic::Ordering;

use super::registry::{Key, Tomb};
use super::store::JournalEntry;
use super::{PUSH_TOMBSTONE_TTL, Shared, bump, dur_ns, lock, unix_ms};

/// The registrations are gone from memory, but the store's files could not be rewritten without them yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EraseUnsaved;

impl Shared {
    /// Revoke first. The erase counter fences registrations checked before revocation. Leave replay tombstones
    /// when space permits. Blocks on disk.
    pub(super) fn erase_account(&self, account: &str) -> Result<(), EraseUnsaved> {
        let mut journal = lock(&self.journal);
        self.erasures.fetch_add(1, Ordering::AcqRel);

        let now = self.now();
        let until = now + dur_ns(PUSH_TOMBSTONE_TTL);
        let mut dels = Vec::new();
        let closed = {
            let mut st = self.state();
            let devices: Vec<String> = st
                .accounts
                .get(account)
                .map(|a| a.keys().cloned().collect())
                .unwrap_or_default();
            for device in devices {
                let Some(d) = st.remove(account, &device) else {
                    continue;
                };
                let k = Key::new(account, &device);
                if st.tomb_room(&k, now, self.cfg.max_devices) {
                    let last_ts = d.last_ts;
                    st.tombs.insert(k, Tomb { last_ts, until });
                }
                dels.push(JournalEntry::del(
                    account,
                    &device,
                    d.last_ts,
                    unix_ms(until),
                ));
            }
            st.closed
        };

        if self.cfg.store.is_none() {
            return Ok(());
        }
        if closed {
            return Err(EraseUnsaved);
        }
        // A dirty journal can retain erased tokens even after a failed append rollback or earlier removal.
        let clean = journal.journaled == 0 && !journal.broken && !self.erase_pending();
        if dels.is_empty() && clean {
            return Ok(());
        }
        // Guard against a crash between snapshot replacement and journal truncation. Still rewrite on failure.
        let _ = self.append_journal_all(&mut journal, &dels);
        self.compact_store(&mut journal).map_err(|_| {
            bump(&self.counters.save_failures);
            self.erase_unsaved.store(true, Ordering::Release);
            EraseUnsaved
        })
    }

    pub(super) fn erase_pending(&self) -> bool {
        self.erase_unsaved.load(Ordering::Acquire)
    }

    /// `retryErase`: rewrites the store's files again after an erase that could not. Blocks on the disk.
    pub(super) fn retry_erase(&self) {
        let mut journal = lock(&self.journal);
        if self.erase_pending() && self.compact_store(&mut journal).is_err() {
            bump(&self.counters.save_failures);
        }
    }

    /// Remove stale temporary snapshots because they may contain tokens unreachable by later erases.
    pub(super) fn remove_stale_snapshots(&self) -> io::Result<()> {
        let Some(paths) = &self.cfg.store else {
            return Ok(());
        };
        let (dir, prefix) = super::store::temp_names(&paths.snapshot);
        // Opening the store reports a directory that cannot be used.
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(());
        };
        for e in entries.flatten() {
            let regular = e.file_type().is_ok_and(|t| t.is_file());
            if !regular || !e.file_name().to_string_lossy().starts_with(&prefix) {
                continue;
            }
            match std::fs::remove_file(e.path()) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        Ok(())
    }
}
