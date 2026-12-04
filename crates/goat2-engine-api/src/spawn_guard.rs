//! One process-wide lock for child spawns and for making pipes and socketpairs.
//!
//! macOS has no `pipe2`, `SOCK_CLOEXEC` or `MSG_CMSG_CLOEXEC`: std, tokio and mio make a pipe or
//! socketpair and set close-on-exec in a second call. A child spawned on another thread in between
//! inherits that end and keeps it for its life (docs/backlog/P1.md, "macOS: new pipes and socketpairs
//! can leak into children spawned meanwhile"). std also makes a child's `Stdio::piped()` pipes inside
//! `Command::spawn` that way, so two spawns at once can leak into each other.
//!
//! Every child spawn runs inside [spawn_locked] and every pipe or socketpair is made inside
//! [create_locked] (or [unix_stream_pair]) until both ends are close-on-exec. Both take the same lock
//! exclusively. It protects only sites that use it: a spawn outside it can still inherit a descriptor
//! made inside it, and the other way round, until every site goes through it (the
//! `unlocked-spawns-and-pipes` ratchet in `scripts/lib/ratchet-source.ts` counts the rest).
//!
//! The lock is taken on every Unix, Linux included where std creates both atomically, so there is one
//! code path and the same proof runs on both. On other systems it is still taken (std on Windows
//! already serializes its own process creation, so this costs one uncontended mutex).
//!
//! Rules for callers: the closure runs synchronously and only spawns (or creates); never wait for the
//! child, read its output or `.await` inside it, and never call these from a `pre_exec` hook or any
//! other code that runs in a forked child. A nested call on the same thread panics: it would either
//! deadlock or spawn while a descriptor of its own is not yet close-on-exec.

use std::cell::Cell;
use std::sync::{Mutex, PoisonError};

static LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static HELD: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as holding the lock; clears the mark when dropped, also during unwinding.
struct HeldMark;

impl HeldMark {
    fn enter(what: &str) -> Self {
        if HELD.with(|held| held.replace(true)) {
            panic!(
                "spawn_guard: nested {what} on a thread that already holds the spawn lock \
                 (spawn and create in separate, unnested calls)"
            );
        }
        HeldMark
    }
}

impl Drop for HeldMark {
    fn drop(&mut self) {
        HELD.with(|held| held.set(false));
    }
}

fn locked<T>(what: &str, run: impl FnOnce() -> T) -> T {
    let _mark = HeldMark::enter(what);
    // The lock guards no data, so a panic in an earlier holder leaves nothing to repair.
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    run()
}

/// Runs `spawn` (one child spawn and nothing else) while no other thread spawns a child or makes a
/// pipe or socketpair through this module.
pub fn spawn_locked<T>(spawn: impl FnOnce() -> T) -> T {
    locked("spawn_locked", spawn)
}

/// Runs `create` (making a pipe or socketpair, up to close-on-exec on every end) while no other
/// thread spawns a child through this module.
pub fn create_locked<T>(create: impl FnOnce() -> T) -> T {
    locked("create_locked", create)
}

/// A connected Unix socket pair whose ends are both close-on-exec before any guarded spawn can run.
#[cfg(unix)]
pub fn unix_stream_pair() -> std::io::Result<(
    std::os::unix::net::UnixStream,
    std::os::unix::net::UnixStream,
)> {
    create_locked(std::os::unix::net::UnixStream::pair)
}

#[cfg(test)]
mod tests {
    use super::{create_locked, spawn_locked};

    #[test]
    fn a_nested_call_panics_and_the_thread_can_lock_again() {
        let nested = std::panic::catch_unwind(|| create_locked(|| spawn_locked(|| ())));
        assert!(nested.is_err(), "a nested call must panic");
        assert_eq!(spawn_locked(|| 7), 7, "the mark is cleared after the panic");
    }
}
