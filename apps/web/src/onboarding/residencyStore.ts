// Persistent client preference store for menu-bar residency and the one-time first-close notice.
// Shared between first-run onboarding (J1) and Settings › General so toggles stay mirrored immediately.
import { useSyncExternalStore } from "react";

export const MENU_BAR_RESIDENCY_STORAGE_KEY = "goat2:residency:menu-bar-enabled";
export const FIRST_CLOSE_NOTICE_DISMISSED_KEY = "goat2:residency:first-close-notice-dismissed";

export interface ResidencyPreferences {
  readonly menuBarResidencyEnabled: boolean;
  readonly firstCloseNoticeDismissed: boolean;
}

export interface DesktopResidencyBridge {
  readonly platform?: string | undefined;
  readonly menuBarResidencySupported?: boolean | undefined;
  readonly setMenuBarResidency?: ((enabled: boolean) => void | Promise<void>) | undefined;
}

export const DEFAULT_RESIDENCY_PREFERENCES: ResidencyPreferences = {
  menuBarResidencyEnabled: true,
  firstCloseNoticeDismissed: false,
};

let cachedSnapshot: ResidencyPreferences = DEFAULT_RESIDENCY_PREFERENCES;
let residencySupportOverride: boolean | null = null;
const listeners = new Set<() => void>();

function getDesktopResidencyBridge(): DesktopResidencyBridge | undefined {
  if (typeof window === "undefined") {
    return undefined;
  }
  return (window as { readonly goat2Desktop?: DesktopResidencyBridge }).goat2Desktop;
}

export function setMenuBarResidencySupportedForTest(supported: boolean | null): void {
  residencySupportOverride = supported;
}

export function isMenuBarResidencySupported(): boolean {
  if (residencySupportOverride !== null) {
    return residencySupportOverride;
  }
  const bridge = getDesktopResidencyBridge();
  if (!bridge) {
    return false;
  }
  if (typeof bridge.menuBarResidencySupported === "boolean") {
    return bridge.menuBarResidencySupported;
  }
  return (
    typeof bridge.setMenuBarResidency === "function" ||
    bridge.platform === "darwin" ||
    bridge.platform === "win32" ||
    bridge.platform === "linux"
  );
}

function forwardMenuBarResidencyToDesktop(enabled: boolean): void {
  const forward = getDesktopResidencyBridge()?.setMenuBarResidency;
  if (typeof forward !== "function") {
    return;
  }
  try {
    void Promise.resolve(forward(enabled)).catch(() => {
      // Ignore desktop bridge errors so local preference state stays consistent.
    });
  } catch {
    // Ignore synchronous desktop bridge errors in restricted or mocked contexts.
  }
}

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

export function setMenuBarResidencyEnabled(enabled: boolean): void {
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
  forwardMenuBarResidencyToDesktop(enabled);
  notifyListeners();
}

export const writeMenuBarResidencyEnabled = setMenuBarResidencyEnabled;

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
  residencySupportOverride = null;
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
