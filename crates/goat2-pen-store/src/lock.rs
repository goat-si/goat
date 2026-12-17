//! `state.lock` and `daemon.lock`, interoperable with Go both ways: `flock(LOCK_EX)` on Unix, `LockFileEx` on
//! Windows. Go locks byte 0 of the file on Windows and std locks the whole file; the ranges overlap, so either side
//! excludes the other. A lock lasts until its guard drops or the process ends.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`Lock`, `TryLock`, `WaitLock`),
//! `lock_unix.go`, `lock_windows.go`.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

use crate::error::{Result, StoreError};

/// A held lock; dropping it unlocks and closes the file.
#[derive(Debug)]
pub struct LockGuard {
    file: File,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn open(path: &Path) -> Result<File> {
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    Ok(o.open(path)?)
}

/// `TryLock`: an exclusive lock on `path` without waiting ([`StoreError::Locked`] when another process holds it).
pub fn try_lock(path: &Path) -> Result<LockGuard> {
    let file = open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(LockGuard { file }),
        Err(TryLockError::WouldBlock) => Err(StoreError::Locked),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

/// `WaitLock`: an exclusive lock on `path`, waiting for it.
pub fn wait_lock(path: &Path) -> Result<LockGuard> {
    let file = open(path)?;
    file.lock()?;
    Ok(LockGuard { file })
}
