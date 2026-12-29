//! The computer-use audit directory's writer lock.
use std::fs::File;
use std::io;
use std::path::Path;

/// The desk keeps this writer lock in `held` across failed audit opens. On Linux a child inherits
/// the open file description until exec, so reacquiring our own lock could return `WouldBlock`
/// even after directory repair.
pub struct AuditDirLock(File);

impl Drop for AuditDirLock {
    /// Unlock explicitly before close. A concurrent fork shares the open file description until
    /// exec and would otherwise prolong the lock.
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

    /// Without inode identity we must take a fresh lock.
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
