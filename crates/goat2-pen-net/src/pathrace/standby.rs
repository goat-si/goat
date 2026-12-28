//! When a race may dial its standby relays: once every primary relay failed, or once they stayed silent for
//! [`crate::limits::STANDBY_PRIMARY_FAILOVER_TIMEOUT`]. The path race and the socket race share this rule.

use std::sync::Mutex;
use std::time::Duration;

use super::standby_backoff::StandbyDial;
use crate::clock::{Cancel, SharedClock};
use crate::conn::close_code;

/// The primary relays of one race and how they failed.
#[derive(Debug)]
pub(crate) struct PrimaryWatch {
    st: Mutex<Primaries>,
    all_failed: Cancel,
}

#[derive(Debug)]
struct Primaries {
    left: usize,
    offline: bool,
}

/// What a standby relay does after its wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandbyTurn {
    /// Dial it.
    Dial,
    /// The peer was offline there a moment ago: count it as offline without a dial.
    CoolingDown,
    /// The race ended first.
    Over,
}

impl PrimaryWatch {
    /// A race with `n` primary relays; with none the standby relays need not wait.
    pub(crate) fn new(n: usize) -> Self {
        let all_failed = Cancel::new();
        if n == 0 {
            all_failed.cancel();
        }
        Self {
            st: Mutex::new(Primaries {
                left: n,
                offline: false,
            }),
            all_failed,
        }
    }

    /// One primary relay failed with `code` (0 when it had none).
    pub(crate) fn failed(&self, code: u16) {
        let mut st = self
            .st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.offline |= code == close_code::OFFLINE;
        st.left = st.left.saturating_sub(1);
        if st.left == 0 {
            self.all_failed.cancel();
        }
    }

    /// Waits for a standby relay's turn. `over` are the tokens that end the race.
    pub(crate) async fn standby_turn(
        &self,
        clock: &SharedClock,
        wait: Duration,
        over: [&Cancel; 2],
        backoff: Option<&StandbyDial>,
    ) -> StandbyTurn {
        let silent = clock.sleep(wait);
        tokio::select! {
            biased;
            () = over[0].cancelled() => return StandbyTurn::Over,
            () = over[1].cancelled() => return StandbyTurn::Over,
            () = self.all_failed.cancelled() => {}
            () = silent => {}
        }
        let offline = self
            .st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .offline;
        if backoff.is_none_or(|b| b.allows(offline)) {
            StandbyTurn::Dial
        } else {
            StandbyTurn::CoolingDown
        }
    }
}
