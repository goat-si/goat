//! The native subagents and workflows of one engine session, as a host tracks them from
//! [crate::EngineEvent::SubagentUpdate] and their items. State only: the host redacts, stores and
//! sends.
//!
//! [NativeWork] holds the list of what runs, what of it keeps the engine alive, and the started items
//! whose end the host may have to store itself. [NativeWorkFeed] decides when a changed list is sent.
//! [stop_native_task] stops one task.

mod calls;
mod feed;
mod list;
mod rows;
mod state;

pub use calls::{StopTarget, missing_output, stop_native_task};
pub use feed::{LIVE_WORK_EVERY, NativeTask, NativeTaskState, NativeWorkFeed, NextSend};
pub use list::{NewWork, WorkChange};
pub use state::{Ends, NativeWork, SubagentReport};

/// Most running tasks, and most started rows of a kind, kept for one thread.
const KEPT: usize = 1024;

#[cfg(test)]
#[path = "native_work/tests.rs"]
mod tests;
