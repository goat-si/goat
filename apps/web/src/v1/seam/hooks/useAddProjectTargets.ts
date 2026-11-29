// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 hooks/useAddProjectTargets.ts @916b5ccc1b2. GOAT 2 runs on one
// machine, so there is no other machine to add a project to (v1 returns [] when no environment qualifies).
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import type { EnvironmentOption } from "../../components/BranchToolbar.logic";

export type AddProjectTarget = Pick<EnvironmentOption, "environmentId" | "label" | "machine">;
const NONE: readonly AddProjectTarget[] = [];
export function useAddProjectTargets(
  _project: EnvironmentProject | null,
  _projectEnvironments: readonly Pick<EnvironmentOption, "environmentId">[] | undefined,
): readonly AddProjectTarget[] {
  return NONE;
}
