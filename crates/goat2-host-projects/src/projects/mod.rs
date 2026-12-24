//! Projects (Part 5, lane P5-P): the host's `projects.json` and the `goat.json` a repository may carry.
//!
//! PRD part5/projects.md section 2: every project lives in one small file, `<dataDir>/projects.json`
//! ([goat2_contracts::ProjectsFile]), replaced through a temporary file and a rename like `card.json`.
//! Startup reads it once; `goat.json` is read when a thread of that project starts ([goat_file]).
//!
//! Lifted from GOAT v1 at 916b5ccc1b2 (see `docs/PROVENANCE.md`):
//! - [commands]: `apps/server/src/orchestration-v2/ProjectCommands.ts` (`planProjectCommand`) folded with
//!   `orchestration-v2/ProjectStore.ts` `apply`, so a command yields the next project row directly.
//! - [service]: `apps/server/src/project/ProjectService.ts` (create, bootstrap, update, delete, lookups and
//!   their errors) over an in-memory list kept in `projects.json` instead of v1's SQLite projection.
//! - [paths]: `apps/server/src/workspace/WorkspacePaths.ts` `normalizeWorkspaceRoot`, plus the PRD's real
//!   path and case-insensitive folder check.
//! - [goat_file]: `apps/server/src/project/GoatProjectFileLoader.ts` and v1's lenient JSON reader
//!   (`packages/shared/src/schemaJson.ts:159-178`).

pub mod auto_pull;
pub mod clone;
pub mod clone_cleanup;
#[cfg(not(unix))]
pub mod clone_fallback;
pub mod clone_policy;
pub mod clone_tracker;
#[cfg(unix)]
pub mod clone_unix_fd;
pub mod commands;
pub mod frames;
pub use goat2_host_worktree::projects::goat_file;
mod goat1;
pub mod named;
pub mod paths;
pub mod repository_identity;
pub mod script_lifecycle;
pub mod scripts;
pub mod secret_providers;
pub mod service;
pub mod task_folder;

pub use clone_tracker::{ProjectCloneTracker, StartProjectCloneRequest};
pub use commands::{ProjectCommand, ProjectCreate, ProjectKey, ProjectPatch, Rejection};
pub use goat_file::load_goat_project_file;
pub use paths::WorkspaceRootError;
pub use service::{
    DELETED_PROJECT_RETENTION_DAYS, PROJECT_RECEIPT_RETENTION_HOURS, PROJECT_RECEIPTS_MAX,
    PROJECTS_FILE_NAME, ProjectThreads, Projects, ProjectsError, ProjectsOptions,
    infer_project_title_from_path,
};

#[cfg(test)]
mod clone_policy_tests;
#[cfg(test)]
mod clone_race_tests;
#[cfg(test)]
mod clone_tests;
#[cfg(test)]
mod repository_identity_tests;
#[cfg(test)]
mod task_folder_tests;
#[cfg(test)]
mod tests;
