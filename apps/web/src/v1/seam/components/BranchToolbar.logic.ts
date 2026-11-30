// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/BranchToolbar.logic.ts @916b5cc. The sidebar row only needs resolveLocalCheckoutBranchMismatch (copied verbatim, BranchToolbar.logic.ts:263-277) and EnvMode; the rest is the branch toolbar GOAT 2 does not have.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Schema from "effect/Schema";

export const EnvMode = Schema.Literals(["local", "worktree"]);
export type EnvMode = typeof EnvMode.Type;

export function resolveLocalCheckoutBranchMismatch(input: {
  effectiveEnvMode: EnvMode;
  activeWorktreePath: string | null;
  activeThreadBranch: string | null;
  currentGitBranch: string | null;
}): { threadBranch: string; currentBranch: string } | null {
  const { effectiveEnvMode, activeWorktreePath, activeThreadBranch, currentGitBranch } = input;
  if (effectiveEnvMode !== "local" || activeWorktreePath !== null) {
    return null;
  }
  if (!activeThreadBranch || !currentGitBranch || activeThreadBranch === currentGitBranch) {
    return null;
  }
  return { threadBranch: activeThreadBranch, currentBranch: currentGitBranch };
}

/** G20 (lifted CommandPalette): label for an environment option in the Add Project picker. */
export function resolveEnvironmentOptionLabel(input: {
  readonly isPrimary: boolean;
  readonly environmentId: string;
  readonly runtimeLabel: string;
}): string {
  const trimmed = input.runtimeLabel.trim();
  if (trimmed.length > 0) return trimmed;
  return input.isPrimary ? "Local" : input.environmentId;
}
