import type { EnvironmentPresentation, NetworkStatus } from "@goat2/client-runtime/connection";
import type { EnvironmentCatalogState } from "@goat2/client-runtime/state/connections";
import type { EnvironmentId } from "@goat2/contracts";
import { createEnvironmentSummaryAtoms } from "@goat2/client-runtime/state/presentation";
import { Atom } from "effect/reactivity";

import {
  projectWorkspaceConnectionState,
  type WorkspaceConnectionState,
  type WorkspaceEnvironment,
} from "./workspaceModel";

/**
 * Selects only the primary machines (Socket #1 Home/Hub + focused/pinned machines)
 * that may influence navbar/workspace connection status. Sleeping machines outside
 * this set never trigger global reconnect banners or O(30) status churn.
 */
export function selectScopedWorkspaceEnvironments(
  environments: ReadonlyArray<WorkspaceEnvironment>,
  primaryEnvironmentIds: ReadonlyArray<EnvironmentId> | null | undefined,
): ReadonlyArray<WorkspaceEnvironment> {
  const enabled = environments.filter((environment) => environment.isEnabled);
  if (enabled.length <= 1) return enabled;

  if (primaryEnvironmentIds && primaryEnvironmentIds.length > 0) {
    const primarySet = new Set(primaryEnvironmentIds);
    const matched = enabled.filter((environment) => primarySet.has(environment.environmentId));
    if (matched.length > 0) {
      return matched;
    }
  }

  // Fallback to Socket #1 (Home/Hub, first enabled environment) rather than all 30 machines.
  const first = enabled[0];
  return first === undefined ? [] : [first];
}

function sameEnvironments(
  left: ReadonlyArray<WorkspaceEnvironment>,
  right: ReadonlyArray<WorkspaceEnvironment>,
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  return left.every((item, index) => item === right[index]);
}

function sameConnectionState(
  left: WorkspaceConnectionState,
  right: WorkspaceConnectionState,
): boolean {
  if (left === right) return true;
  return (
    left.isLoadingConnections === right.isLoadingConnections &&
    left.hasConnections === right.hasConnections &&
    left.hasReadyEnvironment === right.hasReadyEnvironment &&
    left.hasConnectingEnvironment === right.hasConnectingEnvironment &&
    left.connectionState === right.connectionState &&
    left.connectionError === right.connectionError &&
    left.networkStatus === right.networkStatus &&
    sameEnvironments(left.connectingEnvironments, right.connectingEnvironments)
  );
}

export function createWorkspaceConnectionAtoms(input: {
  readonly catalogValueAtom: Atom.Atom<EnvironmentCatalogState>;
  readonly networkStatusValueAtom: Atom.Atom<NetworkStatus>;
  readonly presentationAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<EnvironmentPresentation | null>;
  readonly primaryEnvironmentIdsAtom?: Atom.Atom<ReadonlyArray<EnvironmentId>>;
}) {
  const { environmentsAtom } = createEnvironmentSummaryAtoms(input);
  const isReadyAtom = input.catalogValueAtom.pipe(Atom.map((catalog) => catalog.isReady));

  const scopedEnvironmentsAtom = Atom.make((get) =>
    selectScopedWorkspaceEnvironments(
      get(environmentsAtom),
      input.primaryEnvironmentIdsAtom ? get(input.primaryEnvironmentIdsAtom) : null,
    ),
  ).pipe(
    Atom.withEquality(sameEnvironments),
    Atom.withLabel("mobile:scoped-workspace-environments"),
  );

  const stateAtom = Atom.make((get): WorkspaceConnectionState => {
    const allEnvironments = get(environmentsAtom);
    const scoped = get(scopedEnvironmentsAtom);
    const projected = projectWorkspaceConnectionState({
      isReady: get(isReadyAtom),
      networkStatus: get(input.networkStatusValueAtom),
      environments: scoped,
    });
    return {
      ...projected,
      hasConnections: allEnvironments.length > 0,
    };
  }).pipe(Atom.withEquality(sameConnectionState), Atom.withLabel("mobile:workspace-connection-state"));

  return { environmentsAtom, scopedEnvironmentsAtom, stateAtom, isReadyAtom };
}
