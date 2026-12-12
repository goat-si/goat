import {
  NO_REFUSED_ROUTES,
  type ConnectionFailure,
  type NetworkStatus,
  type SupervisorConnectionState,
} from "./model.ts";

export interface SupervisorIntent {
  readonly desired: boolean;
  readonly network: NetworkStatus;
}

export function mergeRefusedRoutes(
  known: ReadonlyArray<string>,
  refused: ReadonlyArray<string>,
  keep: (routeId: string) => boolean,
): ReadonlyArray<string> {
  const next = [...new Set([...known, ...refused])].filter(keep);
  return next.length === known.length && next.every((id, index) => id === known[index])
    ? known
    : next;
}

/** Equal states need no republish: failures and SSH evidence compare by reference. */
export function supervisorStatesEqual(
  a: SupervisorConnectionState,
  b: SupervisorConnectionState,
): boolean {
  return (
    a.desired === b.desired &&
    a.network === b.network &&
    a.phase === b.phase &&
    a.stage === b.stage &&
    a.attempt === b.attempt &&
    a.generation === b.generation &&
    a.lastFailure === b.lastFailure &&
    a.failureOrigin === b.failureOrigin &&
    a.sshPreparation === b.sshPreparation &&
    a.sshRuntimeReady === b.sshRuntimeReady &&
    a.retryAt === b.retryAt &&
    (a.refusedRouteIds === b.refusedRouteIds ||
      (a.refusedRouteIds.length === b.refusedRouteIds.length &&
        a.refusedRouteIds.every((id, index) => id === b.refusedRouteIds[index])))
  );
}

export function availableState(
  intent: SupervisorIntent,
  generation: number,
): SupervisorConnectionState {
  return {
    desired: false,
    network: intent.network,
    phase: "available",
    stage: null,
    attempt: 0,
    generation,
    lastFailure: null,
    retryAt: null,
    refusedRouteIds: NO_REFUSED_ROUTES,
  };
}

export function offlineState(
  intent: SupervisorIntent,
  generation: number,
  attempt: number,
  lastFailure: ConnectionFailure | null,
): SupervisorConnectionState {
  return {
    desired: true,
    network: intent.network,
    phase: "offline",
    stage: null,
    attempt,
    generation,
    lastFailure,
    retryAt: null,
    refusedRouteIds: NO_REFUSED_ROUTES,
  };
}

export function connectingState(
  intent: SupervisorIntent,
  generation: number,
  attempt: number,
  lastFailure: ConnectionFailure | null,
  stage: SupervisorConnectionState["stage"] = "preparing",
): SupervisorConnectionState {
  return {
    desired: true,
    network: intent.network,
    phase: "connecting",
    stage,
    attempt,
    generation,
    lastFailure,
    retryAt: null,
    refusedRouteIds: NO_REFUSED_ROUTES,
  };
}
