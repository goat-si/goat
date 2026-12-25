//! Install locks every installer of a machine takes: one async turn per lock path inside this
//! process, then an OS advisory lock on the file (`flock(2)` on Unix, `LockFileEx` on Windows) across
//! processes. The file is never deleted (deleting a lock by path lets a third waiter lock a file
//! nobody else sees); dropping a lock unlocks it, and the OS releases it when its process ends, so a
//! lock is never stale and never stolen while its holder runs (#4769).
//!
//! [npm_global_path] is the lock every `npm install -g` GOAT starts on a machine takes: the host's
//! provider installs, the fleet updater's local updates, and (through `flock`/`perl` in the update
//! script) its updates over SSH, which hold it in the installer process itself.
//!
//! A CLI's own installer or updater writes only that CLI's files, so those take one lock per program
//! ([cli_path]): two of them never run at once for one CLI, whichever GOAT started them, and an
//! install of another CLI does not wait.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// How often a lock held by another process is tried again.
pub const RETRY: Duration = Duration::from_millis(100);

/// The npm global install lock, relative to the user's home directory: the same file for every
/// GOAT on the machine, and the one the fleet updater's shell scripts name as
/// `"$HOME/.cache/goat2/locks/npm-global.lock"`.
pub const NPM_GLOBAL_LOCK: &str = ".cache/goat2/locks/npm-global.lock";

/// The folder of the machine's install locks, relative to the user's home directory.
pub const LOCKS_DIR: &str = ".cache/goat2/locks";

static TURNS: LazyLock<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A held install lock: released when dropped (its file stays).
#[derive(Debug)]
pub struct InstallLock {
    file: std::fs::File,
    _turn: OwnedMutexGuard<()>,
}

impl Drop for InstallLock {
    /// Unlocks before the handle closes (the fields drop after this, the file before the turn).
    /// A child that another thread forks holds a copy of this handle until it execs, and the
    /// lock belongs to the open file both copies share: closing only ours would keep it held,
    /// and the next holder waiting, until that child execs. If unlocking fails, closing the
    /// handle still releases the lock once no such copy is left.
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Why an install lock was not taken.
#[derive(Debug, thiserror::Error)]
pub enum InstallLockError {
    #[error("timed out waiting for the install lock {}", .0.display())]
    TimedOut(PathBuf),
    #[error("could not open the install lock {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// The npm global install lock under `home` ([NPM_GLOBAL_LOCK]).
#[must_use]
pub fn npm_global_path(home: &Path) -> PathBuf {
    home.join(NPM_GLOBAL_LOCK)
}

/// The file name of the lock around `program`'s own installer and updater (`claude`, `agent`, `agy`).
#[must_use]
pub fn cli_lock_name(program: &str) -> String {
    format!("cli-{program}.lock")
}

/// The lock around `program`'s own installer and updater under `home` ([cli_lock_name]).
#[must_use]
pub fn cli_path(home: &Path, program: &str) -> PathBuf {
    home.join(LOCKS_DIR).join(cli_lock_name(program))
}

/// This user's home directory (`HOME`, on Windows `USERPROFILE`), when set and absolute.
#[must_use]
pub fn user_home() -> Option<PathBuf> {
    crate::home::home_dir().filter(|p| p.is_absolute())
}

fn turn_for(path: &Path) -> Arc<AsyncMutex<()>> {
    let mut turns = TURNS.lock().unwrap_or_else(|p| p.into_inner());
    // Forget turns nobody holds or waits for, so the map stays as small as the locks in use.
    turns.retain(|_, turn| Arc::strong_count(turn) > 1);
    turns.entry(path.to_path_buf()).or_default().clone()
}

/// Takes the lock at `path` (its folder is created), waiting at most `wait` on tokio's clock.
pub async fn acquire(path: &Path, wait: Duration) -> Result<InstallLock, InstallLockError> {
    let deadline = tokio::time::Instant::now() + wait;
    let timed_out = || InstallLockError::TimedOut(path.to_path_buf());
    let turn = tokio::time::timeout_at(deadline, turn_for(path).lock_owned())
        .await
        .map_err(|_| timed_out())?;
    let io = |source| InstallLockError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(io)?;
    loop {
        match file.try_lock() {
            Ok(()) => {
                return Ok(InstallLock { file, _turn: turn });
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => return Err(io(e)),
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(timed_out());
        }
        tokio::time::sleep(RETRY.min(deadline - now)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_second_holder_in_this_process_waits_for_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("locks/a.lock");
        let first = acquire(&path, Duration::from_secs(1)).await.unwrap();
        assert!(matches!(
            acquire(&path, Duration::from_secs(600)).await,
            Err(InstallLockError::TimedOut(_))
        ));
        drop(first);
        let _second = acquire(&path, Duration::from_secs(1)).await.unwrap();
        assert!(path.exists(), "the lock file stays");
    }

    /// A child that another thread forks holds a copy of the lock's handle until it execs (here
    /// a second handle of the same open file stands in for that copy). Dropping the lock still
    /// releases it at once, so the next holder never waits on that child.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_lock_is_released_while_a_forked_copy_of_its_handle_lives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.lock");
        let first = acquire(&path, Duration::from_secs(1)).await.unwrap();
        let forked_copy = first.file.try_clone().unwrap();
        drop(first);
        let _second = acquire(&path, Duration::from_secs(1)).await.unwrap();
        drop(forked_copy);
    }

    /// Another process's lock (here another handle of the same file) is never stolen, however
    /// old the file looks.
    #[tokio::test(start_paused = true)]
    async fn a_lock_another_handle_holds_is_never_taken() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.lock");
        let other = std::fs::File::create(&path).unwrap();
        other.lock().unwrap();
        other
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        assert!(matches!(
            acquire(&path, Duration::from_secs(3600)).await,
            Err(InstallLockError::TimedOut(_))
        ));
        other.unlock().unwrap();
        let _held = acquire(&path, Duration::from_secs(1)).await.unwrap();
    }

    #[test]
    fn the_npm_lock_is_one_file_per_home() {
        assert_eq!(
            npm_global_path(Path::new("/home/u")),
            Path::new("/home/u/.cache/goat2/locks/npm-global.lock")
        );
        assert_eq!(
            cli_path(Path::new("/home/u"), "claude"),
            Path::new("/home/u/.cache/goat2/locks/cli-claude.lock")
        );
    }
}
