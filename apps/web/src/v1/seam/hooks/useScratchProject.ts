// Seam (lane F, owner new-thread brief part 1) for v1 apps/web/src/hooks/useScratchProject.ts @916b5ccc1b2: v1 asks an
// environment for its scratch folder (availableScratchWorkspaceRoot) and opens a scratch project there. GOAT 2's one
// environment has the host's default folder (a thread started without cwd), offered as the "No project" project
// (seam goat2/newThreadDraft.ts GOAT2_SCRATCH_PROJECT); opening it needs no host call.
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import type { EnvironmentId } from "@goat/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { GOAT2_SCRATCH_PROJECT, GOAT2_SCRATCH_ROOT, targetNewThread } from "../goat2/newThreadDraft";

const actions = {
  scratchWorkspaceRootFor: (environmentId: EnvironmentId | null): string | null => (environmentId === GOAT2_ENVIRONMENT_ID ? GOAT2_SCRATCH_ROOT : null),
  scratchEnvironmentId: (_fallback: EnvironmentId | null): EnvironmentId | null => GOAT2_ENVIRONMENT_ID,
  openScratchProject: async (_environmentId: EnvironmentId, _failureTitle?: string): Promise<EnvironmentProject | null> => GOAT2_SCRATCH_PROJECT,
  startScratchThread: async (_environmentId: EnvironmentId) => {
    targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: GOAT2_SCRATCH_PROJECT.id });
  },
};

export function useScratchProject() {
  return actions;
}
