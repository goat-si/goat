// External store for pending phone account-admit approvals (1-click Approve / Deny cards with 6-digit SAS codes, T6).
// Consumes `host_status.phoneAccountAdmits` over the existing WebSocket feed (0 HTTP polling when the host advertises
// `phoneAccountAdmitsPush: true`), falling back to bounded HTTP polling ONLY when connected to an older host without WS
// push (or in standalone subscriptions without a HostClient). Zero useEffect hooks.
//
// Fallback HTTP polling policy:
// - While visible: polls every 3 s via `visibleInterval`, plus an immediate refresh on window `focus`.
// - While hidden and NOT signed into a cloud account: holds zero timers and sends zero requests.
// - While hidden and signed into a cloud account: polls gently every 15 s (single non-overlapping
//   chained timeout) so phone pairing requests initiated while Desktop is minimized/backgrounded
//   are already fetched and ready in AccountJoinDock when the user returns.
import { visibleInterval } from "../lib/visibleInterval.ts";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "../fleet/fleetControlClient.ts";
import { getCloudAccountHttpBridge } from "../auth/cloudAccountClient.ts";
import {
  answerPhoneAccountAdmit,
  fetchPhoneAccountAdmits,
  type FetchLike,
  type PhoneAccountAdmitRequest,
} from "../auth/cloudAccountApi.ts";
import { onAccountBoundary } from "../host/hostIdentity.ts";
import {
  createClientPhoneStoreFactory,
  sameJsonList,
  type ClientPhoneStore,
} from "./phoneHostStatusStore.ts";

const EMPTY: ReadonlyArray<PhoneAccountAdmitRequest> = [];
const FOREGROUND_POLL_INTERVAL_MS = 3_000;
const BACKGROUND_POLL_INTERVAL_MS = 15_000;

let requests: ReadonlyArray<PhoneAccountAdmitRequest> = EMPTY;
const listeners = new Set<() => void>();
let stopForegroundPolling: (() => void) | null = null;
let backgroundTimer: ReturnType<typeof setTimeout> | null = null;
let stopLifecycleWatchers: (() => void) | null = null;
let inFlight = false;
let pollGeneration = 0;
let lastAccountId: string | null = null;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;

function activeConfig(): FleetHostHttpConfig | null {
  if (testConfigOverride !== undefined) return testConfigOverride;
  return resolveHostHttpConfig();
}

function activeFetch(): FetchLike | undefined {
  return testFetchOverride;
}

function isPageHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

function currentAccountId(): string | null {
  const data = getCloudAccountHttpBridge().snapshot.data;
  return data?.authenticated === true ? (data.account?.accountId ?? null) : null;
}

function isSignedInToCloudAccount(): boolean {
  return currentAccountId() !== null;
}

function emitStandalone(next: ReadonlyArray<PhoneAccountAdmitRequest>): void {
  if (sameJsonList(next, requests)) return;
  requests = next.length === 0 ? EMPTY : next;
  for (const l of listeners) l();
}

function clearBackgroundTimer(): void {
  if (backgroundTimer !== null) {
    clearTimeout(backgroundTimer);
    backgroundTimer = null;
  }
}

function syncBackgroundTimer(): void {
  if (listeners.size === 0 || !isPageHidden() || !isSignedInToCloudAccount()) {
    clearBackgroundTimer();
    return;
  }
  if (backgroundTimer === null && !inFlight) {
    backgroundTimer = setTimeout(() => {
      backgroundTimer = null;
      void pollStandaloneOnce();
    }, BACKGROUND_POLL_INTERVAL_MS);
  }
}

async function pollStandaloneOnce(): Promise<void> {
  if (inFlight || listeners.size === 0) return;
  if (isPageHidden() && !isSignedInToCloudAccount()) {
    clearBackgroundTimer();
    return;
  }
  const config = activeConfig();
  if (!config) {
    syncBackgroundTimer();
    return;
  }
  const gen = pollGeneration;
  inFlight = true;
  try {
    const fetchImpl = activeFetch();
    const next = fetchImpl
      ? await fetchPhoneAccountAdmits(config, fetchImpl)
      : await fetchPhoneAccountAdmits(config);
    if (gen !== pollGeneration || listeners.size === 0) return;
    emitStandalone(next);
  } catch {
    // Ignore transient local host / Pen restarts cleanly.
  } finally {
    if (gen === pollGeneration) {
      inFlight = false;
      syncBackgroundTimer();
    }
  }
}

function handleAccountBoundary(): void {
  const nextAccountId = currentAccountId();
  if (nextAccountId !== lastAccountId) {
    lastAccountId = nextAccountId;
    pollGeneration += 1;
    inFlight = false;
    emitStandalone(EMPTY);
  }
  syncBackgroundTimer();
}

function startStandalonePolling(): void {
  lastAccountId = currentAccountId();
  const poll = () => void pollStandaloneOnce();
  if (!isPageHidden()) {
    poll();
  } else {
    syncBackgroundTimer();
  }
  stopForegroundPolling = visibleInterval(poll, FOREGROUND_POLL_INTERVAL_MS);

  const onVisibilityChange = () => {
    if (isPageHidden()) {
      syncBackgroundTimer();
    } else {
      clearBackgroundTimer();
    }
  };
  const onFocus = () => {
    clearBackgroundTimer();
    if (!isPageHidden()) poll();
  };
  const stopAccountWatch =
    typeof window !== "undefined" ? onAccountBoundary(handleAccountBoundary) : null;

  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", onVisibilityChange);
  }
  if (typeof window !== "undefined") {
    window.addEventListener("focus", onFocus);
  }
  stopLifecycleWatchers = () => {
    if (typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", onVisibilityChange);
    }
    if (typeof window !== "undefined") {
      window.removeEventListener("focus", onFocus);
    }
    stopAccountWatch?.();
  };
}

function stopAllStandalonePolling(): void {
  pollGeneration += 1;
  inFlight = false;
  lastAccountId = null;
  stopForegroundPolling?.();
  stopForegroundPolling = null;
  clearBackgroundTimer();
  stopLifecycleWatchers?.();
  stopLifecycleWatchers = null;
}

export type ClientPhoneAccountAdmitsStore = ClientPhoneStore<PhoneAccountAdmitRequest>;

export const phoneAccountAdmitsStoreFor = createClientPhoneStoreFactory<PhoneAccountAdmitRequest>({
  empty: EMPTY,
  pollMs: FOREGROUND_POLL_INTERVAL_MS,
  getConfig: activeConfig,
  getFetch: activeFetch,
  pushKey: "phoneAccountAdmitsPush",
  listKey: "phoneAccountAdmits",
  fetchFallback: (c, f) => (f ? fetchPhoneAccountAdmits(c, f) : fetchPhoneAccountAdmits(c)),
  answerRemote: (c, id, accept, f) => (f ? answerPhoneAccountAdmit(c, id, accept, f) : answerPhoneAccountAdmit(c, id, accept)),
  answerNoop: (id, accept) => phoneAccountAdmitsStore.answer(id, accept),
  idOf: (r) => r.id,
});

export const phoneAccountAdmitsStore = {
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    if (listeners.size === 1 && stopForegroundPolling === null && activeConfig() !== null) {
      startStandalonePolling();
    }
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) {
        stopAllStandalonePolling();
      }
    };
  },
  getSnapshot(): ReadonlyArray<PhoneAccountAdmitRequest> {
    return requests;
  },
  async answer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }> {
    const config = activeConfig();
    if (!config) return { ok: false, message: "Local host unavailable." };
    const fetchImpl = activeFetch();
    const result = fetchImpl
      ? await answerPhoneAccountAdmit(config, id, accept, fetchImpl)
      : await answerPhoneAccountAdmit(config, id, accept);
    if (result.ok) {
      emitStandalone(requests.filter((r) => r.id !== id));
    }
    return result;
  },
  __resetForTests(opts?: {
    readonly requests?: ReadonlyArray<PhoneAccountAdmitRequest>;
    readonly config?: FleetHostHttpConfig | null;
    readonly fetchImpl?: FetchLike;
  }): void {
    stopAllStandalonePolling();
    testConfigOverride = opts?.config;
    testFetchOverride = opts?.fetchImpl;
    requests = opts?.requests && opts.requests.length > 0 ? opts.requests : EMPTY;
    for (const listener of listeners) listener();
  },
};
