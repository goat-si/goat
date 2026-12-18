//! A clock that stops while the machine sleeps, so wake detection (P2-C's `wake.go`) can see a wall clock that ran
//! ahead of it. On Linux and macOS `std::time::Instant` is that clock (`CLOCK_MONOTONIC` and `CLOCK_UPTIME_RAW`
//! do not advance in suspend, as Go's monotonic clock); on Windows it is `QueryUnbiasedInterruptTime`.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/awake_unix.go`, `awake_windows.go`.

use std::time::Duration;

/// Time awake since the clock was made.
#[derive(Debug, Clone, Copy)]
pub struct AwakeClock {
    #[cfg(not(windows))]
    start: std::time::Instant,
    #[cfg(windows)]
    start: u64,
}

impl Default for AwakeClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
fn unbiased_100ns() -> u64 {
    let mut t = 0u64;
    // SAFETY: t is a valid u64 the call writes.
    unsafe {
        windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut t);
    }
    t
}

impl AwakeClock {
    pub fn new() -> Self {
        AwakeClock {
            #[cfg(not(windows))]
            start: std::time::Instant::now(),
            #[cfg(windows)]
            start: unbiased_100ns(),
        }
    }

    /// Time awake since [`AwakeClock::new`].
    pub fn elapsed(&self) -> Duration {
        #[cfg(not(windows))]
        {
            self.start.elapsed()
        }
        #[cfg(windows)]
        {
            Duration::from_nanos(
                unbiased_100ns()
                    .saturating_sub(self.start)
                    .saturating_mul(100),
            )
        }
    }
}
