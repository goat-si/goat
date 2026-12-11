import type { EnvironmentId } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";
import type { WorkspaceState } from "../../state/workspaceModel";

/**
 * Quiet resume hold before surfacing degraded connection state in the navbar ambient pill.
 */
export const QUIET_RESUME_MS = 5_000;

/**
 * Subtle syncing delay so fast incremental syncs never flicker in the UI.
 */
export const SYNC_STATUS_DELAY_MS = 800;

export interface WorkspaceConnectionStatusPresentation {
  readonly label: string;
  readonly showsProgress: boolean;
  readonly kind: "syncing" | "degraded" | "failover";
  readonly delayMs: number;
  /**
   * Set for "failover": the standby serving the fleet, the preferred hub it stands in for and
   * how far that hub has recovered.
   */
  readonly failover?: {
    readonly via: string;
    readonly offline: string | null;
    readonly recovery: StandbyHubRecovery;
  };
}

/**
 * The preferred hub while a standby serves: "checking" while it is dialed or probed, "back" once
 * it answers again (the phone moves back after it stays healthy), else "offline".
 */
export type StandbyHubRecovery = "offline" | "checking" | "back";

export function standbyHubRecovery(
  preferredConnectionState: string | null,
  probing: boolean,
): StandbyHubRecovery {
  if (preferredConnectionState === "connected") return "back";
  if (
    probing ||
    preferredConnectionState === "connecting" ||
    preferredConnectionState === "reconnecting"
  ) {
    return "checking";
  }
  return "offline";
}

/** What the standby notices (banner, connection notice) say about the preferred hub. */
export function standbyHubRecoveryDetail(
  gt: SafeGTFn,
  hub: string,
  recovery: StandbyHubRecovery,
): string {
  switch (recovery) {
    case "offline":
      return gt("{hub} is offline. This phone moves back to it automatically when it returns.", {
        hub,
      });
    case "checking":
      return gt("Checking whether {hub} is back. This phone moves back to it automatically.", {
        hub,
      });
    case "back":
      return gt("{hub} is back. Moving back to it shortly.", { hub });
  }
}

export interface WorkspaceConnectionStatusOptions {
  readonly hubEnvironmentId?: EnvironmentId | null;
  readonly focusedEnvironmentId?: EnvironmentId | null;
}

function shouldShowWorkspaceConnectionStatus(state: WorkspaceState): boolean {
  if (state.networkStatus === "offline") return true;
  if (state.hasReadyEnvironment) return state.hasSyncingConnectedEnvironment;
  return (
    state.connectionError !== null ||
    state.hasConnectingEnvironment ||
    state.hasPendingShellSnapshot ||
    (state.hasLoadedShellSnapshot && !state.hasReadyEnvironment)
  );
}

function isDegradedEnvironmentHub(
  state: WorkspaceState,
  options?: WorkspaceConnectionStatusOptions,
): boolean {
  const hubId = options?.hubEnvironmentId ?? null;
  const focusedId = options?.focusedEnvironmentId ?? null;

  if (focusedId !== null && hubId !== null && focusedId !== hubId) {
    if (state.connectingEnvironments.length > 0) {
      return state.connectingEnvironments.some((env) => env.environmentId === hubId);
    }
    return false;
  }

  if (hubId !== null && state.connectingEnvironments.length > 0) {
    return state.connectingEnvironments.some((env) => env.environmentId === hubId);
  }

  return true;
}

function buildStatusPresentation(
  state: WorkspaceState,
  options?: WorkspaceConnectionStatusOptions,
): WorkspaceConnectionStatusPresentation {
  if (state.networkStatus === "offline") {
    return {
      label: "Offline",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    };
  }
  if (state.hasReadyEnvironment && state.hasSyncingConnectedEnvironment) {
    return {
      label: "Syncing…",
      showsProgress: false,
      kind: "syncing",
      delayMs: SYNC_STATUS_DELAY_MS,
    };
  }
  const isHub = isDegradedEnvironmentHub(state, options);
  const firstConnecting = state.connectingEnvironments[0];
  if (state.connectingEnvironments.length === 1 && firstConnecting !== undefined) {
    const targetLabel = firstConnecting.environmentLabel.trim();
    return {
      label:
        targetLabel.length > 0
          ? `Reconnecting to ${targetLabel}`
          : isHub
            ? "Reconnecting hub…"
            : "Reconnecting…",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    };
  }
  if (state.connectingEnvironments.length > 1) {
    return {
      label: isHub ? "Reconnecting hub…" : "Reconnecting…",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    };
  }
  if (state.connectionError !== null) {
    return {
      label: isHub ? "Hub unreachable" : "Machine unreachable",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    };
  }
  if (state.hasPendingShellSnapshot) {
    return {
      label: "Syncing…",
      showsProgress: false,
      kind: "syncing",
      delayMs: SYNC_STATUS_DELAY_MS,
    };
  }
  return {
    label: "Not connected",
    showsProgress: false,
    kind: "degraded",
    delayMs: QUIET_RESUME_MS,
  };
}

export function workspaceConnectionStatusPresentation(
  state: WorkspaceState,
  options?: WorkspaceConnectionStatusOptions,
): WorkspaceConnectionStatusPresentation | null {
  if (!shouldShowWorkspaceConnectionStatus(state)) return null;
  return buildStatusPresentation(state, options);
}

/**
 * The quiet line while another machine stands in for the preferred hub, as
 * "Standby Hub Mac Studio · MacBook Pro offline". Only once that machine is connected, and
 * never over a connection problem, which the regular status reports first.
 */
export function hubFailoverStatusPresentation(
  failover: {
    readonly failedOver: boolean;
    readonly activeHubId: EnvironmentId | null;
    readonly preferredHubId: EnvironmentId | null;
    readonly failbackProbeId?: EnvironmentId | null;
  },
  environments: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly environmentLabel: string;
    readonly connectionState: string;
  }>,
): WorkspaceConnectionStatusPresentation | null {
  if (!failover.failedOver || failover.activeHubId === null) return null;
  const active = environments.find((entry) => entry.environmentId === failover.activeHubId);
  const via = active?.environmentLabel.trim() ?? "";
  if (active === undefined || active.connectionState !== "connected" || via.length === 0) {
    return null;
  }
  const preferred = environments.find((entry) => entry.environmentId === failover.preferredHubId);
  const offline = preferred?.environmentLabel.trim() || null;
  const recovery = standbyHubRecovery(
    preferred?.connectionState ?? null,
    preferred !== undefined && failover.failbackProbeId === preferred.environmentId,
  );
  return {
    label: standbyHubStatusLabel(via, offline, recovery),
    showsProgress: false,
    kind: "failover",
    delayMs: QUIET_RESUME_MS,
    failover: { via, offline, recovery },
  };
}

function standbyHubStatusLabel(
  via: string,
  offline: string | null,
  recovery: StandbyHubRecovery,
): string {
  if (offline === null) return `Standby Hub ${via}`;
  switch (recovery) {
    case "offline":
      return `Standby Hub ${via} · ${offline} offline`;
    case "checking":
      return `Standby Hub ${via} · checking ${offline}`;
    case "back":
      return `Standby Hub ${via} · ${offline} is back`;
  }
}
