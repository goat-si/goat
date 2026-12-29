// External store for LocalUiOnly pending phone approval signing-key confirmations (C4 T4 zero-TOFU guard).
// Consumes `host_status.phoneSignKeyBinds` over the existing WebSocket feed (0 HTTP polling when the host advertises
// `phoneSignKeyBindsPush: true`), falling back to bounded visible-only HTTP polling ONLY when connected to an older
// host without WS push (or in standalone test subscriptions without a HostClient). Zero useEffect hooks.
import { visibleInterval } from "../lib/visibleInterval.ts";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import type { HostClient } from "../host/client.ts";
import {
  answerPendingPhoneSignKeyBind,
  fetchPendingPhoneSignKeyBinds,
  type FetchLike,
  type PendingPhoneSignKeyBind,
} from "../auth/cloudAccountApi.ts";

const EMPTY: ReadonlyArray<PendingPhoneSignKeyBind> = [];
const FALLBACK_POLL_INTERVAL_MS = 3000;

let requests: ReadonlyArray<PendingPhoneSignKeyBind> = EMPTY;
const listeners = new Set<() => void>();
let stopPolling: (() => void) | null = null;
let inFlight = false;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;

function activeConfig(): FleetHostHttpConfig | null {
  if (testConfigOverride !== undefined) return testConfigOverride;
  return resolveHostHttpConfig();
}

function activeFetch(): FetchLike {
  return testFetchOverride ?? globalThis.fetch;
}

function sameBinds(
  a: ReadonlyArray<PendingPhoneSignKeyBind>,
  b: ReadonlyArray<PendingPhoneSignKeyBind>,
): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

function emitStandalone(next: ReadonlyArray<PendingPhoneSignKeyBind>): void {
  if (sameBinds(next, requests)) return;
  requests = next.length === 0 ? EMPTY : next;
  for (const listener of listeners) listener();
}

async function pollStandaloneOnce(): Promise<void> {
  if (inFlight || listeners.size === 0) return;
  const config = activeConfig();
  if (!config) return;
  inFlight = true;
  try {
    const next = await fetchPendingPhoneSignKeyBinds(config, activeFetch());
    emitStandalone(next);
  } catch {
    // Ignore transient local host restarts cleanly.
  } finally {
    inFlight = false;
  }
}

export function formatSignPubFingerprint(signPub: string): string {
  const trimmed = signPub.trim();
  if (trimmed.length <= 16) return trimmed;
  return `${trimmed.slice(0, 8)}…${trimmed.slice(-8)}`;
}

export interface ClientPhoneSignKeyBindsStore {
  readonly subscribe: (listener: () => void) => () => void;
  readonly getSnapshot: () => ReadonlyArray<PendingPhoneSignKeyBind>;
  readonly answer: (
    bindId: string,
    accept: boolean,
  ) => Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }>;
}

const NOOP_CLIENT_STORE: ClientPhoneSignKeyBindsStore = {
  subscribe: () => () => {},
  getSnapshot: () => EMPTY,
  answer: (bindId, accept) => phoneSignKeyBindsStore.answer(bindId, accept),
};

const clientStores = new WeakMap<HostClient, ClientPhoneSignKeyBindsStore>();

/**
 * Per-HostClient store driven by `host_status` WS push (`phoneSignKeyBindsPush` + `phoneSignKeyBinds`).
 * Eliminates permanent 3s blind HTTP polling on current hosts while preserving a safe fallback for older hosts.
 */
export function phoneSignKeyBindsStoreFor(client: HostClient | null): ClientPhoneSignKeyBindsStore {
  if (client === null) return NOOP_CLIENT_STORE;
  const cached = clientStores.get(client);
  if (cached !== undefined) return cached;

  let current: ReadonlyArray<PendingPhoneSignKeyBind> = EMPTY;
  const storeListeners = new Set<() => void>();
  let stopStatus: (() => void) | null = null;
  let stopFallback: (() => void) | null = null;
  let fallbackInFlight = false;

  const publish = (next: ReadonlyArray<PendingPhoneSignKeyBind>): void => {
    if (sameBinds(next, current)) return;
    current = next.length === 0 ? EMPTY : next;
    for (const listener of [...storeListeners]) listener();
  };

  const stopHttpFallback = (): void => {
    stopFallback?.();
    stopFallback = null;
  };

  const pollFallbackOnce = async (): Promise<void> => {
    if (fallbackInFlight || storeListeners.size === 0) return;
    const config = activeConfig();
    if (!config) return;
    fallbackInFlight = true;
    try {
      const next = await fetchPendingPhoneSignKeyBinds(config, activeFetch());
      publish(next);
    } catch {
      // Ignore transient local host restarts cleanly.
    } finally {
      fallbackInFlight = false;
    }
  };

  const startHttpFallback = (): void => {
    if (stopFallback !== null || activeConfig() === null) return;
    const poll = () => void pollFallbackOnce();
    if (typeof document === "undefined" || document.visibilityState !== "hidden") poll();
    stopFallback = visibleInterval(poll, FALLBACK_POLL_INTERVAL_MS);
  };

  const store: ClientPhoneSignKeyBindsStore = {
    subscribe(listener: () => void): () => void {
      storeListeners.add(listener);
      if (storeListeners.size === 1 && stopStatus === null) {
        if (typeof client.watchHostStatus === "function") {
          stopStatus = client.watchHostStatus((status) => {
            if (status === null) {
              stopHttpFallback();
              return;
            }
            const pushed =
              status.phoneSignKeyBindsPush === true || Array.isArray(status.phoneSignKeyBinds);
            if (pushed) {
              stopHttpFallback();
              publish(status.phoneSignKeyBinds ?? EMPTY);
            } else {
              startHttpFallback();
            }
          });
        } else {
          startHttpFallback();
        }
      }
      return () => {
        storeListeners.delete(listener);
        if (storeListeners.size === 0) {
          stopStatus?.();
          stopStatus = null;
          stopHttpFallback();
        }
      };
    },
    getSnapshot(): ReadonlyArray<PendingPhoneSignKeyBind> {
      return current;
    },
    async answer(bindId: string, accept: boolean) {
      const config = activeConfig();
      if (!config) return { ok: false, message: "Local host unavailable." };
      const result = await answerPendingPhoneSignKeyBind(config, bindId, accept, activeFetch());
      if (result.ok) {
        publish(current.filter((entry) => entry.bindId !== bindId));
      }
      return result;
    },
  };
  clientStores.set(client, store);
  return store;
}

export const phoneSignKeyBindsStore = {
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    if (listeners.size === 1 && stopPolling === null && activeConfig() !== null) {
      const poll = () => void pollStandaloneOnce();
      if (typeof document === "undefined" || document.visibilityState !== "hidden") poll();
      stopPolling = visibleInterval(poll, FALLBACK_POLL_INTERVAL_MS);
    }
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) {
        stopPolling?.();
        stopPolling = null;
      }
    };
  },
  getSnapshot(): ReadonlyArray<PendingPhoneSignKeyBind> {
    return requests;
  },
  async refresh(): Promise<void> {
    const config = activeConfig();
    if (!config) return;
    try {
      const next = await fetchPendingPhoneSignKeyBinds(config, activeFetch());
      emitStandalone(next);
    } catch {
      // Preserve last known state on transient failure.
    }
  },
  async answer(
    bindId: string,
    accept: boolean,
  ): Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }> {
    const config = activeConfig();
    if (!config) return { ok: false, message: "Local host unavailable." };
    const result = await answerPendingPhoneSignKeyBind(config, bindId, accept, activeFetch());
    if (result.ok) {
      emitStandalone(requests.filter((entry) => entry.bindId !== bindId));
    }
    return result;
  },
  __resetForTests(opts?: {
    readonly requests?: ReadonlyArray<PendingPhoneSignKeyBind>;
    readonly config?: FleetHostHttpConfig | null;
    readonly fetchImpl?: FetchLike;
  }): void {
    stopPolling?.();
    stopPolling = null;
    inFlight = false;
    testConfigOverride = opts?.config;
    testFetchOverride = opts?.fetchImpl;
    requests = opts?.requests && opts.requests.length > 0 ? opts.requests : EMPTY;
    for (const listener of listeners) listener();
  },
};
