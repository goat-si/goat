import type { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import type { HostStatus, OutboxTarget } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";

export type ExpectedPoolOwner = NonNullable<OutboxTarget["expectedPoolOwner"]>;
export type ReadyOwner = NonNullable<HostStatus["poolOwner"]>;
export type BotPreview = Parameters<NonNullable<EnvironmentSupervisor.PenSessionObserver["botPreview"]>>[0];
export type PoolStatus = { readonly owner: ReadyOwner; readonly mainId?: string; readonly remoteBots?: boolean } | null | undefined;

export function expectedOwner({
  clusterId,
  generation,
  rosterRevision,
  nodeId,
}: ExpectedPoolOwner) {
  return { clusterId, generation, rosterRevision, nodeId };
}

type Reading = { readonly session: symbol; readonly value: PoolStatus; readonly preview?: BotPreview };
type Readings = ReadonlyMap<string, Reading>;
let readings: Readings = new Map();
const listeners = new Set<() => void>();
export function subscribePoolOwners(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export const poolOwnerSnapshot = () => readings;

export function publishPoolReading(environmentId: string, reading: Reading) {
  readings = new Map(readings).set(environmentId, reading);
  for (const notify of listeners) notify();
}

/** The hydrating composer can queue before the shell tells us whether this is a bot chat. */
export function captureThreadPoolOwner(environmentId: EnvironmentId) {
  const status = readings.get(environmentId)?.value;
  return status && expectedOwner(status.owner);
}
