// Seam (G20) for v1 apps/web/src/hooks/useNewProject.ts @916b5ccc1b2:
// Creating an empty git repo from a name is not wired on the host yet.
import type { EnvironmentId } from "@goat2/contracts";
import type { NewProjectPublishTarget } from "@goat2/client-runtime/operations/projects";

export function useNewProject() {
  return async (_input: {
    readonly environmentId: EnvironmentId;
    readonly name: string;
    readonly publishTo: NewProjectPublishTarget | null;
  }): Promise<boolean> => false;
}
