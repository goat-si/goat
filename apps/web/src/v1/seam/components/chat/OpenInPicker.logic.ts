// Seam (lane P3-F / Wave 3-3): adapted from v1 apps/web/src/components/chat/OpenInPicker.logic.ts @916b5cc.
// Shows the file viewer's OpenInPicker when live desktop editor discovery reports available editors on the local target.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

import { type RemoteOpenState, useRemoteOpenState } from "../../remoteOpen";
import { useDesktopAvailableEditors } from "../../state/shell";
import { useRemoteThreadMachine } from "../../goat2/remote/RemoteSurfaceNotice";
import { useTimelineThreadId } from "../../goat2/timeline/threadContext";

function hasOpenInTarget(isPrimary: boolean, remote: RemoteOpenState): boolean {
  return isPrimary || remote.mode !== "local-exec" || remote.desktopService === true;
}

export function useFileOpenInTarget(
  environmentId: EnvironmentId,
  primaryEnvironmentId: EnvironmentId | null,
): boolean {
  const threadId = useTimelineThreadId();
  const remoteMachine = useRemoteThreadMachine(threadId);
  const remote = useRemoteOpenState(environmentId);
  const { editors } = useDesktopAvailableEditors();
  if (remoteMachine !== null) return false;
  return editors.length > 0 && hasOpenInTarget(environmentId === primaryEnvironmentId, remote);
}

export function useThreadOpenInPicker(
  environmentId: EnvironmentId,
  primaryEnvironmentId: EnvironmentId | null,
  projectName: string | undefined,
) {
  const threadId = useTimelineThreadId();
  const remoteMachine = useRemoteThreadMachine(threadId);
  const remote = useRemoteOpenState(environmentId);
  const { editors } = useDesktopAvailableEditors();
  return {
    showOpenInPicker:
      remoteMachine === null &&
      Boolean(projectName) &&
      editors.length > 0 &&
      hasOpenInTarget(environmentId === primaryEnvironmentId, remote),
    availableEditors: remoteMachine === null ? editors : [],
  };
}
