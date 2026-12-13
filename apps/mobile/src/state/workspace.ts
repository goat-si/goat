import { useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";

import { useAtomValueWhileVisible } from "./use-visible-atom-value";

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
  type WorkspaceState,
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

export interface WorkspaceView {
  readonly environments: ReadonlyArray<WorkspaceEnvironment>;
  readonly state: WorkspaceState;
}

function sameWorkspaceEnvironments(
  left: ReadonlyArray<WorkspaceEnvironment>,
  right: ReadonlyArray<WorkspaceEnvironment>,
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let index = 0; index < left.length; index += 1) {
    if (left[index] !== right[index]) return false;
  }
  return true;
}

function sameWorkspaceState(left: WorkspaceState, right: WorkspaceState): boolean {
  if (left === right) return true;
  return (
    left.isLoadingConnections === right.isLoadingConnections &&
    left.hasConnections === right.hasConnections &&
    left.hasReadyEnvironment === right.hasReadyEnvironment &&
    left.hasConnectingEnvironment === right.hasConnectingEnvironment &&
    left.connectionState === right.connectionState &&
    left.connectionError === right.connectionError &&
    left.networkStatus === right.networkStatus &&
    left.hasLoadedShellSnapshot === right.hasLoadedShellSnapshot &&
    left.hasPendingShellSnapshot === right.hasPendingShellSnapshot &&
    left.hasSyncingConnectedEnvironment === right.hasSyncingConnectedEnvironment &&
    left.shellSnapshotError === right.shellSnapshotError &&
    sameWorkspaceEnvironments(left.connectingEnvironments, right.connectingEnvironments)
  );
}

function sameWorkspaceView(left: WorkspaceView, right: WorkspaceView): boolean {
  return (
    left === right ||
    (sameWorkspaceEnvironments(left.environments, right.environments) &&
      sameWorkspaceState(left.state, right.state))
  );
}

/**
 * Coalesces the 7 workspace/connection/shell atoms into a single structurally-compared view so
 * reconnect bursts on warm resume never cascade 7 separate re-renders per mounted consumer.
 */
export const workspaceViewAtom = Atom.make((get): WorkspaceView => {
  const isReady = get(workspaceConnections.isReadyAtom);
  const networkStatus = get(environmentCatalog.networkStatusValueAtom);
  const projectedEnvironments = get(workspaceConnections.environmentsAtom);
  const hotShellEnvironments = get(hotShellEnvironmentsAtom);
  const effectiveEnvironments = resolveFrameZeroWorkspaceEnvironments(
    projectedEnvironments,
    hotShellEnvironments,
    isReady,
  );
  const scopedEnvironments = get(workspaceConnections.scopedEnvironmentsAtom);
  const effectiveScopedEnvironments = resolveFrameZeroWorkspaceEnvironments(
    scopedEnvironments,
    hotShellEnvironments,
    isReady,
  );
  const shellSummary = get(environmentShellSummaryAtom);
  const hasSyncingConnectedEnvironment = get(hasSyncingConnectedEnvironmentAtom);
  const state: WorkspaceState = {
    ...projectWorkspaceState({
      isReady,
      networkStatus,
      environments: effectiveScopedEnvironments,
      shellSummary,
      hasSyncingConnectedEnvironment,
    }),
    hasConnections: effectiveEnvironments.length > 0,
  };
  return {
    environments: effectiveEnvironments,
    state,
  };
}).pipe(Atom.withEquality(sameWorkspaceView), Atom.withLabel("mobile:workspace-view"));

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

export function useWorkspaceState(visible = true): WorkspaceView {
  return useAtomValueWhileVisible(workspaceViewAtom, visible);
}
