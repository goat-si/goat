// Persistent client preference store for menu-bar residency and the one-time first-close notice.
// Shared between first-run onboarding (J1) and Settings › General so toggles stay mirrored immediately.
import { useSyncExternalStore } from "react";

export const MENU_BAR_RESIDENCY_STORAGE_KEY = "goat2:residency:menu-bar-enabled";
export const FIRST_CLOSE_NOTICE_DISMISSED_KEY = "goat2:residency:first-close-notice-dismissed";

export interface ResidencyPreferences {
  readonly menuBarResidencyEnabled: boolean;
  readonly firstCloseNoticeDismissed: boolean;
}

export const DEFAULT_RESIDENCY_PREFERENCES: ResidencyPreferences = {
  menuBarResidencyEnabled: true,
  firstCloseNoticeDismissed: false,
};

let cachedSnapshot: ResidencyPreferences = DEFAULT_RESIDENCY_PREFERENCES;
const listeners = new Set<() => void>();

function notifyListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

export function readMenuBarResidencyEnabled(): boolean {
  if (typeof window === "undefined") {
    return DEFAULT_RESIDENCY_PREFERENCES.menuBarResidencyEnabled;
  }
  try {
    const raw = window.localStorage.getItem(MENU_BAR_RESIDENCY_STORAGE_KEY);
    if (raw === "false" || raw === "0") {
      return false;
    }
    return true;
  } catch {
    return DEFAULT_RESIDENCY_PREFERENCES.menuBarResidencyEnabled;
  }
}

export function readFirstCloseNoticeDismissed(): boolean {
  if (typeof window === "undefined") {
    return DEFAULT_RESIDENCY_PREFERENCES.firstCloseNoticeDismissed;
  }
  try {
    const raw = window.localStorage.getItem(FIRST_CLOSE_NOTICE_DISMISSED_KEY);
    return raw === "true" || raw === "1";
  } catch {
    return DEFAULT_RESIDENCY_PREFERENCES.firstCloseNoticeDismissed;
  }
}

export function readResidencyPreferences(): ResidencyPreferences {
  const menuBarResidencyEnabled = readMenuBarResidencyEnabled();
  const firstCloseNoticeDismissed = readFirstCloseNoticeDismissed();
  if (
    cachedSnapshot.menuBarResidencyEnabled === menuBarResidencyEnabled &&
    cachedSnapshot.firstCloseNoticeDismissed === firstCloseNoticeDismissed
  ) {
    return cachedSnapshot;
  }
  cachedSnapshot = {
    menuBarResidencyEnabled,
    firstCloseNoticeDismissed,
  };
  return cachedSnapshot;
}

export function writeMenuBarResidencyEnabled(enabled: boolean): void {
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(MENU_BAR_RESIDENCY_STORAGE_KEY, enabled ? "true" : "false");
    } catch {
      // Ignore storage write errors in restricted browsing contexts.
    }
  }
  if (cachedSnapshot.menuBarResidencyEnabled !== enabled) {
    cachedSnapshot = {
      ...cachedSnapshot,
      menuBarResidencyEnabled: enabled,
    };
  }
  notifyListeners();
}

export function writeFirstCloseNoticeDismissed(dismissed: boolean): void {
  if (typeof window !== "undefined") {
    try {
      if (dismissed) {
        window.localStorage.setItem(FIRST_CLOSE_NOTICE_DISMISSED_KEY, "true");
      } else {
        window.localStorage.removeItem(FIRST_CLOSE_NOTICE_DISMISSED_KEY);
      }
    } catch {
      // Ignore storage write errors in restricted browsing contexts.
    }
  }
  if (cachedSnapshot.firstCloseNoticeDismissed !== dismissed) {
    cachedSnapshot = {
      ...cachedSnapshot,
      firstCloseNoticeDismissed: dismissed,
    };
  }
  notifyListeners();
}

export function resetResidencyPreferences(): void {
  if (typeof window !== "undefined") {
    try {
      window.localStorage.removeItem(MENU_BAR_RESIDENCY_STORAGE_KEY);
      window.localStorage.removeItem(FIRST_CLOSE_NOTICE_DISMISSED_KEY);
    } catch {
      // Ignore storage errors during reset.
    }
  }
  cachedSnapshot = DEFAULT_RESIDENCY_PREFERENCES;
  notifyListeners();
}

export function subscribeResidencyPreferences(listener: () => void): () => void {
  listeners.add(listener);
  const onStorage = (event: StorageEvent) => {
    if (
      event.key === null ||
      event.key === MENU_BAR_RESIDENCY_STORAGE_KEY ||
      event.key === FIRST_CLOSE_NOTICE_DISMISSED_KEY
    ) {
      readResidencyPreferences();
      listener();
    }
  };
  if (typeof window !== "undefined") {
    window.addEventListener("storage", onStorage);
  }
  return () => {
    listeners.delete(listener);
    if (typeof window !== "undefined") {
      window.removeEventListener("storage", onStorage);
    }
  };
}

export function useResidencyPreferences(): ResidencyPreferences {
  return useSyncExternalStore(
    subscribeResidencyPreferences,
    readResidencyPreferences,
    () => DEFAULT_RESIDENCY_PREFERENCES,
  );
}

export function useMenuBarResidencyEnabled(): boolean {
  return useSyncExternalStore(
    subscribeResidencyPreferences,
    readMenuBarResidencyEnabled,
    () => DEFAULT_RESIDENCY_PREFERENCES.menuBarResidencyEnabled,
  );
}
