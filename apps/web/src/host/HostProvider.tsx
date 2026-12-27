// React access to the HostClient (useSyncExternalStore). Host choice: preload `window.goat2Host` or
// `?host=&token=` → real host; `?fake=<scene>` → fake host (verification); otherwise, only in the browser
// prototype, the fake host in demo mode with a visible "Demo" tag. The fake host lives in ./demoHost.ts and is loaded
// with a dynamic import only for those last two (loadHostFromLocation), so it stays out of the production entry chunk.
import { createContext, useContext, useEffect, useLayoutEffect, useRef, useSyncExternalStore, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { askAccountAgain } from "../auth/askAccountAgain.ts";
import { useInitialAccountPending } from "../auth/cloudAccountClient.ts";
import { BootScreen } from "../shell/BootScreen.tsx";
import { desktopWakeups, type DesktopWakeup } from "./desktopWakeups.ts";
import { HostClient } from "./client.ts";
import { localStorageCache } from "./client/cache.ts";
import { newId, type HostSnapshot, type HostClientActions, type MachineOpenState } from "@goat2/client";
import { captureLocationAuthToken } from "./hostHttpBase.ts";
import { desktopHostEndpoint, subscribeDesktopHostEndpoint, type DesktopHostEndpoint } from "./desktopHostEndpoint.ts";
import { ownerStores, snapshotStorage } from "./secureSnapshot.ts";
import { hostAccountSuspected, hostOwnerScopes, hostStorageScope, hostUiScope, hostUiScopes, onAccountBoundary } from "./hostIdentity.ts";
import { tokenMayBeOutdated } from "./hostRefusal.ts";
import { memoryStorage, localStorageOutbox } from "./outbox.ts";
import { createOwnerHandover } from "./ownerHandover.ts";
import { AskForAccount, OwnerPending } from "./OwnerPending.tsx";
import { SwitchableTransport } from "./switchableTransport.ts";
import { OfflineTransport, WebSocketTransport, type Transport } from "./transport.ts";
import { bootstrapHostedAuthIfNeeded } from "../hosted/hostedAuth.ts";
import { setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { isHostedBrowserOrigin } from "../hosted/hostedRuntime.ts";
import { loadHostedSessionClient } from "../hosted/hostedChunks.ts";
import type { HostedSessionController } from "../hosted/hostedSessionClient.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { keyMachine } from "./threadIdentity.ts";
import { threadPopoutOutboxKey } from "../desktop/threadPopoutOutbox.ts";
import { parseThreadPopoutLocation } from "../popout/threadPopoutLocation.ts";
import { deriveThread, stoppedThread, streamingEntries, type DerivedThread, type ThreadView } from "./store.ts";

export interface Goat2HostConfig {
  wsUrl: string | null;
  token: string | null;
  build?: { commit: string; branch: string; builtAt: string; dirty?: boolean };
  /** P4-A desktop preload: the current endpoint (empty until the local host is ready). Absent in older desktop builds. */
  getHostEndpoint?: () => DesktopHostEndpoint;
  /** P4-A desktop preload: every endpoint change (host ready, new server start, host gone); returns an unsubscribe. */
  onHostEndpointChanged?: (listener: (endpoint: DesktopHostEndpoint) => void) => () => void;
}
declare global { interface Window { goat2Host?: Goat2HostConfig } }

/** `transport` is the woken one (desktop sleep/wake); `rawTransport` is what HostClient talks to. */
export interface HostContextValue { transport?: Transport & { wake(reason: DesktopWakeup): void }; rawTransport?: Transport; client: HostClient; now: () => Date; desktop: boolean; build: Goat2HostConfig["build"] | null; hostedSession?: HostedSessionController; localSession?: LocalSession; ownerPending?: boolean }
const Ctx = createContext<HostContextValue | null>(null);

let activeHostClient: HostClient | null = null;

/** The active mounted HostProvider's client, for synchronous readers outside React hooks (e.g. readThreadShell). */
export function getActiveHostClient(): HostClient | null {
  return activeHostClient;
}

function publishActiveHostClient(client: HostClient): void {
  activeHostClient = client;
}

interface LocalSession {
  subscribe(listener: () => void): () => void;
  getSnapshot(): HostContextValue;
}

/** One client per owner. A transient endpoint loss keeps its subscriptions and drafts.
 * A different credential must retire the old send queue before opening the new socket. */
function createLocalSession(injected: Goat2HostConfig | undefined, url: string | null, token: string | null, loc: Location): HostContextValue {
  const desktop = injected !== undefined;
  const popout = desktop && parseThreadPopoutLocation(loc.pathname, loc.search);
  const listeners = new Set<() => void>();
  let current: HostContextValue;
  let bound: DesktopHostEndpoint | null = null;
  const outboxKey = (scope: string) => popout ? threadPopoutOutboxKey(popout, scope) : `goat2.outbox.v2.${scope}`;
  const handover = desktop ? createOwnerHandover(outboxKey) : null;
  /** `restarted`: only the endpoint changed, and nobody has said yet whose account it is. Else the account answered. */
  const replace = (endpoint: DesktopHostEndpoint, pending: Transport | null, restarted: boolean) => {
    handover?.leave(current.client, restarted);
    current.client.retire();
    current = make(endpoint, pending);
    handover?.settle(current.client, restarted);
    if (handover?.waiting()) current = { ...current, ownerPending: true };
    for (const notify of [...listeners]) notify();
  };
  const make = (endpoint: DesktopHostEndpoint, pending?: Transport | null): HostContextValue => {
    const scope = hostStorageScope(desktop, endpoint.wsUrl, endpoint.token);
    // In-memory identity is independent of storage permission and account readiness.
    bound = endpoint.wsUrl ? endpoint : null;
    const socket = pending ?? new WebSocketTransport(null, null, {
      waiting: endpoint.status === "down" || !injected?.onHostEndpointChanged ? "down" : "pending",
      subscribeEndpoint: (listener) => subscribeDesktopHostEndpoint((next) => {
        if (next.wsUrl && bound && (next.wsUrl !== bound.wsUrl || next.token !== bound.token)) {
          replace(next, null, true);
          return;
        }
        if (next.wsUrl) bound = next;
        listener(next);
      }, injected),
      ...(desktop ? { mayBeOutdated: tokenMayBeOutdated } : {}),
    });
    if (!pending && endpoint.wsUrl && socket instanceof WebSocketTransport) socket.setEndpoint(endpoint.wsUrl, endpoint.token, "pending");
    const storage = scope && endpoint.token ? snapshotStorage(scope, endpoint.token) : null;
    const transport = new SwitchableTransport(socket);
    const client = new HostClient(transport, {
      outbox: scope && storage ? localStorageOutbox(outboxKey(scope), () => storage) : memoryStorage(),
      cache: popout || !storage ? null : localStorageCache(`goat2.cards.v2.${scope}`, undefined, storage),
      storageScope: scope ?? `volatile:${newId()}`,
      demo: null,
      cardsWaitForStatus: true,
    });
    if (storage) ownerStores.set(client, storage);
    const uiScope = scope ? hostUiScope(desktop, endpoint.wsUrl, endpoint.token) : null;
    if (uiScope) {
      hostUiScopes.set(client, uiScope);
      if (desktop) hostOwnerScopes.set(client, uiScope);
    }
    return { client, transport, rawTransport: transport, now: () => new Date(), desktop, build: injected?.build ?? null };
  };
  const endpoint = () => desktopHostEndpoint(injected) ?? { wsUrl: url, token };
  current = make(endpoint());
  return { ...current, localSession: {
    getSnapshot: () => current,
    subscribe(notify) {
      listeners.add(notify);
      const sync = () => {
        const next = endpoint();
        const previous = current.client.storageScope;
        const scope = hostStorageScope(desktop, next.wsUrl, next.token);
        if (scope === previous) return;
        const initial = scope && previous?.startsWith("volatile:") && !current.client.getSnapshot().everConnected &&
          next.wsUrl === bound?.wsUrl && next.token === bound.token;
        const pending = initial && current.transport instanceof SwitchableTransport ? current.transport.takePendingSocket() : null;
        // A refused token that may only be old says nothing about the account: what waits keeps waiting.
        replace(next, pending, hostAccountSuspected());
      };
      const stop = onAccountBoundary(sync);
      // The account can settle before React commits the route.
      const latest = endpoint();
      if (hostStorageScope(desktop, latest.wsUrl, latest.token) && current.client.storageScope?.startsWith("volatile:")) sync();
      return () => { listeners.delete(notify); stop(); };
    },
  } };
}

/** The host this location names (desktop preload, `?host=`, or none: offline), or null when it is one whose code
 * loadHostFromLocation loads on demand: the hosted origin's session, or the fake host (`?fake=<scene>`, or the browser
 * prototype's demo). */
export function createHostFromLocation(loc: Location = window.location): HostContextValue | null {
  const injected = window.goat2Host;
  if (!injected && isHostedBrowserOrigin(loc)) {
    // Hosted browser origins never honor `?host=` or `?token=`/`#token=` overrides; scrub stray tokens and defer to loadHostedHost.
    captureLocationAuthToken(loc);
    return null;
  }
  const params = new URLSearchParams(loc.search);
  const urlToken = captureLocationAuthToken(loc);
  const hostParam = params.get("host");
  if (injected || hostParam) {
    return createLocalSession(injected, hostParam, urlToken, loc);
  }
  const fakeScene = params.get("fake");
  if (fakeScene === null && import.meta.env.VITE_GOAT2_MODE !== "prototype") {
    // No host configured (e.g. a desktop build whose preload failed): show the real disconnected
    // state. An unknown host must not adopt a different session’s data.
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null, storageScope: `volatile:${newId()}` });
    return { client, now: () => new Date(), desktop: false, build: null };
  }
  return null;
}

/** The fake scene (`?fake=` value, or null for the prototype demo) when this location asks for the fake host. */
function fakeSceneFromLocation(loc: Location): string | null {
  return new URLSearchParams(loc.search).get("fake");
}

/**
 * Hosted browser workspace (`nightly.app.trygoat.ai` / `app.trygoat.ai`): scrub `#web_auth=` immediately (before the
 * first await) and bridge authenticated sessions over Noise_IK E2EE Pen Relay without touching localStorage. A per-host
 * controller isolates each host's HostClient, memory outbox, and asset blobs across host switches.
 */
async function loadHostedHost(loc: Location): Promise<HostContextValue> {
  // Hosted from the first task on, with no connection yet: whatever asks meanwhile gets nothing, never this origin.
  setHostedHttpSource(() => null);
  void bootstrapHostedAuthIfNeeded({ hostedOrigin: true, loc });
  const { createHostedSessionController } = await loadHostedSessionClient();
  const hostedSession = createHostedSessionController();
  return { ...hostedSession.getSnapshot(), hostedSession };
}

/** createHostFromLocation, else the hosted session, else the fake host from ./demoHost.ts, each imported only now. */
export async function loadHostFromLocation(loc: Location = window.location): Promise<HostContextValue> {
  const configured = createHostFromLocation(loc);
  if (configured) return configured;
  if (isHostedBrowserOrigin(loc)) return loadHostedHost(loc);
  const { createDemoHost } = await import("./demoHost.ts");
  return createDemoHost(new URLSearchParams(loc.search), fakeSceneFromLocation(loc));
}

/**
 * How a boot screen tries again: in place, by reconnecting the socket and reading the account at once. The read keeps its
 * place in Pen's retries (silent), so a retry never makes the wait longer. A ?host= page must not reload, which would drop
 * the token hostHttpBase.ts scrubbed from the address. The desktop's preload tells of a host started again with another
 * port or token (onHostEndpointChanged) and both follow it; only an older preload without that needs the reload (undefined).
 */
export function bootRetry(client: HostClient): (() => void) | undefined {
  if (typeof window !== "undefined" && window.goat2Host && !window.goat2Host.onHostEndpointChanged) return undefined;
  return () => {
    client.reconnectNow();
    void askAccountAgain();
  };
}

// The popout does not mount Workspace. Subscribe here too, before either composer
// can accept text or files, and keep the authenticated shell through later refreshes.
function InitialAccount({ children, offline }: { children: ReactNode; offline: ReactNode }) {
  const pending = useInitialAccountPending();
  const client = useClient();
  const closed = useHostSelector((s) => s.connection === "closed" || Boolean(s.accessRefused), Object.is);
  if (!pending || !client.storageScope?.startsWith("volatile:")) return children;
  return closed && offline ? offline : <BootScreen phase="starting" retry={bootRetry(client)} />;
}

export function HostProvider({ value, children, offline }: { value: HostContextValue; children: ReactNode; offline?: ReactNode }) {
  const hostedSession = value.hostedSession;
  const liveHosted = useSyncExternalStore(
    hostedSession ? hostedSession.subscribe : NOOP_SUBSCRIBE,
    () => (hostedSession ? hostedSession.getSnapshot() : null),
    () => (hostedSession ? hostedSession.getSnapshot() : null),
  );
  const local = value.localSession;
  const localValue = useSyncExternalStore(local?.subscribe ?? NOOP_SUBSCRIBE, local?.getSnapshot ?? (() => value));
  const resolvedValue: HostContextValue = liveHosted
    ? { ...liveHosted, ...(hostedSession ? { hostedSession } : {}) }
    : localValue;
  // Set synchronously so first-render readers and immediate event handlers see the mounted client.
  // A call (not an assignment) so React Compiler compiles the provider; it runs on every render as before.
  publishActiveHostClient(resolvedValue.client);
  useLayoutEffect(() => {
    activeHostClient = resolvedValue.client;
    return () => {
      if (activeHostClient === resolvedValue.client) activeHostClient = null;
    };
  }, [resolvedValue.client]);
  useEffect(() => {
    const bridge = window.goat2Desktop;
    const transport = resolvedValue.transport;
    if (!bridge?.onSystemWake || !transport) return;
    return desktopWakeups({ onSystemWake: bridge.onSystemWake.bind(bridge), window, document, nowMs: Date.now }, (reason) => transport.wake(reason));
  }, [resolvedValue.transport]);
  // oxlint-disable-next-line goat/react-effect-budget -- syncs document visibility to HostClient machine-interest coordinator
  useEffect(() => {
    if (typeof document === "undefined") return;
    const syncVisibility = () => {
      resolvedValue.client.setDocumentHidden(document.visibilityState === "hidden");
    };
    syncVisibility();
    document.addEventListener("visibilitychange", syncVisibility);
    return () => document.removeEventListener("visibilitychange", syncVisibility);
  }, [resolvedValue.client]);
  return <Ctx.Provider key={resolvedValue.client.rendererSession} value={resolvedValue}>{!local ? children : <>
    <AskForAccount ownerPending={resolvedValue.ownerPending === true} />
    {resolvedValue.ownerPending ? <OwnerPending offline={offline}>{children}</OwnerPending> : <InitialAccount offline={offline}>{children}</InitialAccount>}
  </>}</Ctx.Provider>;
}

/**
 * Hold elevated interest (`"focus"` or `"visible"`) in a remote machine while mounted.
 * Safe outside `HostProvider` (no-op in isolated component tests); `"summary"` or `null` holds nothing.
 */
export function useMachineInterest(
  machine: MachineRef | null,
  level: "focus" | "visible" | "summary",
  options?: { readonly open?: boolean },
): void {
  const client = useOptionalHostClient();
  const nodeId = machine?.nodeId ?? null;
  const name = machine?.name ?? null;
  const open = options?.open;
  // oxlint-disable-next-line goat/react-effect-budget -- holds and releases per-machine Pen 2 interest on HostClient
  useEffect(() => {
    if (!client || nodeId === null || name === null) return;
    if (level !== "focus" && level !== "visible") return;
    return client.holdMachineInterest({ nodeId, name }, level, open === undefined ? undefined : { open });
  }, [client, nodeId, name, level, open]);
}

const IDLE_MACHINE_OPEN: MachineOpenState = Object.freeze({ status: "idle" });
const NOOP_SUBSCRIBE = () => () => {};

/**
 * Subscribe to the latest `open_machine` dial outcome for `nodeId`.
 * Safe outside `HostProvider` (returns `{ status: "idle" }`).
 */
export function useMachineOpenState(nodeId: string | null): MachineOpenState {
  const client = useOptionalHostClient();
  // One subscribe per (client, nodeId): React Compiler keeps the function while both stay the same.
  const subscribe =
    client && nodeId !== null
      ? (cb: () => void) => client.watchMachineOpenState(nodeId, cb)
      : NOOP_SUBSCRIBE;
  const read = () => (client && nodeId !== null ? client.getMachineOpenState(nodeId) : IDLE_MACHINE_OPEN);
  return useSyncExternalStore(subscribe, read, () => IDLE_MACHINE_OPEN);
}

/** The host client when a HostProvider is mounted, else null (v1 surfaces rendered alone, as in their browser tests). */
const DEFAULT_HOST_NOW = () => new Date();

export function useOptionalHostClient(): HostClient | null {
  return useContext(Ctx)?.client ?? null;
}

/** Reads the smoothed round trip to this window's host (ms); null without a host or before the first sample. */
export function useOptionalHostRtt(): () => number | null {
  const transport = useContext(Ctx)?.rawTransport;
  return () => transport?.getSmoothedRttMs?.() ?? null;
}

export function useOptionalHostNow(): () => Date {
  return useContext(Ctx)?.now ?? DEFAULT_HOST_NOW;
}

export function useHostContext(): HostContextValue {
  const v = useContext(Ctx);
  if (!v) throw new Error("HostProvider missing");
  return v;
}

/** One level deep equality: same keys with identical values (arrays compared item by item). */
export function shallowEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (!Object.is(a[i], b[i])) return false;
    return true;
  }
  if (Array.isArray(b)) return false;
  const objA = a as Record<string, unknown>;
  const objB = b as Record<string, unknown>;
  let countA = 0;
  for (const k in objA) {
    if (!Object.prototype.hasOwnProperty.call(objA, k)) continue;
    countA++;
    if (!Object.prototype.hasOwnProperty.call(objB, k) || !Object.is(objA[k], objB[k])) return false;
  }
  let countB = 0;
  for (const k in objB) {
    if (Object.prototype.hasOwnProperty.call(objB, k)) countB++;
  }
  return countA === countB;
}

/**
 * A slice of the host snapshot: the component re-renders only when the slice changes (shallow compare by default).
 * The client already wakes listeners at most once per animation frame.
 */
export function useHostSelector<T>(select: (s: HostSnapshot) => T, equal: (a: T, b: T) => boolean = shallowEqual): T {
  const { client } = useHostContext();
  const last = useRef<{ value: T } | null>(null);
  // The selection is recomputed on every read (cheap), so a selector whose inputs changed (another threadId) never
  // returns the previous one's value; an equal result keeps the previous object, so nothing re-renders for it.
  const read = () => {
    const value = select(client.getSnapshot());
    const prev = last.current;
    if (prev && equal(prev.value, value)) return prev.value;
    last.current = { value };
    return value;
  };
  return useSyncExternalStore(client.subscribe, read);
}
export function useClient(): HostClient { return useHostContext().client; }
/** Frozen static HostClient action bundle separated from reactive HostSnapshot state (H-21). */
export function useClientActions(): HostClientActions {
  const client = useHostContext().client;
  return client.actions ?? (client as unknown as HostClientActions);
}

interface RefCountedSubscriber {
  readonly subscribe: (cb: () => void) => () => void;
  active: number;
}
const threadSubscribersByClient = new WeakMap<object, Map<string, RefCountedSubscriber>>();
function threadSubscriberFor(client: HostClient, threadId: string | null): (cb: () => void) => () => void {
  if (!threadId) return NOOP_SUBSCRIBE;
  if (typeof client.subscribeThread !== "function") return client.subscribe;
  let byId = threadSubscribersByClient.get(client);
  if (!byId) {
    byId = new Map();
    threadSubscribersByClient.set(client, byId);
  }
  let entry = byId.get(threadId);
  if (!entry) {
    const map = byId;
    const holder: RefCountedSubscriber = {
      active: 0,
      subscribe(cb: () => void) {
        holder.active += 1;
        const off = client.subscribeThread(threadId, cb);
        let released = false;
        return () => {
          if (released) return;
          released = true;
          off();
          holder.active -= 1;
          if (holder.active === 0 && map.get(threadId) === holder) {
            map.delete(threadId);
          }
        };
      },
    };
    entry = holder;
    byId.set(threadId, entry);
  }
  return entry.subscribe;
}

/** useHostSelector for a slice of the cards, bots or connection: streamed text never runs it (lib/cardsSubscribe.ts). */
export function useCardsSelector<T>(select: (s: HostSnapshot) => T, equal: (a: T, b: T) => boolean = shallowEqual): T {
  const { client } = useHostContext();
  const last = useRef<{ value: T } | null>(null);
  const read = () => {
    const value = select(client.getSnapshot());
    const prev = last.current;
    if (prev && equal(prev.value, value)) return prev.value;
    last.current = { value };
    return value;
  };
  return useSyncExternalStore(cardsSubscribeOf(client), read);
}

const subscribeWithoutHost = () => () => {};

/**
 * useHostSelector for components that also render without a HostProvider (`client` null gives `fallback`). Reading
 * `client.getSnapshot()` in render instead would let React Compiler keep the first answer for the client's lifetime.
 */
export function useOptionalHostSelector<T>(
  client: HostClient | null,
  select: (s: HostSnapshot) => T,
  fallback: T,
  equal: (a: T, b: T) => boolean = shallowEqual,
): T {
  return useOptionalSelector(client, client === null ? subscribeWithoutHost : client.subscribe, select, fallback, equal);
}

/** useCardsSelector for components that also render without a HostProvider. */
export function useOptionalCardsSelector<T>(
  client: HostClient | null,
  select: (s: HostSnapshot) => T,
  fallback: T,
  equal: (a: T, b: T) => boolean = shallowEqual,
): T {
  return useOptionalSelector(client, client === null ? subscribeWithoutHost : cardsSubscribeOf(client), select, fallback, equal);
}

function useOptionalSelector<T>(
  client: HostClient | null,
  subscribe: (cb: () => void) => () => void,
  select: (s: HostSnapshot) => T,
  fallback: T,
  equal: (a: T, b: T) => boolean,
): T {
  const last = useRef<{ value: T } | null>(null);
  const read = () => {
    if (client === null) return fallback;
    const value = select(client.getSnapshot());
    const prev = last.current;
    if (prev && equal(prev.value, value)) return prev.value;
    last.current = { value };
    return value;
  };
  return useSyncExternalStore(subscribe, read, () => fallback);
}

/** The same host context with another client for one subtree (a page scoped to another machine), without the
 * mounted host's side effects (wake, visibility, the active client). */
export function ScopedClientProvider({ client, children }: { readonly client: HostClient; readonly children: ReactNode }) {
  const outer = useHostContext();
  return <Ctx.Provider value={{ ...outer, client }}>{children}</Ctx.Provider>;
}

function hasOwnKeys(record: Record<string, unknown>): boolean {
  for (const _ in record) return true;
  return false;
}

// deriveThread folds the finished log lines (and the checkpoint fold), then appends live answer text. The store keeps a
// thread's lines array while text streams, so the line fold is computed once per new line and cached by that array;
// each delta only appends the current streaming entries to it (no refold).
const foldByLines = new WeakMap<object, { fold: ThreadView["checkpointFold"]; base: DerivedThread; live: { streaming: object; streamKinds: object; derived: DerivedThread } | null }>();
const derivedEmpty = deriveThread(undefined);
export function deriveThreadCached(view: ThreadView | undefined): DerivedThread {
  if (!view) return derivedEmpty;
  let hit = foldByLines.get(view.lines);
  if (!hit || hit.fold !== view.checkpointFold) {
    hit = { fold: view.checkpointFold, base: deriveThread({ ...view, streaming: {}, streamKinds: {} }), live: null };
    foldByLines.set(view.lines, hit);
  }
  if (!hasOwnKeys(view.streaming)) return hit.base;
  if (hit.live && hit.live.streaming === view.streaming && hit.live.streamKinds === view.streamKinds) return hit.live.derived;
  const liveEntries = streamingEntries(view);
  const derived = liveEntries.length === 0 ? hit.base : { ...hit.base, entries: [...hit.base.entries, ...liveEntries] };
  hit.live = { streaming: view.streaming, streamKinds: view.streamKinds, derived };
  return derived;
}

type ThreadResult = DerivedThread & { caughtUp: boolean; hasOlder: boolean };
const stoppedByDerived = new WeakMap<DerivedThread, { fencedAt: string; stopped: DerivedThread }>();
const threadResultByDerived = new WeakMap<DerivedThread, Array<ThreadResult | undefined>>();

function withFence(cached: DerivedThread, fencedAt: string | null): DerivedThread {
  if (fencedAt === null) return cached;
  const hit = stoppedByDerived.get(cached);
  if (hit && hit.fencedAt === fencedAt) return hit.stopped;
  const stopped = stoppedThread(cached, fencedAt);
  stoppedByDerived.set(cached, { fencedAt, stopped });
  return stopped;
}

export function withThreadMeta(derived: DerivedThread, caughtUp: boolean, hasOlder: boolean): ThreadResult {
  const idx = (caughtUp ? 2 : 0) | (hasOlder ? 1 : 0);
  let slots = threadResultByDerived.get(derived);
  if (!slots) {
    slots = [undefined, undefined, undefined, undefined];
    threadResultByDerived.set(derived, slots);
  }
  let hit = slots[idx];
  if (!hit) {
    hit = { ...derived, caughtUp, hasOlder };
    slots[idx] = hit;
  }
  return hit;
}

const watchedSubscribersByClient = new WeakMap<HostClient, Map<string, (listener: () => void) => () => void>>();
/** threadSubscriberFor that also watches the thread on its host for as long as it is subscribed. */
function watchedThreadSubscriberFor(client: HostClient, threadId: string | null, owner: MachineRef | undefined): (listener: () => void) => () => void {
  if (!threadId) return NOOP_SUBSCRIBE;
  const byThread = watchedSubscribersByClient.get(client) ?? new Map<string, (listener: () => void) => () => void>();
  watchedSubscribersByClient.set(client, byThread);
  const key = threadId + "\0" + (owner?.nodeId ?? "");
  const existing = byThread.get(key);
  if (existing) return existing;
  let active = 0;
  const subscribe = (listener: () => void) => {
    active += 1;
    byThread.set(key, subscribe);
    // The listener first, so it hears what the watch brings at once.
    const unsubscribe = threadSubscriberFor(client, threadId)(listener);
    const unwatch = client.watchThread(threadId, owner);
    return () => {
      unwatch();
      unsubscribe();
      active -= 1;
      if (active === 0 && byThread.get(key) === subscribe) byThread.delete(key);
    };
  };
  byThread.set(key, subscribe);
  return subscribe;
}

/** Subscribe to a thread while mounted; returns its derived view. */
export function useThread(threadId: string | null, owner?: MachineRef): ThreadResult {
  const { client } = useHostContext();
  const view = useThreadViewFrom(client, threadId, watchedThreadSubscriberFor(client, threadId, owner));
  // A machine-scoped key whose card has not arrived (a child or link of a thread on another machine) still names its
  // machine: hold interest in it so the host links that machine and the card can arrive (owner bug 2026-12-04).
  const remoteMachine = useCardsSelector(
    (s) => (threadId ? s.state.cards[threadId]?.machine ?? keyMachine(s.state.cards, threadId) : null),
    (a, b) => a?.nodeId === b?.nodeId && a?.name === b?.name,
  );
  useMachineInterest(remoteMachine, "focus", { open: true });
  // Lane C C5-3: a fenced thread's transcript stops where its log stops (no live run, queue, starting rows or asks).
  const fencedAt = useCardsSelector((s) => (threadId ? s.state.cards[threadId]?.fenced?.at ?? null : null), Object.is);
  const derived = withFence(deriveThreadCached(view), fencedAt);
  return withThreadMeta(derived, view?.caughtUp ?? false, view?.hasOlder ?? false);
}

// The timeline also projects requests directly from log lines, independently of
// the dock. Keep replay cursors and the live fold intact in the client.
const displayViews = new WeakMap<ThreadView, ThreadView>();
function displayView(view: ThreadView | undefined, open: boolean) {
  if (!view || (open && view.caughtUp && !view.subscriptionError)) return view;
  const saved = displayViews.get(view);
  if (saved) return saved;
  const lines = view.lines.filter((line) => line.type !== "request.opened" && line.type !== "request.resolved" &&
    !(line.type === "item.completed" && (line.item.type === "user_input_request" || line.item.type === "approval_request")))
    .map((line) => line.type === "checkpoint" ? { ...line, fold: { ...line.fold, openRequests: [] } } : line);
  const checkpointFold = view.checkpointFold;
  const safe = { ...view, lines, ...(checkpointFold ? { checkpointFold: { ...checkpointFold, openRequests: [] } } : {}) };
  displayViews.set(view, safe);
  return safe;
}

/** Display view of the thread. Only a live caught-up subscription can show its requests. */
export function useThreadView(threadId: string | null): ThreadView | undefined {
  // Slice-scoped subscription: streaming deltas on other threads or card updates never wake this hook.
  const { client } = useHostContext();
  return useThreadViewFrom(client, threadId, threadSubscriberFor(client, threadId));
}

function useThreadViewFrom(client: HostClient, threadId: string | null, subscribe: (listener: () => void) => () => void): ThreadView | undefined {
  return useSyncExternalStore(
    subscribe,
    () => {
      const snapshot = client.getSnapshot();
      return threadId ? displayView(snapshot.state.threads[threadId], snapshot.connection === "open") : undefined;
    },
  );
}
