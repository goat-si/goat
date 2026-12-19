import type { AsyncKeyValueStore } from "./simulator-keychain-fallback";

export interface KeychainReadCacheStore extends AsyncKeyValueStore {
  readonly invalidate: (key: string) => void;
  readonly clear: () => void;
}

export interface KeychainReadCacheOptions {
  /**
   * Controls whether a key's resolved value may be retained in memory after its in-flight read
   * settles. Keys returning `false` still coalesce concurrent in-flight reads but are never
   * retained in memory across subsequent reads (e.g. raw credentials across iOS re-lock).
   */
  readonly shouldCacheValue?: (key: string) => boolean;
}

/**
 * Process-scoped in-memory read cache and in-flight read coalescer for Keychain/Keystore IPC.
 *
 * Guarantees:
 * - Concurrent reads for the same key share one underlying Keychain IPC call.
 * - Resolved hits and null misses are retained only for keys permitted by `shouldCacheValue`.
 * - Writes, deletes, explicit invalidations, and clear() (e.g. sign-out) fence concurrent and
 *   in-flight reads so stale values never poison the cache.
 * - Failed reads and failed writes are never cached.
 */
export function createKeychainReadCache(
  store: AsyncKeyValueStore,
  options?: KeychainReadCacheOptions,
): KeychainReadCacheStore {
  const shouldCacheValue = options?.shouldCacheValue ?? (() => true);
  const values = new Map<string, string | null>();
  const inflight = new Map<string, Promise<string | null>>();
  const keyVersions = new Map<string, number>();
  const pendingMutations = new Map<string, number>();
  let globalEpoch = 0;
  let nextVersion = 0;

  const bumpKey = (key: string): number => {
    nextVersion += 1;
    keyVersions.set(key, nextVersion);
    values.delete(key);
    inflight.delete(key);
    return nextVersion;
  };

  const versionOf = (key: string): number => keyVersions.get(key) ?? 0;
  const mutating = (key: string): boolean => (pendingMutations.get(key) ?? 0) > 0;

  const beginMutation = (key: string): number => {
    pendingMutations.set(key, (pendingMutations.get(key) ?? 0) + 1);
    return bumpKey(key);
  };

  const endMutation = (key: string): void => {
    const remaining = (pendingMutations.get(key) ?? 0) - 1;
    if (remaining <= 0) pendingMutations.delete(key);
    else pendingMutations.set(key, remaining);
  };

  return {
    getItem(key: string): Promise<string | null> {
      const retainValue = shouldCacheValue(key);
      if (retainValue && !mutating(key) && values.has(key)) {
        return Promise.resolve(values.get(key) ?? null);
      }
      if (!mutating(key)) {
        const existing = inflight.get(key);
        if (existing !== undefined) {
          return existing;
        }
      }
      const startEpoch = globalEpoch;
      const startVersion = versionOf(key);
      const startedDuringMutation = mutating(key);
      const pending = store.getItem(key).then(
        (result) => {
          if (inflight.get(key) === pending) inflight.delete(key);
          if (
            retainValue &&
            !startedDuringMutation &&
            !mutating(key) &&
            globalEpoch === startEpoch &&
            versionOf(key) === startVersion
          ) {
            values.set(key, result);
          }
          return result;
        },
        (error) => {
          if (inflight.get(key) === pending) inflight.delete(key);
          throw error;
        },
      );
      if (!startedDuringMutation) {
        inflight.set(key, pending);
      }
      return pending;
    },

    async setItem(key: string, value: string): Promise<void> {
      const startEpoch = globalEpoch;
      const writeVersion = beginMutation(key);
      try {
        await store.setItem(key, value);
      } finally {
        endMutation(key);
      }
      if (globalEpoch === startEpoch && versionOf(key) === writeVersion && !mutating(key)) {
        // Advance version after commit so any read started during the mutation cannot populate stale data.
        nextVersion += 1;
        keyVersions.set(key, nextVersion);
        if (shouldCacheValue(key)) {
          values.set(key, value);
        }
      }
    },

    async removeItem(key: string): Promise<void> {
      const startEpoch = globalEpoch;
      const deleteVersion = beginMutation(key);
      try {
        await store.removeItem(key);
      } finally {
        endMutation(key);
      }
      if (globalEpoch === startEpoch && versionOf(key) === deleteVersion && !mutating(key)) {
        nextVersion += 1;
        keyVersions.set(key, nextVersion);
        if (shouldCacheValue(key)) {
          values.set(key, null);
        }
      }
    },

    invalidate(key: string): void {
      bumpKey(key);
    },

    clear(): void {
      globalEpoch += 1;
      values.clear();
      inflight.clear();
      keyVersions.clear();
    },
  };
}
