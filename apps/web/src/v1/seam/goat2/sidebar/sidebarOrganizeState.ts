// Sidebar organize preferences shared between ThreadSidebarHeader and ThreadSidebarList.
// Synchronizes extra Group By modes ("status" | "none") with ClientSettings.projectsSidebarEnabled
// so "goat" (false) and "project" (true) stay 100% compatible with ClientSettings and Opt+Cmd+U.
import { useSyncExternalStore } from "react";
import {
  DEFAULT_CLIENT_SETTINGS,
  type SidebarProjectSortOrder,
  type SidebarThreadSortOrder,
} from "@goat2/contracts/settings";
import { updateClientSettings } from "../../hooks/useSettings.ts";

export type SidebarGroupMode = "goat" | "project" | "status" | "none";
export type SidebarExtraGroupMode = "status" | "none" | null;

export const SIDEBAR_GROUP_MODE_STORAGE_KEY = "goat2:sidebar:group-mode";

function parseExtraGroupMode(raw: unknown): SidebarExtraGroupMode {
  if (raw === "status" || raw === "none") return raw;
  return null;
}

export function readPersistedSidebarExtraGroupMode(): SidebarExtraGroupMode {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") {
      return null;
    }
    return parseExtraGroupMode(window.localStorage.getItem(SIDEBAR_GROUP_MODE_STORAGE_KEY));
  } catch {
    return null;
  }
}

function writePersistedSidebarExtraGroupMode(mode: SidebarExtraGroupMode): void {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return;
    if (mode === null) {
      window.localStorage.removeItem(SIDEBAR_GROUP_MODE_STORAGE_KEY);
    } else {
      window.localStorage.setItem(SIDEBAR_GROUP_MODE_STORAGE_KEY, mode);
    }
  } catch {
    // Ignore storage failures in private browsing or restricted contexts.
  }
}

let currentExtraGroupMode: SidebarExtraGroupMode = readPersistedSidebarExtraGroupMode();
let currentArchivedOnly = false;
const groupListeners = new Set<() => void>();
const archivedListeners = new Set<() => void>();
let listeningToStorage = false;

function handleStorageEvent(event: StorageEvent) {
  if (event.key !== null && event.key !== SIDEBAR_GROUP_MODE_STORAGE_KEY) return;
  hydrateSidebarExtraGroupModeFromStorage();
}

function subscribeExtraGroupMode(listener: () => void): () => void {
  groupListeners.add(listener);
  hydrateSidebarExtraGroupModeFromStorage();
  if (!listeningToStorage && typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("storage", handleStorageEvent);
    listeningToStorage = true;
  }
  return () => {
    groupListeners.delete(listener);
    if (
      groupListeners.size === 0 &&
      listeningToStorage &&
      typeof window !== "undefined" &&
      typeof window.removeEventListener === "function"
    ) {
      window.removeEventListener("storage", handleStorageEvent);
      listeningToStorage = false;
    }
  };
}

function subscribeArchivedOnly(listener: () => void): () => void {
  archivedListeners.add(listener);
  return () => {
    archivedListeners.delete(listener);
  };
}

export function getSidebarExtraGroupMode(): SidebarExtraGroupMode {
  return currentExtraGroupMode;
}

export function setSidebarExtraGroupMode(next: SidebarExtraGroupMode): void {
  const normalized = parseExtraGroupMode(next);
  writePersistedSidebarExtraGroupMode(normalized);
  if (normalized === currentExtraGroupMode) return;
  currentExtraGroupMode = normalized;
  for (const listener of groupListeners) listener();
}

export function hydrateSidebarExtraGroupModeFromStorage(): SidebarExtraGroupMode {
  const persisted = readPersistedSidebarExtraGroupMode();
  if (persisted !== currentExtraGroupMode) {
    currentExtraGroupMode = persisted;
    for (const listener of groupListeners) listener();
  }
  return persisted;
}

export function useSidebarExtraGroupMode(): SidebarExtraGroupMode {
  return useSyncExternalStore(
    subscribeExtraGroupMode,
    getSidebarExtraGroupMode,
    getSidebarExtraGroupMode,
  );
}

export function resolveSidebarGroupMode(
  projectsSidebarEnabled: boolean,
  extraGroupMode: SidebarExtraGroupMode,
): SidebarGroupMode {
  if (extraGroupMode === "status" || extraGroupMode === "none") return extraGroupMode;
  return projectsSidebarEnabled ? "project" : "goat";
}

export async function setSidebarGroupMode(mode: SidebarGroupMode): Promise<void> {
  if (mode === "goat") {
    setSidebarExtraGroupMode(null);
    await updateClientSettings({ projectsSidebarEnabled: false });
    return;
  }
  if (mode === "project") {
    setSidebarExtraGroupMode(null);
    await updateClientSettings({ projectsSidebarEnabled: true });
    return;
  }
  setSidebarExtraGroupMode(mode);
}

export function getSidebarArchivedOnly(): boolean {
  return currentArchivedOnly;
}

export function setSidebarArchivedOnly(next: boolean): void {
  const normalized = Boolean(next);
  if (normalized === currentArchivedOnly) return;
  currentArchivedOnly = normalized;
  for (const listener of archivedListeners) listener();
}

export function useSidebarArchivedOnly(): boolean {
  return useSyncExternalStore(
    subscribeArchivedOnly,
    getSidebarArchivedOnly,
    getSidebarArchivedOnly,
  );
}

export function isSidebarOrganizeNonDefault(input: {
  readonly groupMode: SidebarGroupMode;
  readonly threadSortOrder: SidebarThreadSortOrder;
  readonly projectSortOrder: SidebarProjectSortOrder;
  readonly archivedOnly: boolean;
}): boolean {
  return (
    input.groupMode !== "goat" ||
    input.threadSortOrder !== DEFAULT_CLIENT_SETTINGS.sidebarThreadSortOrder ||
    input.projectSortOrder !== DEFAULT_CLIENT_SETTINGS.sidebarProjectSortOrder ||
    input.archivedOnly
  );
}

export async function resetSidebarOrganizeToDefault(): Promise<void> {
  setSidebarExtraGroupMode(null);
  setSidebarArchivedOnly(false);
  await updateClientSettings({
    projectsSidebarEnabled: false,
    sidebarThreadSortOrder: DEFAULT_CLIENT_SETTINGS.sidebarThreadSortOrder,
    sidebarProjectSortOrder: DEFAULT_CLIENT_SETTINGS.sidebarProjectSortOrder,
  });
}

/** Test-only helper to restore clean defaults between test runs. */
export function __resetSidebarOrganizeStateForTests(): void {
  writePersistedSidebarExtraGroupMode(null);
  const groupChanged = currentExtraGroupMode !== null;
  const archivedChanged = currentArchivedOnly !== false;
  currentExtraGroupMode = null;
  currentArchivedOnly = false;
  if (groupChanged) for (const listener of groupListeners) listener();
  if (archivedChanged) for (const listener of archivedListeners) listener();
}
