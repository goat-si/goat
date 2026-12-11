// Add provider: checking the machine again for provider CLIs a person installed outside GOAT (in a terminal), so a
// newly installed CLI turns its row into Add without a restart. One check runs at a time for every catalog on the page,
// and the automatic ones (the catalog opens, the window comes back) start at most once per RECHECK_MIN_GAP_MS.
import { useSyncExternalStore } from "react";
import { useProviderPort } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { webT } from "../i18n/index.ts";

/** The least time between two automatic checks: focus and visibility changes come in bursts. */
export const RECHECK_MIN_GAP_MS = 15_000;

interface RecheckState { readonly checking: boolean; readonly error: string | null }

let state: RecheckState = { checking: false, error: null };
let running: Promise<void> | null = null;
let lastStarted = Number.NEGATIVE_INFINITY;
const listeners = new Set<() => void>();

function set(next: RecheckState) {
  state = next;
  for (const listener of listeners) listener();
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

/**
 * Run `check` unless one is running; an automatic one also waits for the gap since the last start. A manual check that
 * fails shows why; an automatic one that fails stays quiet (the person did not ask for it), and the next one retries.
 */
export function recheckProviders(check: () => Promise<unknown>, mode: "auto" | "manual"): Promise<void> | null {
  if (running) return null;
  const now = Date.now();
  if (mode === "auto" && now - lastStarted < RECHECK_MIN_GAP_MS) return null;
  lastStarted = now;
  set({ checking: true, error: null });
  const run = check().then(
    () => set({ checking: false, error: null }),
    (e: unknown) => set({ checking: false, error: mode === "manual" ? (e instanceof Error ? e.message : String(e)) : null }),
  ).finally(() => {
    if (running === run) running = null;
  });
  running = run;
  return run;
}

const refreshOf = (port: HostProviderPort | null) => () =>
  port ? port.call("server.refreshProviders", {}) : Promise.reject(new Error(webT("providers.notConnected")));

/**
 * A subscription that also watches the window for `port`: subscribing checks once, and so does every return to the
 * window (focus, or the page shown again) while subscribed. One per port, so React keeps it across renders.
 */
const watchers = new WeakMap<HostProviderPort, (listener: () => void) => () => void>();
function watcherFor(port: HostProviderPort): (listener: () => void) => () => void {
  let watcher = watchers.get(port);
  if (!watcher) {
    watcher = (listener) => {
      const auto = () => {
        void recheckProviders(refreshOf(port), "auto");
      };
      const onVisible = () => {
        if (document.visibilityState !== "hidden") auto();
      };
      const unsubscribe = subscribe(listener);
      window.addEventListener("focus", auto);
      document.addEventListener("visibilitychange", onVisible);
      auto();
      return () => {
        unsubscribe();
        window.removeEventListener("focus", auto);
        document.removeEventListener("visibilitychange", onVisible);
      };
    };
    watchers.set(port, watcher);
  }
  return watcher;
}

/** Checks again when the catalog opens and when the window comes back while `missing` (a built-in CLI is not installed). */
export function useCatalogRecheck(missing: boolean): RecheckState & { check: () => void } {
  const port = useProviderPort();
  const current = useSyncExternalStore(missing && port ? watcherFor(port) : subscribe, () => state, () => state);
  return { ...current, check: () => void recheckProviders(refreshOf(port), "manual") };
}
