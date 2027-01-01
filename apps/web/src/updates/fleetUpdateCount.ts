import type {
  FleetAppOrServerUpdateItem,
  FleetRuntimeUpdateItem,
  FleetUpdateCheckResult,
} from "../host/fleetUpdateRpc.ts";

export type FleetUpdateTab = "app_and_servers" | "runtimes";

export type RowProgressStatus =
  | "idle"
  | "updating"
  | "succeeded"
  | "failed"
  | "skipped"
  | "unknown_outcome"
  /** Not run because threads work on its machine (#4750); still selectable, and Force update now runs it. */
  | "waiting";

export interface RowProgressState {
  readonly status: RowProgressStatus;
  readonly error?: string | null;
  readonly stage?: string | null;
  readonly version?: string | null;
  /** Why a waiting row waits: busy (with its thread count when known) or activity unknown. */
  readonly waiting?: { readonly reason: string; readonly busyThreads?: number };
}

export type RowProgressMap = Readonly<Record<string, RowProgressState>>;

export function isNeedsPrepareItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.needsPrepare === true || item.status === "needs_prepare";
}

export function isThisMachineItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.hostId === "local" || item.transport === "local";
}

export function isHubAppOrServerItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.isHome === true || isThisMachineItem(item);
}

/** A remote Child server row that must wait for Hub updates to finish first. */
export function isChildServerItem(item: FleetAppOrServerUpdateItem): boolean {
  return item.kind === "server" && !isHubAppOrServerItem(item);
}

export function isBlockedByHubFirst(
  item: FleetAppOrServerUpdateItem,
  hubNeedsUpdate: boolean,
): boolean {
  return hubNeedsUpdate && isChildServerItem(item);
}

function isTerminalOrUnknownProgress(progress?: RowProgressState): boolean {
  return (
    progress?.status === "succeeded" ||
    progress?.status === "skipped" ||
    progress?.status === "unknown_outcome"
  );
}

export function isSelectableAppServerItem(
  item: FleetAppOrServerUpdateItem,
  progress?: RowProgressState,
  options?: { readonly hubNeedsUpdate?: boolean },
): boolean {
  return (
    item.status === "update_available" &&
    !isNeedsPrepareItem(item) &&
    !isTerminalOrUnknownProgress(progress) &&
    !isBlockedByHubFirst(item, options?.hubNeedsUpdate === true)
  );
}

// An unknown latest version is visible but cannot count as a selectable update.
export function isRuntimeUpdate(item: FleetRuntimeUpdateItem): boolean {
  return item.status === "update_available" && (item.targetVersion?.trim() ?? "").length > 0;
}

export function isSelectableRuntimeItem(
  item: FleetRuntimeUpdateItem,
  progress?: RowProgressState,
): boolean {
  return isRuntimeUpdate(item) && !isTerminalOrUnknownProgress(progress);
}

// Show confirmed partial results; an empty partial round is still unknown.
// Tab counts remain row counts.
export function countFleetUpdateMachines(
  check: FleetUpdateCheckResult | null,
  rowProgress: RowProgressMap,
): number | null {
  if (!check) return null;
  const hosts = new Set<string>();
  for (const item of check.appAndServers) {
    if (isSelectableAppServerItem(item, rowProgress[item.id])) {
      hosts.add(item.targetId ?? item.hostId);
    }
  }
  for (const item of check.runtimes) {
    if (isSelectableRuntimeItem(item, rowProgress[item.id])) {
      hosts.add(item.targetId ?? item.hostId);
    }
  }
  return hosts.size === 0 && check.checkingMore ? null : hosts.size;
}
