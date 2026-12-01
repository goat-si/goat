import type { EnvironmentId } from "@goat/contracts";
import type { ConnectionCatalogEntry } from "./catalog.ts";

export interface ActiveConnectionDemand {
  readonly homeEnvironmentId?: EnvironmentId | null;
  readonly focusedEnvironmentId?: EnvironmentId | null;
}

export interface NormalizedActiveConnectionDemand {
  readonly homeEnvironmentId: EnvironmentId | null;
  readonly focusedEnvironmentId: EnvironmentId | null;
}

export const EMPTY_ACTIVE_CONNECTION_DEMAND: NormalizedActiveConnectionDemand = {
  homeEnvironmentId: null,
  focusedEnvironmentId: null,
};

export function mergeActiveConnectionDemand(
  current: NormalizedActiveConnectionDemand,
  patch: ActiveConnectionDemand,
): NormalizedActiveConnectionDemand {
  return {
    homeEnvironmentId:
      patch.homeEnvironmentId === undefined ? current.homeEnvironmentId : patch.homeEnvironmentId,
    focusedEnvironmentId:
      patch.focusedEnvironmentId === undefined
        ? current.focusedEnvironmentId
        : patch.focusedEnvironmentId,
  };
}

/**
 * Computes the active demand set of size `<= maxConcurrentConnections` for bounded clients (mobile).
 * Returns `null` when `maxConcurrentConnections` is undefined (unbounded desktop/web behavior).
 */
export function activeDemandIds(
  entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
  demand: ActiveConnectionDemand,
  maxConcurrentConnections: number | undefined,
): ReadonlySet<EnvironmentId> | null {
  if (maxConcurrentConnections === undefined) return null;
  const cap = Math.max(0, Math.floor(maxConcurrentConnections));
  const active = new Set<EnvironmentId>();
  if (cap === 0) return active;

  const isEligible = (id: EnvironmentId): boolean => {
    const entry = entries.get(id);
    return entry !== undefined && entry.enabled && entry.unsupportedReason === undefined;
  };

  if (
    demand.homeEnvironmentId !== undefined &&
    demand.homeEnvironmentId !== null &&
    isEligible(demand.homeEnvironmentId) &&
    active.size < cap
  ) {
    active.add(demand.homeEnvironmentId);
  }
  if (
    demand.focusedEnvironmentId !== undefined &&
    demand.focusedEnvironmentId !== null &&
    isEligible(demand.focusedEnvironmentId) &&
    active.size < cap
  ) {
    active.add(demand.focusedEnvironmentId);
  }
  // Always fill any remaining slots up to `cap` from eligible enabled entries so focusing
  // one machine without an explicit home (or setting home alone) never leaves slots empty.
  for (const [id, entry] of entries) {
    if (active.size >= cap) break;
    if (entry.enabled && entry.unsupportedReason === undefined) {
      active.add(id);
    }
  }
  return active;
}
