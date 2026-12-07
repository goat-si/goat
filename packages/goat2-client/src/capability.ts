// Host capability state the clients gate surfaces on. Pure: no React, Effect or DOM; each client reads it through its
// own hook (useSyncExternalStore on web and phone).

/**
 * A value per environment owned by the connection that set it, so an old connection's late events or finalizer never
 * change what a newer connection set (the phone's git pull, git text generation and remote panel flags).
 */
export interface OwnedFlags<V> {
  /** The current value; undefined for an environment no connection claimed. */
  readonly read: (environmentId: string) => V | undefined;
  /** Sets the value and makes `owner` its owner, whoever owned it before. */
  readonly claim: (environmentId: string, owner: object, value: V) => void;
  /** Sets the value only while `owner` owns it; notifies even when the value is unchanged. */
  readonly update: (environmentId: string, owner: object, value: V) => void;
  /** Only while `owner` owns it: forgets the value, or keeps `release.keep` under an owner no connection holds. */
  readonly release: (environmentId: string, owner: object) => void;
  /** Listeners run synchronously in subscription order; one function subscribed twice runs once. */
  readonly subscribe: (listener: () => void) => () => void;
}

export interface OwnedFlagsOptions<V> {
  /** `always`: every claim notifies; `changed`: a claim notifies only when the value differs (unset counts as different). */
  readonly notifyClaim: "always" | "changed";
  /** `delete` (default) or a value a released environment keeps, which no later `update` can change. */
  readonly release?: "delete" | { readonly keep: V };
}

export function createOwnedFlags<V>(options: OwnedFlagsOptions<V>): OwnedFlags<V> {
  const states = new Map<string, { readonly owner: object; readonly value: V }>();
  const listeners = new Set<() => void>();
  const released: object = Object.freeze({});
  const notify = () => { for (const listener of listeners) listener(); };
  return {
    read: (environmentId) => states.get(environmentId)?.value,
    claim: (environmentId, owner, value) => {
      const previous = states.get(environmentId);
      states.set(environmentId, { owner, value });
      if (options.notifyClaim === "always" || previous?.value !== value) notify();
    },
    update: (environmentId, owner, value) => {
      if (states.get(environmentId)?.owner !== owner) return;
      states.set(environmentId, { owner, value });
      notify();
    },
    release: (environmentId, owner) => {
      if (states.get(environmentId)?.owner !== owner) return;
      const release = options.release ?? "delete";
      if (release === "delete") states.delete(environmentId);
      else states.set(environmentId, { owner: released, value: release.keep });
      notify();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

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
