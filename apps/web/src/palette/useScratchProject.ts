// "No project" uses the selected machine's default folder. Preserve that machine when opening the draft.
import type { EnvironmentProject } from "@goat2/client/runtime/state/models";
import type { EnvironmentId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { beginNewThreadDraft, draftEnvironmentId, remoteMachineForEnvironment, GOAT2_SCRATCH_PROJECT, GOAT2_SCRATCH_ROOT, targetNewThread } from "../newThreadDraft";
import { currentPalettePort } from "../palette/palettePort";

const actions = {
  scratchWorkspaceRootFor: (environmentId: EnvironmentId | null): string | null =>
    environmentId === null ? null : GOAT2_SCRATCH_ROOT,
  scratchEnvironmentId: (fallback: EnvironmentId | null): EnvironmentId | null =>
    fallback ?? draftEnvironmentId(),
  openScratchProject: async (environmentId: EnvironmentId, _failureTitle?: string): Promise<EnvironmentProject | null> =>
    environmentId === GOAT2_ENVIRONMENT_ID ? GOAT2_SCRATCH_PROJECT : { ...GOAT2_SCRATCH_PROJECT, environmentId },
  startScratchThread: async (environmentId: EnvironmentId) => {
    const machine = remoteMachineForEnvironment(environmentId);
    const intent = machine ? { intent: "explicit", machine } as const : { intent: "default" } as const;
    beginNewThreadDraft(intent);
    targetNewThread({ environmentId, projectId: GOAT2_SCRATCH_PROJECT.id });
    currentPalettePort()?.openNewThread(intent);
  },
};

export function useScratchProject() {
  return actions;
}
