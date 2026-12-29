// Check for newly installed CLIs once per machine at a time so one machine never delays another or shares its status.
import { useSyncExternalStore } from "react";
import { useProviderPort } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";

/** The least time between two automatic checks: focus and visibility changes come in bursts. */
export const RECHECK_MIN_GAP_MS = 15_000;

interface RecheckState { readonly checking: boolean; readonly error: string | null }

const IDLE: RecheckState = { checking: false, error: null };

class Rechecks {
  state: RecheckState = IDLE;
  private running: Promise<void> | null = null;
  private lastStarted = Number.NEGATIVE_INFINITY;
  private readonly listeners = new Set<() => void>();
  private readonly port: HostProviderPort;

  constructor(port: HostProviderPort) {
    this.port = port;
  }

  private set(next: RecheckState) {
    this.state = next;
    for (const listener of this.listeners) listener();
  }

  readonly snapshot = () => this.state;

  readonly listen = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /** Listens, and watches the window: subscribing checks once, and so does every return to it while subscribed. */
  readonly watch = (listener: () => void) => {
    const auto = () => {
      void this.run("auto");
    };
    const onVisible = () => {
      if (document.visibilityState !== "hidden") auto();
    };
    const unlisten = this.listen(listener);
    window.addEventListener("focus", auto);
    document.addEventListener("visibilitychange", onVisible);
    auto();
    return () => {
      unlisten();
      window.removeEventListener("focus", auto);
      document.removeEventListener("visibilitychange", onVisible);
    };
  };

  /** Show manual failures and retry silent automatic failures on the next check. */
  run(mode: "auto" | "manual"): Promise<void> | null {
    if (this.running) return null;
    const now = Date.now();
    if (mode === "auto" && now - this.lastStarted < RECHECK_MIN_GAP_MS) return null;
    this.lastStarted = now;
    this.set({ checking: true, error: null });
    const run = this.port.call("server.refreshProviders", {}).then(
      () => this.set(IDLE),
      (e: unknown) => this.set({ checking: false, error: mode === "manual" ? (e instanceof Error ? e.message : String(e)) : null }),
    ).finally(() => {
      if (this.running === run) this.running = null;
    });
    this.running = run;
    return run;
  }
}

const byPort = new WeakMap<HostProviderPort, Rechecks>();
function rechecksOf(port: HostProviderPort): Rechecks {
  let rechecks = byPort.get(port);
  if (!rechecks) {
    rechecks = new Rechecks(port);
    byPort.set(port, rechecks);
  }
  return rechecks;
}

const NONE = { listen: () => () => {}, snapshot: () => IDLE };

/** This machine's checks: again when the catalog opens and when the window comes back while `missing` (a built-in
 * CLI is not installed), and `check` on request. */
export function useCatalogRecheck(missing: boolean): RecheckState & { check: () => void } {
  const port = useProviderPort();
  const rechecks = port ? rechecksOf(port) : null;
  const source = rechecks ?? NONE;
  const current = useSyncExternalStore(missing && rechecks ? rechecks.watch : source.listen, source.snapshot, source.snapshot);
  // The catalog is only shown with a provider list, so a port is there whenever Check is.
  return { ...current, check: () => void rechecks?.run("manual") };
}
