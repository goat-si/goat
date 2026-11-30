//! Finished-run thread forks and merge-back (Part 5, lane P5-K).

use crate::api::{CommandError, Reason};

pub(crate) mod coordinator;
pub(crate) mod history;
pub(crate) mod merge;
pub(crate) mod merge_receipt;
pub(crate) mod merge_summary;
pub(crate) mod source;

pub(crate) type ForkResult<T> = Result<T, Box<CommandError>>;

fn command_error(reason: Reason, message: impl Into<String>) -> Box<CommandError> {
    Box::new(crate::api::command_error(reason, message))
}

#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod source_tests;
