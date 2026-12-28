//! The skills a live session reported, beside what a workspace check found.

use std::path::Path;

use goat2_contracts::ServerProviderSkill;
use goat2_host_kit::workspace_policy::for_path;

use super::{ACP_REGISTRY, WorkspaceInventory};
use crate::engine::acp::{ANTIGRAVITY, FX, GROK};

/// Drivers whose sessions also list the skills of the workspace they run in.
const WORKSPACE_SKILL_DRIVERS: &[&str] = &[GROK, FX, ANTIGRAVITY, ACP_REGISTRY];
/// Scopes that are not the workspace. Any other one, or none, can be.
const OUTSIDE_SCOPES: &[&str] = &["user", "builtin", "plugin"];

/// Whether a report leaves the skills open: an agent that lists only commands reports none.
pub(super) fn says_nothing(skills: &[ServerProviderSkill]) -> bool {
    skills.is_empty()
}

/// Keeps a session's report in the row, when the row's skills came from a session too. The skills of a
/// workspace check stay for the time after the session.
pub(super) fn take_report(item: &mut WorkspaceInventory, skills: &[ServerProviderSkill]) {
    if item.skills_from_session {
        item.snapshot.skills = skills.to_vec();
        item.skills_inherited = says_nothing(skills);
    }
}

/// In a workspace the person does not trust, keeps only skills known to come from elsewhere.
pub(super) fn drop_distrusted(
    skills: &mut Vec<ServerProviderSkill>,
    driver: Option<&str>,
    cwd: &str,
) {
    if !driver.is_some_and(|driver| WORKSPACE_SKILL_DRIVERS.contains(&driver)) {
        return;
    }
    let distrusted = |path: &Path| for_path(path).untrusted_project;
    let workspace = distrusted(Path::new(cwd));
    skills.retain(|skill| {
        let path = Path::new(&skill.path);
        let outside = (skill.scope.as_deref()).is_some_and(|s| OUTSIDE_SCOPES.contains(&s));
        let theirs = workspace && !outside;
        !(theirs || path.is_absolute() && distrusted(path))
    });
}

#[cfg(test)]
#[path = "live_skills_tests.rs"]
mod tests;
