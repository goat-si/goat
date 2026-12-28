//! The skills a live session reported, beside what a workspace check found.

use std::path::Path;

use goat2_contracts::ServerProviderSkill;
use goat2_host_kit::workspace_policy::for_path;

use super::WorkspaceInventory;

/// Drivers whose workspace check leaves out the skills of a workspace the person does not trust. Their
/// sessions still list those.
const TRUST_CHECKED_DRIVERS: &[&str] = &["grok", "fx"];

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

/// Leaves out what the workspace check of the same driver leaves out.
pub(super) fn drop_distrusted(
    skills: &mut Vec<ServerProviderSkill>,
    driver: Option<&str>,
    cwd: &str,
) {
    if !driver.is_some_and(|driver| TRUST_CHECKED_DRIVERS.contains(&driver)) {
        return;
    }
    let distrusted = |path: &Path| for_path(path).untrusted_project;
    let workspace = distrusted(Path::new(cwd));
    skills.retain(|skill| {
        let path = Path::new(&skill.path);
        let theirs = workspace && skill.scope.as_deref() == Some("project");
        !(theirs || path.is_absolute() && distrusted(path))
    });
}

#[cfg(test)]
#[path = "live_skills_tests.rs"]
mod tests;
