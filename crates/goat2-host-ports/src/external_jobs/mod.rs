//! External jobs: what outside MCP clients started, grouped into units of work
//! (docs/design/devlog/2026-12-24-external-mcp-jobs.md).
//!
//! [ExternalJobStore] keeps the jobs and which thread belongs to which, in `<dataDir>/external_jobs.sqlite`.
//! [views] adds the live counts from the threads' cards. A job is not a thread and grants nothing.

mod db;
pub mod origin;
mod store;
pub mod views;

pub use store::{
    BRANCH_WINDOW_MS, Binding, ExternalJobStore, JOBS_PER_ORIGIN_MAX, JobError, JobRow,
    JobSelector, JobThread, NewJob, Placement,
};

#[cfg(test)]
#[path = "origin_tests.rs"]
mod origin_tests;
#[cfg(test)]
#[path = "store_tests.rs"]
mod store_tests;
