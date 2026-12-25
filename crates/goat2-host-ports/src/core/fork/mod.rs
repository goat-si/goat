//! Fork history (moved from goat2-host `core/fork/`, PART_HOT Wave 2 W2-ports): what a fork inherits,
//! read from the thread store; the WebSocket router pages it.

use crate::api::{CommandError, Reason};

pub mod history;
pub mod merge;
pub mod merge_receipt;
pub mod merge_summary;
pub mod portable_input;
pub mod source;

pub type ForkResult<T> = Result<T, Box<CommandError>>;

pub fn command_error(reason: Reason, message: impl Into<String>) -> Box<CommandError> {
    Box::new(crate::api::command_error(reason, message))
}

#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod source_tests;
