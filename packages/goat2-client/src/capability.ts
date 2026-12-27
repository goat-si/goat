// Host capability state the clients gate surfaces on. Pure: no React, Effect or DOM; each client reads it through its
// own hook (useSyncExternalStore on web and phone).

/**
 * One upstream watch per client object and key while anyone listens (the web's host_status capability hooks). The first
 * listener starts the watch (it may emit synchronously); an emission equal to the held value is dropped; the last
 * listener leaving stops the watch and then forgets the value, so a read gives null until the next watch emits.
 */
export interface ClientWatch<K, V> {
  readonly subscribe: (
    client: object,
    key: K,
    start: (emit: (value: V) => void) => () => void,
    onChange: () => void,
  ) => () => void;
  /** The held value; null before the watch emits or while nobody listens. */
  readonly read: (client: object, key: K) => V | null;
}

interface WatchEntry<V> {
  value: V | null;
  readonly listeners: Set<() => void>;
  stop: (() => void) | null;
}

export function createClientWatch<K, V>(): ClientWatch<K, V> {
  const entries = new WeakMap<object, Map<K, WatchEntry<V>>>();
  const entryFor = (client: object, key: K): WatchEntry<V> => {
    let byKey = entries.get(client);
    if (!byKey) {
      byKey = new Map();
      entries.set(client, byKey);
    }
    let entry = byKey.get(key);
    if (!entry) {
      entry = { value: null, listeners: new Set(), stop: null };
      byKey.set(key, entry);
    }
    return entry;
  };
  return {
    subscribe: (client, key, start, onChange) => {
      const entry = entryFor(client, key);
      entry.listeners.add(onChange);
      if (!entry.stop) {
        entry.stop = start((value) => {
          if (entry.value === value) return;
          entry.value = value;
          for (const listener of entry.listeners) listener();
        });
      }
      return () => {
        entry.listeners.delete(onChange);
        if (entry.listeners.size === 0 && entry.stop) {
          entry.stop();
          entry.stop = null;
          entry.value = null;
        }
      };
    },
    read: (client, key) => entries.get(client)?.get(key)?.value ?? null,
  };
}
