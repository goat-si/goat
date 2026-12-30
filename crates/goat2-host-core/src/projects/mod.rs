//! Moved to goat2-host-projects (PART_HOT Wave 1c); `crate::projects::...` keeps resolving.
//!
//! The three glue files below take the running host or reach core, the store, the sandbox or the
//! api types, so they stay in the facade at their old paths (PART_HOT sections 2 and 4); `goat_file`
//! is the Wave 1b shim to goat2-host-worktree.

pub use goat2_host_projects::*;

pub mod auto_pull;
pub mod frames;
pub use goat2_host_worktree::projects::goat_file;
pub mod scripts;

pub use auto_pull::{
    AutoPullOutcome, run_auto_pull_for_project, run_auto_pull_for_project_id, sweep_auto_pull,
};
pub use scripts::{
    OBSERVED_CHECK_OUTPUT_TAIL_CHARS, OBSERVED_CHECK_OUTPUT_TAIL_LINES, OBSERVED_CHECK_TIMEOUT,
    ObservedCheck, ObservedCheckSkipReason, ObservedCheckState, ObservedCheckStatus,
    ProjectScripts, RunningScriptProcess, append_output_tail, check_project_script,
    settle_project_script, stop_on_settle_scripts,
};

// Projects tests that need the facade (a whole `Host`, core, the store, engines or the glue files
// above), split out of `projects/tests.rs` when the rest moved.
#[cfg(test)]
mod host_tests;
