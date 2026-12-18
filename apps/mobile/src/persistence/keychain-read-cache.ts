import type { AsyncKeyValueStore } from "./simulator-keychain-fallback";

export interface KeychainReadCacheStore extends AsyncKeyValueStore {
  readonly invalidate: (key: string) => void;
  readonly clear: () => void;
}

/**
 * Process-scoped in-memory read cache and in-flight read coalescer for Keychain/Keystore IPC.
 *
 * Guarantees:
 * - Concurrent reads for the same key share one underlying Keychain IPC call.
 * - Resolved hits and null misses are cached in memory until invalidated.
 * - Writes, deletes, explicit invalidations, and clear() (e.g. sign-out) bump generations
 *   before awaiting I/O so racing stale reads never poison the cache.
 * - Failed reads and failed writes are never cached.
 */
export function createKeychainReadCache(store: AsyncKeyValueStore): KeychainReadCacheStore {
  const values = new Map<string, string | null>();
  const inflight = new Map<string, Promise<string | null>>();
  const keyVersions = new Map<string, number>();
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

  return {
    getItem(key: string): Promise<string | null> {
      if (values.has(key)) {
        return Promise.resolve(values.get(key) ?? null);
      }
      const existing = inflight.get(key);
      if (existing !== undefined) {
        return existing;
      }
      const startEpoch = globalEpoch;
      const startVersion = versionOf(key);
      const pending = store.getItem(key).then(
        (result) => {
          if (inflight.get(key) === pending) inflight.delete(key);
          if (globalEpoch === startEpoch && versionOf(key) === startVersion) {
            values.set(key, result);
          }
          return result;
        },
        (error) => {
          if (inflight.get(key) === pending) inflight.delete(key);
          throw error;
        },
      );
      inflight.set(key, pending);
      return pending;
    },

    async setItem(key: string, value: string): Promise<void> {
      const startEpoch = globalEpoch;
      const writeVersion = bumpKey(key);
      await store.setItem(key, value);
      if (globalEpoch === startEpoch && versionOf(key) === writeVersion) {
        values.set(key, value);
      }
    },

    async removeItem(key: string): Promise<void> {
      const startEpoch = globalEpoch;
      const deleteVersion = bumpKey(key);
      await store.removeItem(key);
      if (globalEpoch === startEpoch && versionOf(key) === deleteVersion) {
        values.set(key, null);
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
