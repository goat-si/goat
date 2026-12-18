// The app's only import of expo-secure-store (secureStoreImporters.test.ts keeps it that way).
import { migratingStorage } from "@goat2/client-runtime/storage-migration";
import * as SecureStore from "expo-secure-store";
import { withSimulatorKeychainFallback } from "./simulator-keychain-fallback";

const secureStoreChanges = new Set<(key: string | null) => void>();

/** Observe secureStore writes/deletes (key) or full invalidations (null, e.g. sign-out). */
export function subscribeSecureStoreChange(listener: (key: string | null) => void): () => void {
  secureStoreChanges.add(listener);
  return () => {
    secureStoreChanges.delete(listener);
  };
}

function notifySecureStoreChange(key: string | null): void {
  for (const listener of secureStoreChanges) listener(key);
}

/** Drops all in-memory Keychain read caches (call on sign-out or account reset). */
export function invalidateSecureStoreReadCache(): void {
  notifySecureStoreChange(null);
}

const rawMigratingSecureStore = migratingStorage(
  withSimulatorKeychainFallback({
    getItem: (key: string) => SecureStore.getItemAsync(key),
    setItem: (key: string, value: string) => SecureStore.setItemAsync(key, value),
    removeItem: (key: string) => SecureStore.deleteItemAsync(key),
  }),
);

/** App state and preferences: legacy keys are adopted on read, and an unsigned iOS Simulator falls back to memory. */
export const secureStore = {
  getItem: (key: string): Promise<string | null> => rawMigratingSecureStore.getItem(key),
  async setItem(key: string, value: string): Promise<void> {
    notifySecureStoreChange(key);
    try {
      await rawMigratingSecureStore.setItem(key, value);
    } finally {
      notifySecureStoreChange(key);
    }
  },
  async removeItem(key: string): Promise<void> {
    notifySecureStoreChange(key);
    try {
      await rawMigratingSecureStore.removeItem(key);
    } finally {
      notifySecureStoreChange(key);
    }
  },
};

export type SecretStoreOptions = SecureStore.SecureStoreOptions;

/**
 * The platform keychain (iOS Keychain, Android Keystore) exactly as expo-secure-store gives it: no legacy key adoption
 * and no simulator fallback. Pen phone keys and records written with keychain options use it. Every call forwards its
 * arguments unchanged and reads expo-secure-store when it runs.
 */
export interface SecretStore {
  getItemAsync(key: string, options?: SecretStoreOptions): Promise<string | null>;
  setItemAsync(key: string, value: string, options?: SecretStoreOptions): Promise<void>;
  deleteItemAsync(key: string, options?: SecretStoreOptions): Promise<void>;
  /** Writes synchronously on the JS thread. */
  setItem(key: string, value: string, options?: SecretStoreOptions): void;
}

// Consumers of a particular key can drop derived state when that item is replaced.
// The observer receives neither key names nor values.
const changes = new Map<string, Set<() => void>>();
export function subscribeNativeSecretChange(key: string, invalidate: () => void) {
  const listeners = changes.get(key) ?? new Set<() => void>();
  changes.set(key, listeners);
  listeners.add(invalidate);
  return () => {
    listeners.delete(invalidate);
    if (listeners.size === 0 && changes.get(key) === listeners) changes.delete(key);
  };
}

function changed(key: string) {
  for (const invalidate of changes.get(key) ?? []) invalidate();
  notifySecureStoreChange(key);
}

export const nativeSecretStore: SecretStore = {
  getItemAsync: (...args) => SecureStore.getItemAsync(...args),
  async setItemAsync(...args) {
    try {
      await SecureStore.setItemAsync(...args);
    } finally {
      changed(args[0]);
    }
  },
  async deleteItemAsync(...args) {
    try {
      await SecureStore.deleteItemAsync(...args);
    } finally {
      changed(args[0]);
    }
  },
  setItem(...args) {
    try {
      SecureStore.setItem(...args);
    } finally {
      changed(args[0]);
    }
  },
};

export { WHEN_UNLOCKED_THIS_DEVICE_ONLY } from "expo-secure-store";
