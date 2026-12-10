// Pinned worktree instructions, as the host adds them to agents in GOAT-managed worktrees
// (crates/goat2-host-worktree/src/worktree/agent_rules.rs). Settings > Storage previews them from here; both
// sides render test/worktreeAgentRules.fixture.json, so a change to one without the other fails a test.

/** The built-in rules for every managed worktree thread, in order. */
export const BUILT_IN_WORKTREE_RULES: readonly string[] = [
  "Build inside this worktree's own output folders (target/, node_modules/); never share a target folder with another checkout or clone the repository again.",
  "Run targeted builds and tests (the crate or package you changed) before whole-workspace ones, and stop and report when free disk runs low.",
  "Leave other worktrees, shared caches and package stores alone; GOAT creates and removes worktrees, so never run git worktree add, remove or prune yourself.",
  "Before you finish, delete scratch files and stop processes you started.",
];

/** The pinned block: the built-in rules, then the repository's goat.json `worktree.agentRules` (already sanitized). */
export function formatPinnedWorktreeInstructions(projectRules: readonly string[]): string {
  const lines = ["<worktree_rules>", "This thread runs in a GOAT-managed git worktree; GOAT owns its lifetime."];
  for (const rule of BUILT_IN_WORKTREE_RULES) lines.push(`- ${rule}`);
  if (projectRules.length > 0) {
    lines.push("Project rules (goat.json worktree.agentRules):");
    for (const rule of projectRules) lines.push(`- ${rule}`);
  }
  lines.push("</worktree_rules>");
  return lines.join("\n");
}
