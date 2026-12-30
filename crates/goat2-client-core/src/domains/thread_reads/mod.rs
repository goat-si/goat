//! Marking threads read from a phone: what waits to be sent, and how a waiting read shows.
//!
//! Pure state without I/O or clocks, shared by the iOS and Android apps. The web client keeps its own in
//! `apps/web/src/threads/remoteReadSync.ts` and `readState.ts`.

mod queue;
#[cfg(test)]
mod tests;

pub use queue::{
    MAX_WAITING_READS, READS_PER_COMMAND, ReadAnswer, ReadCommand, ReadMark, ReadOutcome,
    ReadQueue, ReadRoute, shows_unread,
};
