// One store per key (a thread, a folder) of an owner (a host client), for lists too large to keep for everything a person
// opened today. A store in use stays. Of the idle ones only the last few used stay, so going back to a thread shows its
// list at once; an older one is let go and read again when it is needed.

/** Idle stores kept per owner: as many as the threads that keep their lines (CLOSED_THREADS_KEPT). */
export const MAX_IDLE_STORES = 5;

export interface KeyedStore {
  /** Nobody subscribes and nothing is loading. */
  isIdle(): boolean;
  /** Lets go of what the store listens to. The store works again when somebody subscribes. */
  release(): void;
}

export interface KeyedStores<Owner extends object, Store extends KeyedStore> {
  /** The store of a key, made on first use and marked as used last. */
  readonly get: (owner: Owner, key: string) => Store;
  readonly peek: (owner: Owner, key: string) => Store | undefined;
  readonly clear: () => void;
}

/**
 * `create` gets a callback the store calls when its first subscriber arrives: React subscribes after the render that asked for
 * the store, and other keys may have pushed the idle store out in between.
 */
export function createKeyedStores<Owner extends object, Store extends KeyedStore>(
  create: (owner: Owner, key: string, onUsed: () => void) => Store,
  maxIdle: number = MAX_IDLE_STORES,
): KeyedStores<Owner, Store> {
  let byOwner = new WeakMap<Owner, Map<string, Store>>();

  /** Drops the idle stores used longest ago; a Map keeps insertion order, and every use moves its key to the end. */
  const trim = (stores: Map<string, Store>): void => {
    let idle = 0;
    for (const store of stores.values()) if (store.isIdle()) idle += 1;
    for (const [key, store] of stores) {
      if (idle <= maxIdle) return;
      if (!store.isIdle()) continue;
      stores.delete(key);
      store.release();
      idle -= 1;
    }
  };

  return {
    get(owner, key) {
      let stores = byOwner.get(owner);
      if (stores === undefined) {
        stores = new Map();
        byOwner.set(owner, stores);
      }
      const held = stores.get(key);
      if (held !== undefined) {
        stores.delete(key);
        stores.set(key, held);
        return held;
      }
      const into = stores;
      const store: Store = create(owner, key, () => {
        if (!into.has(key)) into.set(key, store);
      });
      stores.set(key, store);
      trim(stores);
      return store;
    },
    peek: (owner, key) => byOwner.get(owner)?.get(key),
    clear() {
      byOwner = new WeakMap();
    },
  };
}
