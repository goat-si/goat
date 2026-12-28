//! Checks of who is at the other end of a local connection.
//!
//! Such a check asks the file system or the kernel and can stall. It runs on the blocking pool, so it never holds up an
//! async worker. At most [MAX_CHECKS] run at once and each caller waits at most [CHECK_LIMIT], its place in the queue
//! included. A check that stalls keeps its place until it ends, so stalled checks can never take the whole pool.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::sync::Semaphore;

const MAX_CHECKS: usize = 4;
const CHECK_LIMIT: Duration = Duration::from_secs(10);

/// The check gave no answer. The peer counts as unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerCheckFailure {
    TimedOut,
    Interrupted,
}

pub(crate) struct PeerChecks {
    places: Arc<Semaphore>,
    limit: Duration,
}

impl PeerChecks {
    pub(crate) fn new(places: usize, limit: Duration) -> Self {
        Self {
            places: Arc::new(Semaphore::new(places)),
            limit,
        }
    }

    /// The one set of places every connection of this process shares.
    pub(crate) fn shared() -> &'static Self {
        static SHARED: LazyLock<PeerChecks> =
            LazyLock::new(|| PeerChecks::new(MAX_CHECKS, CHECK_LIMIT));
        &SHARED
    }

    pub(crate) async fn run<T: Send + 'static>(
        &self,
        check: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, PeerCheckFailure> {
        let checked = async {
            let place = Arc::clone(&self.places)
                .acquire_owned()
                .await
                .map_err(|_| PeerCheckFailure::Interrupted)?;
            tokio::task::spawn_blocking(move || {
                // Kept until the check ends, also when nobody waits for it any more.
                let _place = place;
                check()
            })
            .await
            .map_err(|_| PeerCheckFailure::Interrupted)
        };
        tokio::time::timeout(self.limit, checked)
            .await
            .unwrap_or(Err(PeerCheckFailure::TimedOut))
    }
}

/// The user that holds the other end of a Unix socket.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn peer_uid(socket: BorrowedFd<'_>) -> io::Result<u32> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let size = libc::socklen_t::try_from(size_of::<libc::ucred>()).map_err(io::Error::other)?;
    let mut len = size;
    // SAFETY: `peer` and `len` are live for the call, and `len` is the size of `peer`.
    let answer = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &raw mut len,
        )
    };
    if answer != 0 {
        return Err(io::Error::last_os_error());
    }
    if len != size {
        return Err(io::Error::other("the peer's credentials are incomplete"));
    }
    Ok(peer.uid)
}

/// The user that holds the other end of a Unix socket.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) fn peer_uid(socket: BorrowedFd<'_>) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both results are live for the call.
    if unsafe { libc::getpeereid(socket.as_raw_fd(), &raw mut uid, &raw mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

#[cfg(test)]
#[path = "peer_check_tests.rs"]
mod tests;
