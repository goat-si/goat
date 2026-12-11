// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 components/AddProjectToMachineDialog.tsx @916b5ccc1b2 (clone a
// project onto another machine). GOAT 2 runs on one machine (Part 2 machines lane): useAddProjectTargets offers no target,
// so the request never opens.
import type { EnvironmentId, ScopedProjectRef } from "@goat2/contracts";

export interface AddProjectToMachineRequest {
  readonly projectRef: ScopedProjectRef;
  readonly targetEnvironmentId: EnvironmentId | null;
}
export function openAddProjectToMachine(_request: AddProjectToMachineRequest): void {}
