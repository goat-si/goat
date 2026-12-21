// Persisted UI preference store for Screen-Share Privacy Mask mode.
// Uses useSyncExternalStore + localStorage + cross-tab storage sync with zero React effects.
import { useSyncExternalStore } from "react";

export const PRIVACY_MASK_STORAGE_KEY = "goat2:privacy-mask-enabled";

let cachedEnabled: boolean | null = null;
let storageListenerAttached = false;
const listeners = new Set<() => void>();

function readStoredEnabled(): boolean {
  if (typeof window === "undefined") return false;
  try {
    return window.localStorage.getItem(PRIVACY_MASK_STORAGE_KEY) === "true";
  } catch {
    return false;
  }
}

function writeStoredEnabled(enabled: boolean): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(PRIVACY_MASK_STORAGE_KEY, enabled ? "true" : "false");
  } catch {
    // Ignore storage quota or private-mode refusals; in-memory preference still applies.
  }
}

function ensureStorageListener(): void {
  if (storageListenerAttached || typeof window === "undefined" || typeof window.addEventListener !== "function") {
    return;
  }
  storageListenerAttached = true;
  window.addEventListener("storage", (event: StorageEvent) => {
    if (event.key !== null && event.key !== PRIVACY_MASK_STORAGE_KEY) return;
    const next = readStoredEnabled();
    if (next !== cachedEnabled) {
      cachedEnabled = next;
      for (const listener of listeners) listener();
    }
  });
}

export function getPrivacyMaskEnabled(): boolean {
  if (cachedEnabled === null) {
    cachedEnabled = readStoredEnabled();
  }
  return cachedEnabled;
}

export function setPrivacyMaskEnabled(enabled: boolean): void {
  const next = Boolean(enabled);
  const current = getPrivacyMaskEnabled();
  writeStoredEnabled(next);
  if (current === next) return;
  cachedEnabled = next;
  for (const listener of listeners) listener();
}

export function togglePrivacyMask(): boolean {
  const next = !getPrivacyMaskEnabled();
  setPrivacyMaskEnabled(next);
  return next;
}

export function subscribePrivacyMask(listener: () => void): () => void {
  ensureStorageListener();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function usePrivacyMaskEnabled(): boolean {
  return useSyncExternalStore(
    subscribePrivacyMask,
    getPrivacyMaskEnabled,
    () => false,
  );
}
