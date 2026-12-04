//! Finished-run thread forks and merge-back (Part 5, lane P5-K).

pub(crate) mod coordinator;
pub(crate) use goat2_host_ports::core::fork::history;
pub(crate) mod merge;
pub(crate) mod merge_receipt;
pub(crate) mod merge_summary;
pub(crate) use goat2_host_ports::core::fork::source;

// `history` and `source` (pure over the thread store; the WebSocket router pages history) live in goat2-host-ports
// (PART_HOT Wave 2 W2-ports) with the two helpers they share with the rest of `fork`.
pub(crate) use goat2_host_ports::core::fork::{ForkResult, command_error};
