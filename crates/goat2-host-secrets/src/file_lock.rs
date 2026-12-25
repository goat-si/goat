//! Advisory locks between host processes that share a data folder.
//!
//! A lock file is created owner-only and never deleted: deleting it would let two holders lock two different files
//! of the same name. The lock belongs to the open file, so it ends with its holder, also when that process dies.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// How often a blocking wait looks again.
const POLL: Duration = Duration::from_millis(5);

/// An exclusive lock on one file, held until dropped.
#[derive(Debug)]
pub struct FileLock(File);

impl Drop for FileLock {
    /// Unlocks before the file closes: a child forked at this moment holds a copy of the open file until it execs,
    /// which would keep the lock after its owner is gone.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl FileLock {
    /// Takes the lock at `path`, or None while another holder has it. A symbolic link or anything but a regular file
    /// is refused.
    pub fn try_acquire(path: &Path) -> io::Result<Option<Self>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("the lock path is not a regular file"));
        }
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Takes the lock at `path`, waiting at most `wait` on this thread. For short critical sections only.
    pub fn acquire_within(path: &Path, wait: Duration) -> io::Result<Self> {
        let until = Instant::now() + wait;
        loop {
            if let Some(lock) = Self::try_acquire(path)? {
                return Ok(lock);
            }
            if Instant::now() >= until {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "another process holds the lock",
                ));
            }
            std::thread::sleep(POLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_at_a_time_and_a_drop_frees_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.lock");
        let held = FileLock::try_acquire(&path).unwrap().unwrap();
        assert!(FileLock::try_acquire(&path).unwrap().is_none());
        let late = FileLock::acquire_within(&path, Duration::from_millis(20)).unwrap_err();
        assert_eq!(late.kind(), io::ErrorKind::TimedOut);
        // A copy of the descriptor, as a child forked right now would hold.
        let copy = held.0.try_clone().unwrap();
        drop(held);
        assert!(FileLock::try_acquire(&path).unwrap().is_some());
        drop(copy);
        assert!(path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_owner_only_and_a_link_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.lock");
        drop(FileLock::try_acquire(&path).unwrap());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
        let link = dir.path().join("link.lock");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(FileLock::try_acquire(&link).is_err());
    }
}
