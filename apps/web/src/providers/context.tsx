// The host's provider list and the provider port for the GOAT 2 provider screens. One port per host client
// (hostProviderPort.ts); App creates it, installs it for the v1 seam and provides it here.
import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";
import type { ProviderPortMethod } from "@v1/surfaces";

interface ProvidersValue { port: HostProviderPort | null; entries: ServerProviderEntry[] | null; refused: string | null }
const Ctx = createContext<ProvidersValue>({ port: null, entries: null, refused: null });

export function ProvidersProvider({ port, children }: { port: HostProviderPort | null; children: ReactNode }) {
  const [entries, setEntries] = useState<ServerProviderEntry[] | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  useEffect(() => {
    setEntries(null);
    setRefused(null);
    if (!port) return;
    const stopList = port.subscribe((list) => { setRefused(null); setEntries(list as ServerProviderEntry[]); });
    const stopRefused = port.onRefused(setRefused);
    return () => { stopList(); stopRefused(); };
  }, [port]);
  return <Ctx.Provider value={{ port, entries, refused }}>{children}</Ctx.Provider>;
}

/** Why the host refused the providers subscription (no providers module), or null. */
export const useProvidersRefused = () => useContext(Ctx).refused;

/** The host's provider entries (null until the first providers frame). */
export const useProviderEntries = () => useContext(Ctx).entries;

/** A provider command by v1 method name (hostProviderPort.toCommand); rejects with the host's sentence. */
export function useProviderCall() {
  const { port } = useContext(Ctx);
  return useCallback(async <T = unknown>(method: ProviderPortMethod, payload: unknown): Promise<T> => {
    if (!port) throw new Error("Not connected to the host.");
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
    try { await f(); return true; } catch (e) { setError(e instanceof Error ? e.message : String(e)); return false; } finally { setBusy(null); }
  }, []);
  return { busy, error, setError, run };
}

