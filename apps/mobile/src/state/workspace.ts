import { useAtomValue } from "@effect/atom-react";
import { useMemo } from "react";
import { Atom } from "effect/reactivity";

import { environmentShell, environmentShellSummaryAtom, liveMachineIdsAtom } from "./shell";
import { isEnvironmentShellPending, projectWorkspaceState } from "./workspaceModel";
import { environmentCatalog } from "../connection/catalog";
import { environmentPresentations } from "./presentation";
import { createWorkspaceConnectionAtoms } from "./workspace-connection-atoms";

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

export function useWorkspaceEnvironments() {
  return useAtomValue(workspaceConnections.environmentsAtom);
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
  const projectedEnvironments = useWorkspaceEnvironments();
  const scopedEnvironments = useAtomValue(workspaceConnections.scopedEnvironmentsAtom);
  const shellSummary = useAtomValue(environmentShellSummaryAtom);
  const hasSyncingConnectedEnvironment = useAtomValue(hasSyncingConnectedEnvironmentAtom);
  const state = useMemo(
    () => ({
      ...projectWorkspaceState({
        isReady,
        networkStatus,
        environments: scopedEnvironments,
        shellSummary,
        hasSyncingConnectedEnvironment,
      }),
      hasConnections: projectedEnvironments.length > 0,
    }),
    [
      isReady,
      networkStatus,
      projectedEnvironments.length,
      scopedEnvironments,
      shellSummary,
      hasSyncingConnectedEnvironment,
    ],
  );

  return {
    environments: projectedEnvironments,
    state,
  };
}
