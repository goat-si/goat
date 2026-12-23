// SB-09: this machine's memory pressure for the browser warm set (browserWarmSet.ts browserWarmLimits). The desktop
// app's guests run on the machine of its local host, so two readings matter and the worse one counts: the local
// host_status feed (the machine) and the desktop app's own low-memory watchdog (the app's processes,
// apps/desktop/src/runtime/lowMemoryWatchdog.ts). Fewer warm guests free their renderers and GPU surfaces.
import { localMemoryTone, watchdogMemoryTone, worstMemoryTone, type BrowserMemoryTone } from "./browserWarmSet";

type HostStatusWatcher = {
  readonly watchHostStatus?: (cb: (status: Parameters<typeof localMemoryTone>[0]) => void) => () => void;
};

interface MemoryToneStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => BrowserMemoryTone;
}

/** Follows the desktop watchdog's published level; does nothing outside the desktop app. */
function watchDesktopWatchdog(onTone: (tone: BrowserMemoryTone) => void): () => void {
  const rpc = typeof window === "undefined" ? undefined : window.goat2Desktop?.rpc;
  if (typeof rpc?.subscribe !== "function") return () => undefined;
  let waiting = true;
  const take = (payload: unknown): void => {
    const tone = watchdogMemoryTone(payload);
    if (tone === undefined) return;
    waiting = false;
    onTone(tone);
  };
  const stop = rpc.subscribe("memory:watchdog", take);
  // Events carry changes only: a page that loads under pressure asks once. An event that came first is newer.
  void rpc.call("memory.watchdogStatus").then((status) => {
    if (waiting) take(status);
  }, () => undefined);
  return () => {
    waiting = false;
    stop();
  };
}

function createToneStore(client: HostStatusWatcher | null): MemoryToneStore {
  const listeners = new Set<() => void>();
  let host: BrowserMemoryTone = null;
  let watchdog: BrowserMemoryTone = null;
  let stops: ReadonlyArray<() => void> = [];
  const update = (next: { readonly host?: BrowserMemoryTone; readonly watchdog?: BrowserMemoryTone }): void => {
    const before = worstMemoryTone(host, watchdog);
    if (next.host !== undefined) host = next.host;
    if (next.watchdog !== undefined) watchdog = next.watchdog;
    if (worstMemoryTone(host, watchdog) === before) return;
    for (const notify of [...listeners]) notify();
  };
  return {
    subscribe: (notify) => {
      listeners.add(notify);
      if (listeners.size === 1) {
        stops = [
          client?.watchHostStatus?.((status) => update({ host: localMemoryTone(status) })) ?? (() => undefined),
          watchDesktopWatchdog((tone) => update({ watchdog: tone })),
        ];
      }
      return () => {
        if (!listeners.delete(notify) || listeners.size > 0) return;
        for (const stop of stops) stop();
        stops = [];
      };
    },
    getSnapshot: () => worstMemoryTone(host, watchdog),
  };
}

const stores = new WeakMap<object, MemoryToneStore>();
const WITHOUT_CLIENT = createToneStore(null);

/** One store per host client: the tone changes (and notifies) only when the memory level does. */
export function browserMemoryToneStore(client: HostStatusWatcher | null): MemoryToneStore {
  if (!client) return WITHOUT_CLIENT;
  let store = stores.get(client);
  if (!store) {
    store = createToneStore(client);
    stores.set(client, store);
  }
  return store;
}
