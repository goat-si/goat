//! Creation lock names, active holders and process liveness.

use super::{HashSet, LazyLock, Mutex};

/// Creation locks this process holds (by reason) until [`super::release_worktree`].
pub(super) static ACTIVE_LOCKS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

const LOCK_PREFIX: &str = "goat2-create-";

/// v1 `worktreeCreationReason` (`worktreeCreationLock.ts:9-12`). GOAT 2 records its process id
/// as the holder, and uses its own prefix so a v1 server on the same machine never takes GOAT 2's
/// lock for its own (or the reverse).
pub(super) fn creation_reason() -> String {
    format!(
        "{LOCK_PREFIX}{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HolderState {
    /// Still being prepared.
    Live,
    /// The preparing process is gone; the lock can be recovered.
    Dead,
    /// GOAT cannot tell (a v1 lock, or a process id now used by another program).
    Unknown,
}

/// v1 `worktreeCreationHolder` (`worktreeCreationLock.ts:14-17`); `None` for a lock that is not
/// a creation lock.
pub fn creation_holder(reason: &str) -> Option<HolderState> {
    if reason.starts_with("goat-create-") {
        return Some(HolderState::Unknown);
    }
    let rest = reason.strip_prefix(LOCK_PREFIX)?;
    let pid: u32 = rest.split('-').next()?.parse().ok()?;
    if pid == std::process::id() {
        let live = ACTIVE_LOCKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(reason);
        return Some(if live {
            HolderState::Live
        } else {
            HolderState::Dead
        });
    }
    Some(if pid_alive(pid) {
        HolderState::Unknown
    } else {
        HolderState::Dead
    })
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks whether the process exists.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}
