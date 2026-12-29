//! Retrying a start that Linux refuses because the program's file is still open for writing.

use std::io;
use std::time::Duration;

use tokio::process::{Child, Command};

/// Pauses before each retry of a spawn that failed with ETXTBSY. [retry_text_busy] makes at most
/// `TEXT_BUSY_PAUSES.len() + 1` attempts.
pub(super) const TEXT_BUSY_PAUSES: [Duration; 2] = [Duration::ZERO, Duration::from_millis(5)];

/// Linux `ETXTBSY` ("Text file busy") on a fresh agent install: the registry installer writes
/// the agent executable inside the host process (raw downloads, in-process tar/zip extraction,
/// `registry/install.rs`, `registry/archive.rs`). Every handle is closed before the file is
/// published by rename, and Rust opens files with `O_CLOEXEC`, but a child that another host
/// thread forked while the file was still open for writing holds a copy of that fd until the
/// child calls exec. If the host execs the published file inside that window, Linux refuses with
/// ETXTBSY. GOAT forks often (agents, probes, terminals), so the window is real, if short.
///
/// The race cannot be closed from inside the host: closing every inherited fd needs a lock that
/// every spawner in the process (tokio, std, other crates) would have to take, and v1
/// (916b5ccc1b2) only avoided it for archives by extracting with `tar`/`unzip` child processes
/// and had the same window for raw downloads. The window ends as soon as the forked child reaches
/// exec (microseconds), so a spawn that fails with ETXTBSY is retried after a yield, then after
/// [TEXT_BUSY_PAUSES]'s short pause, then the error is returned. Any other error is returned at
/// once. Only Linux refuses exec of a file open for writing; elsewhere the first attempt's
/// result is final, so [spawn_retrying_text_busy] applies it on every platform.
pub(crate) fn retry_text_busy<T>(
    mut attempt: impl FnMut() -> io::Result<T>,
    mut pause: impl FnMut(Duration),
) -> io::Result<T> {
    for wait in TEXT_BUSY_PAUSES {
        match attempt() {
            Err(error) if is_text_busy(&error) => pause(wait),
            done => return done,
        }
    }
    attempt()
}

fn pause_for_text_busy(wait: Duration) {
    if wait.is_zero() {
        std::thread::yield_now();
    } else {
        std::thread::sleep(wait);
    }
}

/// Spawn `command` with [retry_text_busy]. Every spawn of an installed agent binary goes
/// through here: the agent itself ([ChildProcess](super::ChildProcess)), its probes
/// ([crate::probe::support::collect_command], which runs grok skill discovery and the version
/// and model probes) and grok's initialize probe.
pub(crate) fn spawn_retrying_text_busy(command: &mut Command) -> io::Result<Child> {
    retry_text_busy(|| spawn_once(command), pause_for_text_busy)
}

/// One spawn attempt. Tests can make it fail with ETXTBSY ([text_busy_seam]) without a real
/// fork race.
fn spawn_once(command: &mut Command) -> io::Result<Child> {
    #[cfg(all(test, unix))]
    if text_busy_seam::take() {
        return Err(io::Error::from_raw_os_error(libc::ETXTBSY));
    }
    // Under the host's spawn lock (goat2_engine_api::spawn_guard): the agent's stdio pipes are made here,
    // so no guarded spawn on another thread inherits them. Each retry attempt takes the lock on its own.
    goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
}

/// Test seam: the next `count` spawn attempts on this thread ([spawn_once]) fail with ETXTBSY.
#[cfg(all(test, unix))]
pub(crate) mod text_busy_seam {
    use std::cell::Cell;

    thread_local! {
        static REMAINING: Cell<u32> = const { Cell::new(0) };
        static ATTEMPTS: Cell<u32> = const { Cell::new(0) };
    }

    /// Fail the next `count` attempts (`u32::MAX`: every one) and reset the attempt count.
    pub(crate) fn fail_next(count: u32) {
        REMAINING.with(|r| r.set(count));
        ATTEMPTS.with(|a| a.set(0));
    }

    /// Spawn attempts made on this thread since [fail_next].
    pub(crate) fn attempts() -> u32 {
        ATTEMPTS.with(Cell::get)
    }

    pub(super) fn take() -> bool {
        ATTEMPTS.with(|a| a.set(a.get() + 1));
        REMAINING.with(|r| {
            let left = r.get();
            if left == 0 {
                return false;
            }
            if left != u32::MAX {
                r.set(left - 1);
            }
            true
        })
    }
}

#[cfg(unix)]
fn is_text_busy(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ETXTBSY)
}

#[cfg(not(unix))]
fn is_text_busy(_: &io::Error) -> bool {
    false
}
