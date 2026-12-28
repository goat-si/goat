//! Host-bound automatic pull helpers (pure logic lives in `goat2_host_projects::auto_pull`).

use goat2_contracts::ProjectId;

use crate::core::Host;
use crate::worktree::git::Git;

pub use goat2_host_projects::auto_pull::*;

/// Runs automatic pull for a single project registered on `host`.
pub async fn run_auto_pull_for_project_id(
    host: &Host,
    project_id: &ProjectId,
) -> Option<AutoPullOutcome> {
    let project = {
        let Ok(projects) = host.inner.forge.projects() else {
            return None;
        };
        projects.get(project_id, true)?
    };
    Some(run_auto_pull_for_project(&Git::default(), &project).await)
}

/// Sweeps every live project registered on `host` and runs `auto_pull` for enabled projects.
pub async fn sweep_auto_pull(host: &Host) -> Vec<(ProjectId, AutoPullOutcome)> {
    let list = {
        let Ok(projects) = host.inner.forge.projects() else {
            return Vec::new();
        };
        projects.list(false)
    };
    let git = Git::default();
    let mut results = Vec::with_capacity(list.len());
    for project in list {
        let outcome = sweep_auto_pull_for_project(&git, &project).await;
        results.push((project.id, outcome));
    }
    results
}
