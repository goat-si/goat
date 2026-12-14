// Per-host isolated `(HostedPenTransport, HostClient)` controller for the hosted browser workspace.
// Switching active hosts (`activeNodeId`) or signing out closes the previous `HostClient` + `HostedPenTransport`
// first (tearing down Host A's tunnel, revoking Host A's asset blobs, and discarding Host A's memory outbox,
// threads, cards, and feeds) and mounts a clean `HostClient` for Host B so cross-host state/outbox leakage is
// impossible. Subscribed via `useSyncExternalStore` in `HostProvider` (zero React `useEffect` hooks).
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import {
  getHostedAuthSnapshot,
  subscribeHostedAuth,
  type HostedAuthSession,
} from "./hostedAuth.ts";
import { setHostedHttpSource } from "./hostedHttp.ts";
import { HostedPenTransport, type HostedPenTransportOptions } from "./hostedPenTransport.ts";
import { registerHostedLiveHandlers } from "./hostedRuntime.ts";
import { readHostedBuildStamp, type HostedBuildStamp } from "./hostedVersion.ts";

export interface HostedLiveEntry {
  readonly client: HostClient;
  readonly rawTransport: HostedPenTransport;
  readonly now: () => Date;
  readonly desktop: false;
  readonly build: HostedBuildStamp | null;
}

export interface HostedSessionController {
  readonly subscribe: (listener: () => void) => () => void;
  readonly getSnapshot: () => HostedLiveEntry;
  readonly dispose: () => void;
}

function targetKeyOf(
  session: HostedAuthSession | null,
  nodeId: string | null,
): { readonly session: HostedAuthSession; readonly nodeId: string } | null {
  if (!session || !nodeId) return null;
  const matched = session.hosts.find((h) => h.nodeId === nodeId) ?? session.hosts[0] ?? null;
  return matched ? { session, nodeId: matched.nodeId } : null;
}

export function createHostedSessionController(
  transportOptions: Omit<HostedPenTransportOptions, "autoFollowAuthStore" | "registerRetryHandler" | "pinnedTarget"> = {},
): HostedSessionController {
  const listeners = new Set<() => void>();
  let currentSession: HostedAuthSession | null = null;
  let currentNodeId: string | null = null;
  let disposed = false;

  const makeEntry = (
    target: { readonly session: HostedAuthSession; readonly nodeId: string } | null,
  ): HostedLiveEntry => {
    const transport = new HostedPenTransport({
      ...transportOptions,
      autoFollowAuthStore: false,
      registerRetryHandler: false,
      pinnedTarget: target,
    });
    setHostedHttpSource(
      () => transport.httpFetch() as typeof fetch | null,
      () => transport.assetHttpFetch() as typeof fetch | null,
    );
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null, storageScope: `volatile:${crypto.randomUUID()}` });
    return {
      client,
      rawTransport: transport,
      now: () => new Date(),
      desktop: false,
      build: readHostedBuildStamp(),
    };
  };

  const initialAuth = getHostedAuthSnapshot();
  const initialTarget =
    initialAuth.status === "authenticated"
      ? targetKeyOf(initialAuth.session, initialAuth.activeNodeId)
      : null;
  currentSession = initialTarget?.session ?? null;
  currentNodeId = initialTarget?.nodeId ?? null;
  let currentEntry: HostedLiveEntry = makeEntry(initialTarget);

  registerHostedLiveHandlers({
    onRetry: () => {
      if (!disposed) currentEntry.rawTransport.forceReconnect();
    },
  });

  const syncWithAuth = (): void => {
    if (disposed) return;
    const snap = getHostedAuthSnapshot();
    const nextTarget =
      snap.status === "authenticated"
        ? targetKeyOf(snap.session, snap.activeNodeId)
        : null;
    const nextSession = nextTarget?.session ?? null;
    const nextNodeId = nextTarget?.nodeId ?? null;
    if (nextSession === currentSession && nextNodeId === currentNodeId) {
      return;
    }
    const previous = currentEntry;
    currentSession = nextSession;
    currentNodeId = nextNodeId;
    // Close old client & transport BEFORE constructing the replacement so Host A's tunnel,
    // outbox, and asset blobs are fully torn down and cannot race with Host B.
    previous.client.retire();
    currentEntry = makeEntry(nextTarget);
    for (const listener of listeners) listener();
  };

  const unsubscribeAuth = subscribeHostedAuth(syncWithAuth);

  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot: () => currentEntry,
    dispose() {
      if (disposed) return;
      disposed = true;
      unsubscribeAuth();
      currentEntry.client.close();
      setHostedHttpSource(null);
      listeners.clear();
    },
  };
}
