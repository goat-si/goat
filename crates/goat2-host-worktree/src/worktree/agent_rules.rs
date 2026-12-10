//! Pinned worktree instructions: the disk rules GOAT adds to the instructions of an agent whose
//! thread runs in a GOAT-managed worktree, followed by the repository's own `worktree.agentRules`
//! from `goat.json`. Built only for those threads, so sessions elsewhere carry none of this text.
//! The Settings > Storage preview renders the same block from
//! `packages/contracts-rs/src/worktreeAgentRules.ts`; both are checked against
//! `packages/contracts-rs/test/worktreeAgentRules.fixture.json`.

use std::path::Path;

use goat2_contracts::{ThreadEnvMode, ThreadWorkspace};

/// The built-in rules for every managed worktree thread, in order.
pub const BUILT_IN_WORKTREE_RULES: [&str; 4] = [
    "Build inside this worktree's own output folders (target/, node_modules/); never share a target folder with another checkout or clone the repository again.",
    "Run targeted builds and tests (the crate or package you changed) before whole-workspace ones, and stop and report when free disk runs low.",
    "Leave other worktrees, shared caches and package stores alone; GOAT creates and removes worktrees, so never run git worktree add, remove or prune yourself.",
    "Before you finish, delete scratch files and stop processes you started.",
];

/// Formats the pinned block: the built-in rules, then `project_rules` (already sanitized by the
/// `goat.json` reader) under their own heading when there are any.
pub fn format_pinned_worktree_instructions(project_rules: &[String]) -> String {
    let mut out = String::from(
        "<worktree_rules>\nThis thread runs in a GOAT-managed git worktree; GOAT owns its lifetime.\n",
    );
    for rule in BUILT_IN_WORKTREE_RULES {
        out.push_str("- ");
        out.push_str(rule);
        out.push('\n');
    }
    if !project_rules.is_empty() {
        out.push_str("Project rules (goat.json worktree.agentRules):\n");
        for rule in project_rules {
            out.push_str("- ");
            out.push_str(rule);
            out.push('\n');
        }
    }
    out.push_str("</worktree_rules>");
    out
}

/// The pinned block for a thread whose workspace is a GOAT-managed worktree, reading
/// `worktree.agentRules` from that worktree's `goat.json` (or legacy `t3.json`); `None` for every
/// other thread (shared checkout, an existing worktree GOAT does not manage, no workspace). A
/// missing or invalid project file leaves only the built-in rules.
pub fn pinned_worktree_instructions(workspace: Option<&ThreadWorkspace>) -> Option<String> {
    let workspace = workspace.filter(|w| w.managed && w.mode == ThreadEnvMode::Worktree)?;
    let path = workspace
        .worktree_path
        .as_deref()
        .filter(|p| !p.trim().is_empty())?;
    let rules = crate::projects::load_goat_project_file(Path::new(path))
        .and_then(|file| file.worktree)
        .and_then(|worktree| worktree.agent_rules)
        .unwrap_or_default();
    Some(format_pinned_worktree_instructions(&rules))
}

#[cfg(test)]
#[path = "agent_rules_tests.rs"]
mod tests;
