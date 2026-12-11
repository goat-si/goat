// The host's provider list and the provider port for the GOAT 2 provider screens. One port per host client
// (hostProviderPort.ts); App creates it, installs it for the v1 seam and provides it here.
import { createContext, useContext, useState, useSyncExternalStore, type ReactNode } from "react";
import type { HostProviderPort, PortProviderState } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";
import type { ProviderPortMethod } from "./providerPortTypes.ts";
import { webT } from "../i18n/index.ts";

interface ProvidersValue { port: HostProviderPort | null; entries: ServerProviderEntry[] | null; refused: string | null; feed: PortProviderState | null }
const Ctx = createContext<ProvidersValue>({ port: null, entries: null, refused: null, feed: null });

type Held = { entries: ServerProviderEntry[] | null; refused: string | null; feed: PortProviderState | null };

interface PortStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => Held | null;
}

const portStores = new WeakMap<HostProviderPort, PortStore>();
const emptySubscribe = () => () => {};
const emptySnapshot = () => null;

/** One store per port. A replaced port is a different store, so its first render is empty (the previous port's list never shows). */
function storeForPort(port: HostProviderPort): PortStore {
  const existing = portStores.get(port);
  if (existing) return existing;
  let snapshot: Held | null = null;
  const listeners = new Set<() => void>();
  let stops: (() => void)[] | null = null;
  const emit = (patch: Partial<Held>) => {
    snapshot = { entries: null, refused: null, feed: null, ...snapshot, ...patch };
    for (const listener of [...listeners]) listener();
  };
  const store: PortStore = {
    subscribe(notify) {
      listeners.add(notify);
      if (stops === null) {
        stops = [
          port.subscribe((list) => emit({ refused: null, entries: list as ServerProviderEntry[] })),
          port.onRefused((refused) => emit({ refused })),
          port.watchState((feed) => emit({ feed })),
        ];
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size > 0 || stops === null) return;
        for (const stop of stops) stop();
        stops = null;
        snapshot = null;
      };
    },
    getSnapshot() {
      return snapshot;
    },
  };
  portStores.set(port, store);
  return store;
}

export function ProvidersProvider({ port, children }: { port: HostProviderPort | null; children: ReactNode }) {
  const store = port ? storeForPort(port) : null;
  const held = useSyncExternalStore(store ? store.subscribe : emptySubscribe, store ? store.getSnapshot : emptySnapshot, emptySnapshot);
  return <Ctx.Provider value={{ port, entries: held?.entries ?? null, refused: held?.refused ?? null, feed: held?.feed ?? null }}>{children}</Ctx.Provider>;
}

/** The same providers context with another machine's provider list for one subtree (a page scoped to another
 * machine): its model pickers offer that machine's providers. */
export function ScopedProviderEntries({ entries, children }: { readonly entries: ServerProviderEntry[] | null; readonly children: ReactNode }) {
  const outer = useContext(Ctx);
  return <Ctx.Provider value={{ ...outer, entries, refused: null }}>{children}</Ctx.Provider>;
}

/** The providers feed state (null before the port attaches): whether the current subscription has sent a list. */
export const useProviderFeed = () => useContext(Ctx).feed;

/** Why the host refused the providers subscription (no providers module), or null. */
export const useProvidersRefused = () => useContext(Ctx).refused;

/** The host's provider entries (null until the first providers frame). */
export const useProviderEntries = () => useContext(Ctx).entries;
/** The port to this machine's provider list (null when not connected); one per page, so it can key a subscription. */
export const useProviderPort = () => useContext(Ctx).port;

/** True when the host advertises cross-provider context handoff (`providers.providerHandoff === true`). */
export const useProviderHandoff = () => useContext(Ctx).feed?.providerHandoff === true;

/** A provider command by v1 method name (hostProviderPort.toCommand); rejects with the host's sentence. */
export function useProviderCall() {
  const { port } = useContext(Ctx);
  return async <T = unknown>(method: ProviderPortMethod, payload: unknown): Promise<T> => {
    if (!port) throw new Error(webT("providers.notConnected"));
    return (await port.call(method, payload)) as T;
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

