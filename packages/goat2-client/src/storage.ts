// JSON values kept in a platform StoragePort (Web: localStorage). Storage is best effort: a missing or unreadable
// store, a value that is not JSON, or a write the store refuses never throws into the caller.
import type { StoragePort } from "./ports.ts";

/**
 * The JSON value stored under `key`, parsed as is (any valid JSON, null included; the caller checks its shape), or
 * `fallback()` when the key is missing or anything throws: looking up the store (`storage` is called each time, so a
 * platform whose store is missing or blocked throws here), reading, or parsing.
 */
export function loadStoredJson<T>(storage: () => StoragePort, key: string, fallback: () => T): T {
  try {
    const raw = storage().getItem(key);
    return raw === null ? fallback() : (JSON.parse(raw) as T);
  } catch {
    return fallback();
  }
}

/**
 * Stores `value` as JSON under `key`. Returns false, and leaves the store as it was, when looking up the store,
 * serializing (a cycle, a BigInt) or writing (quota, blocked storage) throws.
 */
export function saveStoredJson(storage: () => StoragePort, key: string, value: unknown): boolean {
  try {
    storage().setItem(key, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}
