// Computers this one declined and still blocks (GET /api/account/denied) as an external store: read when a screen
// subscribes and every 30 s while it stays. A host without the route, or one that keeps the list to itself, shows nothing.
import { useSyncExternalStore } from "react";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { AccountHttpError } from "./cloudAccountApi.ts";
import { getCloudAccountHttpBridge } from "./cloudAccountClient.ts";
import { clearDeniedJoin, fetchDeniedJoins, sameDeniedComputer, type DeniedJoin } from "./cloudAccountRecoveryApi.ts";

export interface DeniedJoinsSnapshot {
  readonly denied: ReadonlyArray<DeniedJoin>;
  readonly clearing: ReadonlySet<string>;
  readonly failedId: string | null;
}

const REFRESH_MS = 30_000;
const EMPTY: DeniedJoinsSnapshot = { denied: [], clearing: new Set(), failedId: null };

let state: DeniedJoinsSnapshot = EMPTY;
const listeners = new Set<() => void>();
let stopRefresh: (() => void) | null = null;
let reads = 0;
let hostKey: string | null = null;

function emit(next: DeniedJoinsSnapshot): void {
  state = next;
  for (const listener of [...listeners]) listener();
}

function stop(): void {
  stopRefresh?.();
  stopRefresh = null;
}

export async function refreshDeniedJoins(): Promise<void> {
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  if (!config) return;
  const key = config.baseUrl + "\0" + config.token;
  if (key !== hostKey) {
    // Another host blocks other computers.
    hostKey = key;
    emit(EMPTY);
  }
  const read = ++reads;
  try {
    const denied = await fetchDeniedJoins(config, fetchImpl);
    if (read === reads) emit({ ...state, denied });
  } catch (err) {
    // 404: an older host. 403: this window is not at that computer. Neither changes while the screen is open.
    if (read === reads && err instanceof AccountHttpError && (err.status === 404 || err.status === 403)) {
      stop();
      emit(EMPTY);
    }
  }
}

/** Ends one denial. true once the host no longer blocks that computer. */
export async function unblockDeniedJoin(target: { readonly id: string; readonly fingerprint: string }): Promise<boolean> {
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  if (!config) return false;
  emit({ ...state, clearing: new Set(state.clearing).add(target.id), failedId: null });
  let ok = false;
  try {
    // cleared:false means the denial had already ended.
    await clearDeniedJoin(config, target, fetchImpl);
    ok = true;
  } catch {
    ok = false;
  }
  reads += 1;
  const clearing = new Set(state.clearing);
  clearing.delete(target.id);
  emit({
    denied: ok ? state.denied.filter((entry) => !sameDeniedComputer(entry, target)) : state.denied,
    clearing,
    failedId: ok ? null : target.id,
  });
  return ok;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    stopRefresh = visibleInterval(() => void refreshDeniedJoins(), REFRESH_MS);
    void refreshDeniedJoins();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) stop();
  };
}

const getSnapshot = (): DeniedJoinsSnapshot => state;

export function useDeniedJoins(): DeniedJoinsSnapshot {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
