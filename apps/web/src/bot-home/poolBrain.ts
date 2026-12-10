// The Pool's brain in the Bot home (host_status.poolBrain, W2-Pool Step 3): which desktop answers for the Pool's main
// bot now, the primary computer (named with pool_primary_set, or Auto: the main bot's machine), and the failover notice
// while the primary computer is asleep or offline. The host sends poolBrain only while the Pool switch (GOAT2_POOL) is
// on and this machine is in a Pool, so with the Pool off every reader here answers null and nothing is drawn.
import { useSyncExternalStore } from "react";
import type { PoolBrainStatus, PoolFailoverNotice } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { HostStatus } from "../host/hostStatus.ts";
import { addDismissedFailover, MAX_DISMISSED_FAILOVERS, parseDismissedFailovers, poolPrimaryFailure, poolPrimaryOutcomeFromValue, poolPrimarySetFrame, visibleFailover, type PoolPrimaryOutcome } from "@goat2/client/pool-brain";

type BrainClient = Pick<HostClient, "watchHostStatus">;

export interface PoolBrainReader {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly get: () => PoolBrainStatus | null;
}

/** Follows host_status.poolBrain. A status without it (the Pool off, an older host) is null; a disconnect keeps the last
 * value until the next status. The same status content answers the same object. */
export function createPoolBrainReader(client: BrainClient): PoolBrainReader {
  let value: PoolBrainStatus | null = null;
  let key = "null";
  let stop: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const onStatus = (status: HostStatus | null) => {
    if (!status) return;
    const next = status.poolBrain ?? null;
    const nextKey = JSON.stringify(next);
    if (nextKey === key) return;
    key = nextKey;
    value = next;
    for (const listener of [...listeners]) listener();
  };
  return {
    subscribe: (onChange) => {
      listeners.add(onChange);
      // The feed replays its latest status synchronously inside watchHostStatus.
      if (stop === null) stop = client.watchHostStatus(onStatus);
      return () => {
        listeners.delete(onChange);
        if (listeners.size > 0 || stop === null) return;
        stop();
        stop = null;
      };
    },
    get: () => value,
  };
}

const readers = new WeakMap<object, PoolBrainReader>();
const NO_READER: PoolBrainReader = { subscribe: () => () => {}, get: () => null };

/** One reader per host client (null-safe for test clients without a status feed). */
export function poolBrainReaderFor(client: Partial<BrainClient> | null | undefined): PoolBrainReader {
  if (!client || typeof client.watchHostStatus !== "function") return NO_READER;
  let reader = readers.get(client);
  if (!reader) {
    reader = createPoolBrainReader(client as BrainClient);
    readers.set(client, reader);
  }
  return reader;
}

/** host_status.poolBrain, or null with the Pool off, on an older host and before the first status. */
export function usePoolBrain(client: Partial<BrainClient> | null | undefined): PoolBrainStatus | null {
  const reader = poolBrainReaderFor(client);
  return useSyncExternalStore(reader.subscribe, reader.get, () => null);
}

// Dismissed failover notices by id, kept across reloads. A notice id changes with every new brain lease, so a dismissal
// hides that failover only; the next one shows again.
const DISMISSED_KEY = "goat2.poolFailoverDismissed.v1";
// The parsed list is kept for the stored text it came from, so another window's dismissal (or a cleared store) is read.
let dismissed: { readonly raw: string | null; readonly ids: readonly string[] } | null = null;
// Dismissals the store could not keep (private mode, a full store): they still hold for this page.
let unsaved: readonly string[] = [];
const dismissListeners = new Set<() => void>();

function readDismissed(): readonly string[] {
  const stored = readStoredDismissed();
  return unsaved.length === 0 ? stored : [...stored, ...unsaved.filter((id) => !stored.includes(id))];
}

function readStoredDismissed(): readonly string[] {
  let raw: string | null = null;
  try {
    raw = typeof localStorage === "undefined" ? null : localStorage.getItem(DISMISSED_KEY);
  } catch {
    // Storage blocked: only this page's dismissals count.
    return dismissed?.ids ?? [];
  }
  if (dismissed !== null && dismissed.raw === raw) return dismissed.ids;
  const ids = parseDismissedFailovers(raw);
  dismissed = { raw, ids };
  return ids;
}

export function failoverDismissed(id: string): boolean {
  return readDismissed().includes(id);
}

/** Hides the failover notice with this id here (and in the tray) until a new failover. */
export function dismissFailover(id: string): void {
  const current = readDismissed();
  if (current.includes(id)) return;
  const ids = addDismissedFailover(current, id);
  const raw = JSON.stringify(ids);
  dismissed = { raw, ids };
  try {
    localStorage.setItem(DISMISSED_KEY, raw);
  } catch {
    unsaved = [...unsaved, id].slice(-MAX_DISMISSED_FAILOVERS);
  }
  for (const listener of [...dismissListeners]) listener();
}

export function subscribeFailoverDismissals(listener: () => void): () => void {
  dismissListeners.add(listener);
  return () => dismissListeners.delete(listener);
}

/** The failover notice to show: the status's notice unless it was dismissed. */
export function visibleFailoverHere(brain: PoolBrainStatus | null): PoolFailoverNotice | null {
  return visibleFailover(brain, readDismissed());
}

export function useVisibleFailover(brain: PoolBrainStatus | null): PoolFailoverNotice | null {
  return useSyncExternalStore(subscribeFailoverDismissals, () => visibleFailoverHere(brain), () => null);
}

/** pool_primary_set: names the primary computer, or Auto with null. message null: the host gave no reason. */
export async function setPoolPrimary(client: Pick<HostClient, "command">, machine: string | null): Promise<PoolPrimaryOutcome> {
  try {
    const res = await client.command(poolPrimarySetFrame(machine));
    if (!res.ok) return { ok: false, message: res.error?.message ?? null };
    return poolPrimaryOutcomeFromValue(res.value);
  } catch (error) {
    return poolPrimaryFailure(error);
  }
}
