//! Whether a program that was started behind the fence still runs.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Follows the start of one request, its clones and its attempts, for a host that counts it as running.
///
/// It needs no thread and no runtime, because the host starts programs before it has either. Nothing depends on what the
/// caller of the start does with the child. The answer is found when somebody asks for it.
#[derive(Clone, Default)]
pub struct StartWatch(Arc<Mutex<Watched>>);

#[derive(Default)]
struct Watched {
    /// How many requests can still start a program.
    unused: usize,
    /// Our own children. Each one is the launcher first and then the program.
    running: Vec<u32>,
    is_over: bool,
}

impl StartWatch {
    /// Whether every program of this start has ended and no other one can start. Once that is so it stays so.
    ///
    /// What a program left running in the background does not count.
    pub fn is_over(&self) -> bool {
        let mut watched = self.watched();
        if !watched.is_over {
            watched.running.retain(|id| !is_gone(*id));
            watched.is_over = watched.unused == 0 && watched.running.is_empty();
        }
        watched.is_over
    }

    /// For one more request. None when this is over.
    pub(super) fn ticket(&self) -> Option<Ticket> {
        let mut watched = self.watched();
        if watched.is_over {
            return None;
        }
        watched.unused += 1;
        Some(Ticket(self.clone()))
    }

    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for StartWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartWatch").finish_non_exhaustive()
    }
}

/// Belongs to a request that was not used yet. It is dropped when that request is used or gone.
pub(super) struct Ticket(StartWatch);

impl Ticket {
    /// The process is on the list before the ticket is gone, so the watch is never over in between.
    #[cfg(unix)]
    pub(super) fn started(self, id: u32) {
        self.0.watched().running.push(id);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.0.watched().unused -= 1;
    }
}

/// Whether our child ended, also when nobody has read its status. When somebody has, it is no child any more. Should its
/// number belong to another child by then, that one is waited for as well.
#[cfg(unix)]
fn is_gone(id: u32) -> bool {
    has_exited(id).unwrap_or_else(|error| error.raw_os_error() == Some(libc::ECHILD))
}

/// Nothing starts behind a fence there.
#[cfg(not(unix))]
fn is_gone(_id: u32) -> bool {
    true
}

/// Whether our child `id` ended. Its status stays unread, so it still holds its number.
#[cfg(unix)]
pub(super) fn has_exited(id: u32) -> std::io::Result<bool> {
    // SAFETY: an all-zero siginfo_t is valid, and the call writes to nothing else.
    let (result, info) = unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        let result = libc::waitid(libc::P_PID, id as libc::id_t, &mut info, options);
        (result, info)
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the call filled info. The number in it stays zero while the child runs.
    Ok(unsafe { info.si_pid() } != 0)
}

#[cfg(all(test, unix))]
#[path = "watch_tests.rs"]
mod tests;
