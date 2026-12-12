//! Wire types for importing GOAT 1 thread history into GOAT 2 (`import_goat1_threads`,
//! `goat2 import goat1`, #5518).
//!
//! The report carries counts and GOAT 1 thread ids only: never a path, message text or attachment
//! name.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Most problems one report lists; `problemsTruncated` says when more happened.
pub const GOAT1_IMPORT_MAX_PROBLEMS: usize = 50;

/// One GOAT 1 thread, or part of one, the import could not bring over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Goat1ImportProblem {
    /// The GOAT 1 thread id.
    pub thread_id: String,
    /// What went wrong, without message text or paths.
    pub detail: String,
}

/// Summary of an import from a GOAT 1 data folder (`command_result.value.goat1Import`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Goat1ImportReport {
    /// Nothing was written: the counts say what an import would do.
    pub dry_run: bool,
    /// GOAT 1 threads in the source database that were not deleted there.
    pub threads_found: u32,
    /// Threads imported (on a dry run: that would be).
    pub threads_imported: u32,
    /// Threads left alone because GOAT 2 already has a thread with their id (an earlier import).
    pub threads_already_present: u32,
    /// Threads that could not be imported; each is named in `problems`.
    pub threads_failed: u32,
    /// Runs written into the imported threads.
    pub runs_imported: u32,
    /// Finished items written into the imported threads.
    pub items_imported: u32,
    /// Items left out: kinds GOAT 2 has no item for, items outside any run, and items that did
    /// not convert.
    pub items_skipped: u32,
    /// GOAT 1 projects matched to an existing GOAT 2 project with the same folder.
    pub projects_matched: u32,
    /// GOAT 2 projects created for GOAT 1 projects whose folder still exists.
    pub projects_created: u32,
    /// Attachment files copied into the imported threads.
    pub attachments_copied: u32,
    /// Attachments left out: the file was missing, not a plain file, or over the size limit.
    pub attachments_skipped: u32,
    /// At most [GOAT1_IMPORT_MAX_PROBLEMS] entries.
    pub problems: Vec<Goat1ImportProblem>,
    /// More problems happened than `problems` lists.
    pub problems_truncated: bool,
}

impl Goat1ImportReport {
    /// Record a problem, keeping at most [GOAT1_IMPORT_MAX_PROBLEMS].
    pub fn problem(&mut self, thread_id: impl Into<String>, detail: impl Into<String>) {
        if self.problems.len() < GOAT1_IMPORT_MAX_PROBLEMS {
            self.problems.push(Goat1ImportProblem {
                thread_id: thread_id.into(),
                detail: detail.into(),
            });
        } else {
            self.problems_truncated = true;
        }
    }
}
