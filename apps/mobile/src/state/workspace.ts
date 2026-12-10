import { useAtomValue } from "@effect/atom-react";
import { useMemo } from "react";
import { Atom } from "effect/reactivity";

import {
  environmentShell,
  environmentShellSummaryAtom,
  hotShellEnvironmentsAtom,
  liveMachineIdsAtom,
  mapHotShellMachineToWorkspaceEnvironment,
} from "./shell";
import {
  isEnvironmentShellPending,
  projectWorkspaceState,
  type WorkspaceEnvironment,
} from "./workspaceModel";
import { environmentCatalog } from "../connection/catalog";
import { environmentPresentations } from "./presentation";
import { createWorkspaceConnectionAtoms } from "./workspace-connection-atoms";

export { hotShellEnvironmentsAtom, mapHotShellMachineToWorkspaceEnvironment };

export const workspaceConnections = createWorkspaceConnectionAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  networkStatusValueAtom: environmentCatalog.networkStatusValueAtom,
  presentationAtom: environmentPresentations.presentationAtom,
  primaryEnvironmentIdsAtom: liveMachineIdsAtom,
});

// Scoped strictly to Socket #1 (Home/Hub) + focused/pinned machines, never all 30 sleeping hosts.
const hasSyncingConnectedEnvironmentAtom = Atom.make((get) =>
  get(workspaceConnections.scopedEnvironmentsAtom).some(
    (environment) =>
      environment.isEnabled &&
      environment.connectionState === "connected" &&
      isEnvironmentShellPending(get(environmentShell.stateValueAtom(environment.environmentId))),
  ),
).pipe(Atom.withLabel("mobile:has-syncing-connected-environment"));

/**
 * Falls back cleanly to Frame-0 hot-shell machines while the live catalog has not yet finished
 * loading, and switches seamlessly to live projected environments once ready.
 */
export function resolveFrameZeroWorkspaceEnvironments(
  projectedEnvironments: ReadonlyArray<WorkspaceEnvironment>,
  hotShellEnvironments: ReadonlyArray<WorkspaceEnvironment>,
  isReady: boolean,
): ReadonlyArray<WorkspaceEnvironment> {
  if (projectedEnvironments.length === 0 && !isReady && hotShellEnvironments.length > 0) {
    return hotShellEnvironments;
  }
  return projectedEnvironments;
}

export function useWorkspaceEnvironments() {
  const isReady = useConnectionsReady();
  const projectedEnvironments = useAtomValue(workspaceConnections.environmentsAtom);
  const hotShellEnvironments = useAtomValue(hotShellEnvironmentsAtom);
  return resolveFrameZeroWorkspaceEnvironments(
    projectedEnvironments,
    hotShellEnvironments,
    isReady,
  );
}

export function useWorkspaceConnectionState() {
  return useAtomValue(workspaceConnections.stateAtom);
}

export function useConnectionsReady() {
  return useAtomValue(workspaceConnections.isReadyAtom);
}

export function useWorkspaceState() {
  const isReady = useConnectionsReady();
  const networkStatus = useAtomValue(environmentCatalog.networkStatusValueAtom);
  const projectedEnvironments = useAtomValue(workspaceConnections.environmentsAtom);
  const hotShellEnvironments = useAtomValue(hotShellEnvironmentsAtom);
  const effectiveEnvironments = resolveFrameZeroWorkspaceEnvironments(
    projectedEnvironments,
    hotShellEnvironments,
    isReady,
  );
  const scopedEnvironments = useAtomValue(workspaceConnections.scopedEnvironmentsAtom);
  const effectiveScopedEnvironments = resolveFrameZeroWorkspaceEnvironments(
    scopedEnvironments,
    hotShellEnvironments,
    isReady,
  );
  const shellSummary = useAtomValue(environmentShellSummaryAtom);
  const hasSyncingConnectedEnvironment = useAtomValue(hasSyncingConnectedEnvironmentAtom);
  const state = useMemo(
    () => ({
      ...projectWorkspaceState({
        isReady,
        networkStatus,
        environments: effectiveScopedEnvironments,
        shellSummary,
        hasSyncingConnectedEnvironment,
      }),
      hasConnections: effectiveEnvironments.length > 0,
    }),
    [
      isReady,
      networkStatus,
      effectiveEnvironments.length,
      effectiveScopedEnvironments,
      shellSummary,
      hasSyncingConnectedEnvironment,
    ],
  );

  return {
    environments: effectiveEnvironments,
    state,
  };
}
