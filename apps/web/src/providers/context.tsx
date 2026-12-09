// The host's provider list and the provider port for the GOAT 2 provider screens. One port per host client
// (hostProviderPort.ts); App creates it, installs it for the v1 seam and provides it here.
import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import type { HostProviderPort, PortProviderState } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";
import type { ProviderPortMethod } from "./providerPortTypes.ts";
import { webT } from "../i18n/index.ts";

interface ProvidersValue { port: HostProviderPort | null; entries: ServerProviderEntry[] | null; refused: string | null; feed: PortProviderState | null }
const Ctx = createContext<ProvidersValue>({ port: null, entries: null, refused: null, feed: null });

export function ProvidersProvider({ port, children }: { port: HostProviderPort | null; children: ReactNode }) {
  // Values are kept with the port they came from, so a replaced port never shows the previous port's list or usage,
  // not even for the render before the effect below resubscribes.
  type Held = { port: HostProviderPort; entries: ServerProviderEntry[] | null; refused: string | null; feed: PortProviderState | null };
  const [held, setHeld] = useState<Held | null>(null);
  useEffect(() => {
    if (!port) return;
    const update = (patch: Partial<Omit<Held, "port">>) => setHeld((h) => ({ ...(h?.port === port ? h : { port, entries: null, refused: null, feed: null }), ...patch }));
    const stopList = port.subscribe((list) => update({ refused: null, entries: list as ServerProviderEntry[] }));
    const stopRefused = port.onRefused((refused) => update({ refused }));
    const stopFeed = port.watchState((feed) => update({ feed }));
    return () => { stopList(); stopRefused(); stopFeed(); };
  }, [port]);
  const current = held && held.port === port ? held : null;
  return <Ctx.Provider value={{ port, entries: current?.entries ?? null, refused: current?.refused ?? null, feed: current?.feed ?? null }}>{children}</Ctx.Provider>;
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

/** True when the host advertises cross-provider context handoff (`providers.providerHandoff === true`). */
export const useProviderHandoff = () => useContext(Ctx).feed?.providerHandoff === true;

/** A provider command by v1 method name (hostProviderPort.toCommand); rejects with the host's sentence. */
export function useProviderCall() {
  const { port } = useContext(Ctx);
  return useCallback(async <T = unknown>(method: ProviderPortMethod, payload: unknown): Promise<T> => {
    if (!port) throw new Error(webT("providers.notConnected"));
    return (await port.call(method, payload)) as T;
  }, [port]);
}

/** Runs actions one at a time per key and keeps the last failure as a sentence for the screen. */
export function useAction() {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** Runs the action; resolves true when it went through, false when it failed (the sentence is in error). */
  const run = useCallback(async (key: string, f: () => Promise<unknown>): Promise<boolean> => {
    setBusy(key); setError(null);
    return await (async () => {
      try { await f(); return true; } catch (e) { setError(e instanceof Error ? e.message : String(e)); return false; }
    })().finally(() => setBusy(null));
  }, []);
  return { busy, error, setError, run };
}

