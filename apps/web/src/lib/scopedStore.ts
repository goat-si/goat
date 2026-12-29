// Shared keyed external store lifecycle for React `useSyncExternalStore` consumers.
// Keeps stable `subscribe`/`getSnapshot` references per scope key (including across React
// `<StrictMode>` mount -> cleanup -> remount cycles), aborts in-flight requests when the last
// listener leaves, and prunes inactive cache entries above a bounded ceiling.

export interface ScopedStoreEntry<Snapshot, Meta = undefined> {
  readonly meta: Meta;
  snapshot: Snapshot;
  readonly listeners: Set<() => void>;
  controller: AbortController | null;
  generation: number;
}

export interface ScopedStore<Snapshot, Meta = undefined> {
  readonly entries: Map<string, ScopedStoreEntry<Snapshot, Meta>>;
  readonly getOrCreateEntry: [Meta] extends [undefined]
    ? (key: string, meta?: Meta) => ScopedStoreEntry<Snapshot, Meta>
    : (key: string, meta: Meta) => ScopedStoreEntry<Snapshot, Meta>;
  readonly emit: (entry: ScopedStoreEntry<Snapshot, Meta>, next: Snapshot) => void;
  readonly getStableSubscribe: (
    key: string,
    meta: Meta,
    onSubscribe: (entry: ScopedStoreEntry<Snapshot, Meta>) => void | (() => void),
  ) => (listener: () => void) => () => void;
  readonly getStableSnapshot: (key: string) => () => Snapshot;
  readonly noopSubscribe: () => () => void;
  readonly noopSnapshot: () => Snapshot;
}

export interface ScopedStoreOptions<Snapshot> {
  readonly initialSnapshot: Snapshot;
  readonly maxCachedKeys?: number;
}

const DEFAULT_MAX_CACHED_KEYS = 64;

function pruneInactiveKeys<T>(cache: Map<string, T>, active: ReadonlyMap<string, unknown>, limit: number): void {
  if (cache.size < limit) return;
  for (const cachedKey of cache.keys()) {
    if (!active.has(cachedKey)) cache.delete(cachedKey);
  }
}

export function createScopedStore<Snapshot, Meta = undefined>(
  options: ScopedStoreOptions<Snapshot>,
): ScopedStore<Snapshot, Meta> {
  const { initialSnapshot, maxCachedKeys = DEFAULT_MAX_CACHED_KEYS } = options;
  const entries = new Map<string, ScopedStoreEntry<Snapshot, Meta>>();
  const subscribeCache = new Map<string, (listener: () => void) => () => void>();
  const snapshotCache = new Map<string, () => Snapshot>();

  const noopSubscribe = () => () => undefined;
  const noopSnapshot = () => initialSnapshot;

  const getOrCreateEntry = ((key: string, meta?: Meta): ScopedStoreEntry<Snapshot, Meta> => {
    let entry = entries.get(key);
    if (!entry) {
      entry = {
        meta: meta as Meta,
        snapshot: initialSnapshot,
        listeners: new Set(),
        controller: null,
        generation: 0,
      };
      entries.set(key, entry);
    }
    return entry;
  }) as ScopedStore<Snapshot, Meta>["getOrCreateEntry"];

  const emit = (entry: ScopedStoreEntry<Snapshot, Meta>, next: Snapshot): void => {
    entry.snapshot = next;
    for (const listener of [...entry.listeners]) {
      listener();
    }
  };

  const getStableSubscribe = (
    key: string,
    meta: Meta,
    onSubscribe: (entry: ScopedStoreEntry<Snapshot, Meta>) => void | (() => void),
  ): ((listener: () => void) => () => void) => {
    let fn = subscribeCache.get(key);
    if (!fn) {
      pruneInactiveKeys(subscribeCache, entries, maxCachedKeys);
      const subscribe = (listener: () => void) => {
        // Re-pin so React <StrictMode> mount -> cleanup -> remount keeps the exact same subscribe ref.
        subscribeCache.set(key, subscribe);
        const entry = (getOrCreateEntry as (k: string, m: Meta) => ScopedStoreEntry<Snapshot, Meta>)(key, meta);
        entry.listeners.add(listener);
        const stopHook = onSubscribe(entry);
        return () => {
          stopHook?.();
          entry.listeners.delete(listener);
          if (entry.listeners.size === 0) {
            entry.controller?.abort();
            entry.controller = null;
            if (entries.get(key) === entry) {
              entries.delete(key);
            }
            if (subscribeCache.get(key) === subscribe) {
              subscribeCache.delete(key);
            }
          }
        };
      };
      fn = subscribe;
      subscribeCache.set(key, fn);
    }
    return fn;
  };

  const getStableSnapshot = (key: string): (() => Snapshot) => {
    let fn = snapshotCache.get(key);
    if (!fn) {
      pruneInactiveKeys(snapshotCache, entries, maxCachedKeys);
      fn = () => entries.get(key)?.snapshot ?? initialSnapshot;
      snapshotCache.set(key, fn);
    }
    return fn;
  };

  return {
    entries,
    getOrCreateEntry,
    emit,
    getStableSubscribe,
    getStableSnapshot,
    noopSubscribe,
    noopSnapshot,
  };
}
