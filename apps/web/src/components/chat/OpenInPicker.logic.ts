import type { EnvironmentId } from "@goat2/contracts";

import { type RemoteOpenState, useRemoteOpenState } from "../../remoteOpen";
import { useDesktopAvailableEditors } from "../../state/shell";
import { useRemoteThreadMachine } from "../../remote/RemoteSurfaceNotice";
import { useTimelineThreadId } from "../../timeline/threadContext";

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
