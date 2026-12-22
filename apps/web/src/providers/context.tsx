// The host's provider list and the provider port for the GOAT 2 provider screens. One port per host client
// (hostProviderPort.ts); App creates it, installs it for the v1 seam and provides it here.
import { createContext, useContext, useState, useSyncExternalStore, type ReactNode } from "react";
import type { HostProviderPort, PortProviderState } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import type { ProviderPortMethod } from "./providerPortTypes.ts";
import { webT } from "../i18n/index.ts";

interface ProvidersValue { port: HostProviderPort | null; entries: ServerProviderEntry[] | null; refused: string | null; feed: PortProviderState | null; machine: MachineRef | null }
const Ctx = createContext<ProvidersValue>({ port: null, entries: null, refused: null, feed: null, machine: null });

type Held = { entries: ServerProviderEntry[] | null; refused: string | null; feed: PortProviderState | null };

interface PortStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => Held | null;
  /** A refresh this window asked for is running: lists show at once, check stamps included. */
  readonly refreshStarted: () => void;
  /** That refresh answered or failed: a list still held back shows now. */
  readonly refreshSettled: () => void;
}

const portStores = new WeakMap<HostProviderPort, PortStore>();
const emptySubscribe = () => () => {};
const emptySnapshot = () => null;

/** How often a list whose only change is when providers were last checked reaches the screens. */
export const CHECK_STAMP_ONLY_INTERVAL_MS = 60_000;

/** Structural equality of decoded frame values (JSON: plain objects, arrays and primitives). */
function sameFrameValue(previous: unknown, next: unknown): boolean {
  if (previous === next) return true;
  if (typeof previous !== "object" || typeof next !== "object" || previous === null || next === null) return false;
  if (Array.isArray(previous) || Array.isArray(next)) {
    if (!Array.isArray(previous) || !Array.isArray(next) || previous.length !== next.length) return false;
    for (let index = 0; index < previous.length; index += 1) if (!sameFrameValue(previous[index], next[index])) return false;
    return true;
  }
  const before = previous as Record<string, unknown>;
  const after = next as Record<string, unknown>;
  let count = 0;
  for (const key in after) {
    if (!Object.hasOwn(after, key)) continue;
    count += 1;
    if (!Object.hasOwn(before, key) || !sameFrameValue(before[key], after[key])) return false;
  }
  for (const key in before) if (Object.hasOwn(before, key)) count -= 1;
  return count === 0;
}

function sameExceptCheckStamp(previous: ServerProviderEntry, next: ServerProviderEntry): boolean {
  const { probe: previousProbe, ...previousRest } = previous;
  const { probe: nextProbe, ...nextRest } = next;
  const { checkedAt: _previousCheckedAt, ...previousProbeRest } = previousProbe;
  const { checkedAt: _nextCheckedAt, ...nextProbeRest } = nextProbe;
  return sameFrameValue(previousRest, nextRest) && sameFrameValue(previousProbeRest, nextProbeRest);
}

/**
 * The list to show for an incoming frame. Rows equal to the shown ones keep their objects, and a frame equal to the
 * shown list keeps the shown array, so memoized readers (the sidebar's provider map, model pickers) skip it.
 * "stamps": only probe.checkedAt moved, on at least one row.
 */
export function reuseProviderEntries(
  shown: ServerProviderEntry[] | null,
  next: ServerProviderEntry[],
): { readonly entries: ServerProviderEntry[]; readonly change: "none" | "stamps" | "content" } {
  if (shown === null || shown === next) return { entries: next, change: shown === next ? "none" : "content" };
  const byId = new Map(shown.map((entry) => [entry.instanceId, entry]));
  let change: "none" | "stamps" | "content" = shown.length === next.length ? "none" : "content";
  const entries = next.map((entry, index) => {
    const previous = byId.get(entry.instanceId);
    if (previous !== undefined && sameFrameValue(previous, entry)) {
      if (shown[index] !== previous) change = "content";
      return previous;
    }
    if (change !== "content") {
      change = previous !== undefined && shown[index] === previous && sameExceptCheckStamp(previous, entry) ? "stamps" : "content";
    }
    return entry;
  });
  return change === "none" ? { entries: shown, change } : { entries, change };
}

/** One store per port. A replaced port is a different store, so its first render is empty (the previous port's list never shows). */
function storeForPort(port: HostProviderPort): PortStore {
  const existing = portStores.get(port);
  if (existing) return existing;
  let snapshot: Held | null = null;
  const listeners = new Set<() => void>();
  let stops: (() => void)[] | null = null;
  let refreshesRunning = 0;
  let entriesShownAt = 0;
  let deferred: { readonly list: ServerProviderEntry[]; readonly timer: ReturnType<typeof setTimeout> } | null = null;
  const dropDeferred = () => {
    if (deferred) clearTimeout(deferred.timer);
    deferred = null;
  };
  const emit = (patch: Partial<Held>) => {
    snapshot = { entries: null, refused: null, feed: null, ...snapshot, ...patch };
    for (const listener of [...listeners]) listener();
  };
  const showEntries = (list: ServerProviderEntry[]) => {
    const { entries, change } = reuseProviderEntries(snapshot?.entries ?? null, list);
    if (change === "none") {
      dropDeferred();
      if (snapshot?.refused != null) emit({ refused: null });
      return;
    }
    const now = Date.now();
    // A re-check moves every row's stamp although nothing shown changed; it re-rendered every provider reader
    // (the whole app sits under this provider). Those land at most once per interval, never lost, and at once
    // when this window asked for the refresh.
    if (change === "stamps" && refreshesRunning === 0 && snapshot?.refused == null && now - entriesShownAt < CHECK_STAMP_ONLY_INTERVAL_MS) {
      if (deferred) {
        deferred = { list, timer: deferred.timer };
        return;
      }
      deferred = {
        list,
        timer: setTimeout(showDeferred, CHECK_STAMP_ONLY_INTERVAL_MS - (now - entriesShownAt)),
      };
      return;
    }
    dropDeferred();
    entriesShownAt = now;
    emit({ refused: null, entries });
  };
  const showDeferred = () => {
    const pending = deferred?.list;
    dropDeferred();
    if (pending && stops !== null) {
      entriesShownAt = Date.now();
      emit({ entries: reuseProviderEntries(snapshot?.entries ?? null, pending).entries });
    }
  };
  // Readers of the feed state use its status, refusal and handoff flag; the list comes from entries above. The client
  // publishes a new feed object with every providers frame, which re-rendered everything under this provider.
  const showFeed = (feed: PortProviderState) => {
    const shown = snapshot?.feed;
    if (
      shown != null &&
      shown.status === feed.status &&
      shown.generation === feed.generation &&
      shown.refusal === feed.refusal &&
      shown.providerHandoff === feed.providerHandoff
    ) {
      return;
    }
    emit({ feed });
  };
  const store: PortStore = {
    subscribe(notify) {
      listeners.add(notify);
      if (stops === null) {
        stops = [
          port.subscribe((list) => showEntries(list as ServerProviderEntry[])),
          port.onRefused((refused) => emit({ refused })),
          port.watchState(showFeed),
        ];
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size > 0 || stops === null) return;
        for (const stop of stops) stop();
        stops = null;
        snapshot = null;
        dropDeferred();
        refreshesRunning = 0;
        entriesShownAt = 0;
      };
    },
    getSnapshot() {
      return snapshot;
    },
    refreshStarted() {
      refreshesRunning += 1;
    },
    refreshSettled() {
      refreshesRunning = Math.max(0, refreshesRunning - 1);
      if (refreshesRunning === 0) showDeferred();
    },
  };
  portStores.set(port, store);
  return store;
}

/** `machine`: the other machine this port's providers belong to; none for this machine. */
export function ProvidersProvider({ port, machine = null, children }: { port: HostProviderPort | null; machine?: MachineRef | null; children: ReactNode }) {
  const store = port ? storeForPort(port) : null;
  const held = useSyncExternalStore(store ? store.subscribe : emptySubscribe, store ? store.getSnapshot : emptySnapshot, emptySnapshot);
  const entries = held?.entries ?? null;
  const refused = held?.refused ?? null;
  const feed = held?.feed ?? null;
  // React Compiler keeps this value while its five parts are unchanged, so a parent render or an unchanged list
  // re-renders no provider reader.
  return <Ctx.Provider value={{ port, entries, refused, feed, machine }}>{children}</Ctx.Provider>;
}

/** The same providers context with another machine's provider list for one subtree (a page scoped to another
 * machine): its model pickers offer that machine's providers. */
export function ScopedProviderEntries({ entries, machine = null, children }: { readonly entries: ServerProviderEntry[] | null; readonly machine?: MachineRef | null; readonly children: ReactNode }) {
  const outer = useContext(Ctx);
  return <Ctx.Provider value={{ ...outer, entries, refused: null, machine }}>{children}</Ctx.Provider>;
}

/** The providers feed state (null before the port attaches): whether the current subscription has sent a list. */
export const useProviderFeed = () => useContext(Ctx).feed;

/** Why the host refused the providers subscription (no providers module), or null. */
export const useProvidersRefused = () => useContext(Ctx).refused;

/** The host's provider entries (null until the first providers frame). */
export const useProviderEntries = () => useContext(Ctx).entries;
/** The other machine the provider entries belong to (a page scoped to it), or null for this machine. */
export const useProvidersMachine = () => useContext(Ctx).machine;
/** The port to this machine's provider list (null when not connected); one per page, so it can key a subscription. */
export const useProviderPort = () => useContext(Ctx).port;

/** True when the host advertises cross-provider context handoff (`providers.providerHandoff === true`). */
export const useProviderHandoff = () => useContext(Ctx).feed?.providerHandoff === true;

/** A provider command by v1 method name (hostProviderPort.toCommand); rejects with the host's sentence. */
export function useProviderCall() {
  const { port } = useContext(Ctx);
  return async <T = unknown>(method: ProviderPortMethod, payload: unknown): Promise<T> => {
    if (!port) throw new Error(webT("providers.notConnected"));
    if (method !== "server.refreshProviders") return (await port.call(method, payload)) as T;
    const store = storeForPort(port);
    store.refreshStarted();
    return (await port.call(method, payload).finally(() => store.refreshSettled())) as T;
  };
}

/** Runs actions one at a time per key and keeps the last failure as a sentence for the screen. */
export function useAction() {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** Runs the action; resolves true when it went through, false when it failed (the sentence is in error). */
  const run = async (key: string, f: () => Promise<unknown>): Promise<boolean> => {
    setBusy(key); setError(null);
    return await (async () => {
      try { await f(); return true; } catch (e) { setError(e instanceof Error ? e.message : String(e)); return false; }
    })().finally(() => setBusy(null));
  };
  return { busy, error, setError, run };
}

