// External store polling Desktop's LocalUiOnly `/api/account/phone/bind-sign-key/pending`
// endpoint so online Desktop owners explicitly confirm pinning an existing paired phone's
// dedicated biometric approval signing key (C4 T4 zero-TOFU guard). Zero useEffect hooks.
import { visibleInterval } from "../lib/visibleInterval.ts";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import {
  answerPendingPhoneSignKeyBind,
  fetchPendingPhoneSignKeyBinds,
  type FetchLike,
  type PendingPhoneSignKeyBind,
} from "../auth/cloudAccountApi.ts";

const EMPTY: ReadonlyArray<PendingPhoneSignKeyBind> = [];
const POLL_INTERVAL_MS = 3000;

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

function emit(next: ReadonlyArray<PendingPhoneSignKeyBind>): void {
  if (JSON.stringify(next) === JSON.stringify(requests)) return;
  requests = next.length === 0 ? EMPTY : next;
  for (const listener of listeners) listener();
}

async function pollOnce(): Promise<void> {
  if (inFlight || listeners.size === 0) return;
  const config = activeConfig();
  if (!config) return;
  inFlight = true;
  try {
    const next = await fetchPendingPhoneSignKeyBinds(config, activeFetch());
    emit(next);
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

export const phoneSignKeyBindsStore = {
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    if (listeners.size === 1 && stopPolling === null && activeConfig() !== null) {
      const poll = () => void pollOnce();
      if (typeof document === "undefined" || document.visibilityState !== "hidden") poll();
      stopPolling = visibleInterval(poll, POLL_INTERVAL_MS);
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
      emit(next);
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
      emit(requests.filter((entry) => entry.bindId !== bindId));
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
