// SB-09: this machine's memory pressure for the browser warm set (browserWarmSet.ts browserWarmLimits). The desktop
// app's guests run on the machine of its local host, so the local host_status feed is the reading that matters.
import { localMemoryTone, type BrowserMemoryTone } from "./browserWarmSet";

type HostStatusWatcher = {
  readonly watchHostStatus?: (cb: (status: Parameters<typeof localMemoryTone>[0]) => void) => () => void;
};

interface MemoryToneStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => BrowserMemoryTone;
}

const stores = new WeakMap<object, MemoryToneStore>();
const NONE: MemoryToneStore = { subscribe: () => () => undefined, getSnapshot: () => null };

/** One store per host client: the tone changes (and notifies) only when the memory level does. */
export function browserMemoryToneStore(client: HostStatusWatcher | null): MemoryToneStore {
  const watch = client?.watchHostStatus;
  if (!client || typeof watch !== "function") return NONE;
  let store = stores.get(client);
  if (!store) {
    let tone: BrowserMemoryTone = null;
    store = {
      subscribe: (notify) => watch.call(client, (status) => {
        const next = localMemoryTone(status);
        if (next === tone) return;
        tone = next;
        notify();
      }),
      getSnapshot: () => tone,
    };
    stores.set(client, store);
  }
  return store;
}
