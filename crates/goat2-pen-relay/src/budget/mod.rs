//! Memory budgets: what every socket's queued and partly read messages hold together and per source, read
//! allowances, and each socket's outbound queue (per-session tracking, pong slack, write timeouts), so slow readers
//! cannot grow the process past its memory limit.
//!
//! Ports: `pen/internal/relayserver/outq.go` and the `queued`, `reading` and `shares` accounting of
//! `relayserver.go` (`Queued`, `Reading`, `shareLocked`).
//!
//! Owner: lane P3-A.
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

use crate::contract::or_default;

mod outq;
mod pool;
mod read;

pub use outq::{
    Abort, CLOSE_HANDSHAKE_WAIT, ITEM_OVERHEAD, OutQueue, SESSION_FRAME_COST, SESSION_FRAME_ROOM,
    WriteFuture, WsWriter,
};
pub use pool::{
    Budget, FIRST_GROWTH, FIRST_READ_BUFFER, Pool, READ_ALLOWANCE, Shares, Source, alloc_size,
    go_cap,
};
pub use read::{OverBudget, ReadMeter, read_charge};

/// Queued and partly read messages of all sockets (`DefaultMaxQueued`).
pub const DEFAULT_MAX_QUEUED: usize = 192 << 20;
/// One source's part of it (`DefaultMaxQueuedPerSource`).
pub const DEFAULT_MAX_QUEUED_PER_SOURCE: usize = 16 << 20;
/// Messages being read past each socket's read allowance (`DefaultMaxReading`); one source holds at most an eighth.
pub const DEFAULT_MAX_READING: usize = 32 << 20;

/// `MaxQueued`, `MaxQueuedPerSource`, `MaxReading`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BudgetConfig {
    pub max_queued: usize,
    pub max_queued_per_source: usize,
    pub max_reading: usize,
}

impl BudgetConfig {
    pub fn max_queued(&self) -> usize {
        or_default(self.max_queued, DEFAULT_MAX_QUEUED)
    }

    /// Never more than [`BudgetConfig::max_queued`] (`maxPerSource`).
    pub fn max_per_source(&self) -> usize {
        or_default(self.max_queued_per_source, DEFAULT_MAX_QUEUED_PER_SOURCE).min(self.max_queued())
    }

    pub fn max_reading(&self) -> usize {
        or_default(self.max_reading, DEFAULT_MAX_READING)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_default_as_go_and_a_source_never_gets_more_than_the_total() {
        let zero = BudgetConfig::default();
        assert_eq!(
            (zero.max_queued(), zero.max_per_source(), zero.max_reading()),
            (192 << 20, 16 << 20, 32 << 20)
        );
        let small = BudgetConfig {
            max_queued: 1 << 20,
            ..BudgetConfig::default()
        };
        assert_eq!(small.max_per_source(), 1 << 20);
        let set = BudgetConfig {
            max_queued: 8 << 20,
            max_queued_per_source: 2 << 20,
            max_reading: 4 << 20,
        };
        assert_eq!(
            (set.max_queued(), set.max_per_source(), set.max_reading()),
            (8 << 20, 2 << 20, 4 << 20)
        );
    }
}
