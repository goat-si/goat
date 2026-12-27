//! Workflow runs and other native work of a thread, ready to draw: the current phase, which agents to
//! list, what failed, and what a person can do.
//!
//! The functions are pure and return states and counts, never display text. The only texts are ones
//! the workflow itself wrote. `errors` cleans one failure, `view` projects one run, and `live` keeps
//! the running work of one open thread (`thread_live_work`).

mod errors;
mod live;
mod view;

#[cfg(test)]
mod tests;

pub use errors::clean_failure;
pub use live::{LiveWorkView, ThreadLiveWorkState, project_live_work};
pub use view::{
    INLINE_FAILURES, VISIBLE_AGENTS, WorkflowAgentView, WorkflowFailureView, WorkflowPhaseState,
    WorkflowPhaseView, WorkflowRunViewModel, project_workflow_item, project_workflow_run,
};
