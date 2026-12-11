//! The computer-use audit directory's writer lock.
use std::fs::File;
use std::io;
use std::path::Path;

/// The audit directory's writer lock, kept by its owner (the host desk) across failed opens.
///
/// Releasing the lock and taking it again inside one process races the host's own child
/// processes on Linux: a child spawned at that moment holds a copy of the lock's open file
/// description until it execs, so the retake sees `WouldBlock` from the host's own lock and a
/// repaired audit directory stays unavailable. A failed `AuditLog` open therefore leaves the lock
/// in its caller's `held` slot, and the next attempt reuses it.
pub struct AuditDirLock(File);

impl Drop for AuditDirLock {
    /// Unlocks before the file closes: the lock belongs to the open file description, and a child
    /// forked by a sibling spawn before it execs holds a copy of it (std opens files close-on-exec,
    /// so only that window), which would keep the lock after this owner is gone.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl AuditDirLock {
    /// Keeps `held` when it still locks `path`; otherwise opens `path` with `open`, takes its
    /// exclusive lock and stores it in `held`. The error names the failed step.
    pub(super) fn keep_or_acquire(
        held: &mut Option<Self>,
        path: &Path,
        open: impl FnOnce(&Path) -> io::Result<File>,
    ) -> Result<(), (&'static str, io::Error)> {
        if held.as_ref().is_some_and(|lock| lock.still_locks(path)) {
            return Ok(());
        }
        // A kept lock on a replaced file guards nothing; release it before locking `path` again.
        *held = None;
        let file = open(path).map_err(|err| ("open_lock", err))?;
        match file.try_lock() {
            Ok(()) => {
                *held = Some(Self(file));
                Ok(())
            }
            Err(std::fs::TryLockError::WouldBlock) => Err((
                "lock",
                io::Error::new(io::ErrorKind::WouldBlock, "audit lock busy"),
            )),
            Err(std::fs::TryLockError::Error(err)) => Err(("lock", err)),
        }
    }

    /// Whether this lock still locks the file at `path` (it was not removed or replaced since).
    /// Platforms without inode identity always take a fresh lock.
    fn still_locks(&self, path: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            match (self.0.metadata(), std::fs::symlink_metadata(path)) {
                (Ok(held), Ok(now)) => held.dev() == now.dev() && held.ino() == now.ino(),
                _ => false,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (&self.0, path);
            false
        }
    }
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// ci:full 48882281747 (macOS, audit_log_tests.rs:159): a child forked while the lock was held
    /// keeps a copy of its open file description, so closing ours left the lock held after the
    /// log was dropped. A dup stands in for that copy: dropping the lock must still release it.
    #[test]
    fn dropping_the_lock_releases_it_while_a_forked_copy_of_its_file_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("computer-audit.lock");
        let mut held = None;
        AuditDirLock::keep_or_acquire(&mut held, &path, |p| {
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(p)
        })
        .unwrap();
        let forked_copy = held.as_ref().unwrap().0.try_clone().unwrap();
        drop(held);
        let other = File::open(&path).unwrap();
        assert!(
            other.try_lock().is_ok(),
            "the audit lock outlived its owner in a forked copy"
        );
        drop(forked_copy);
    }
}
