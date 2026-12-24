// GOAT 2 seam (lane SB): sidebar row layout preference ("auto" | "two-line" | "one-line").
// Default "auto" delegates directly to GOAT 1's resolveNestedRowVariant (settledLaunchShelf.ts:6-15,
// Sidebar.tsx:2965 @ 916b5ccc1b2): priority/pinned/active use two-line "card", settled/snoozed use
// one-line "slim", and settled launched children inherit their parent's variant. Explicit "two-line"
// or "one-line" overrides all rows, including launched child rows.
import { useSyncExternalStore } from "react";
import type { ThreadListSection } from "@goat2/client/thread-list-section";
import { resolveNestedRowVariant } from "../components/sidebar/settledLaunchShelf.ts";
import { useAppearancePaletteState } from "../appearanceHostSync.ts";
import { getDeviceRowSlots, subscribeDeviceRowSlots } from "./deviceRowSlots.ts";
import { isSafeAppearance } from "../appearanceSafeMode.ts";
import type { SidebarRowLayoutSlot } from "../appearanceLayout.ts";

export type SidebarRowLayout = "auto" | "two-line" | "one-line";

export const DEFAULT_SIDEBAR_ROW_LAYOUT: SidebarRowLayout = "two-line";
export const SIDEBAR_ROW_LAYOUT_STORAGE_KEY = "goat2:sidebar:row-layout";

function parseSidebarRowLayout(raw: unknown): SidebarRowLayout {
  if (raw === "auto" || raw === "two-line" || raw === "one-line") return raw;
  return DEFAULT_SIDEBAR_ROW_LAYOUT;
}

export function readPersistedSidebarRowLayout(): SidebarRowLayout {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") {
      return DEFAULT_SIDEBAR_ROW_LAYOUT;
    }
    return parseSidebarRowLayout(window.localStorage.getItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY));
  } catch {
    return DEFAULT_SIDEBAR_ROW_LAYOUT;
  }
}

function writePersistedSidebarRowLayout(layout: SidebarRowLayout): void {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return;
    if (layout === DEFAULT_SIDEBAR_ROW_LAYOUT) {
      window.localStorage.removeItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY);
    } else {
      window.localStorage.setItem(SIDEBAR_ROW_LAYOUT_STORAGE_KEY, layout);
    }
  } catch {
    // Ignore storage failures in private browsing or restricted contexts.
  }
}

let currentLayout: SidebarRowLayout = readPersistedSidebarRowLayout();
const listeners = new Set<() => void>();
let listeningToStorage = false;

function handleStorageEvent(event: StorageEvent) {
  if (event.key !== null && event.key !== SIDEBAR_ROW_LAYOUT_STORAGE_KEY) return;
  hydrateSidebarRowLayoutFromStorage();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  hydrateSidebarRowLayoutFromStorage();
  if (!listeningToStorage && typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("storage", handleStorageEvent);
    listeningToStorage = true;
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && listeningToStorage && typeof window !== "undefined" && typeof window.removeEventListener === "function") {
      window.removeEventListener("storage", handleStorageEvent);
      listeningToStorage = false;
    }
  };
}

export function getSidebarRowLayout(): SidebarRowLayout {
  return currentLayout;
}

export function setSidebarRowLayout(next: SidebarRowLayout): void {
  const normalized = parseSidebarRowLayout(next);
  writePersistedSidebarRowLayout(normalized);
  if (normalized === currentLayout) return;
  currentLayout = normalized;
  for (const listener of listeners) listener();
}

export function hydrateSidebarRowLayoutFromStorage(): SidebarRowLayout {
  const persisted = readPersistedSidebarRowLayout();
  if (persisted !== currentLayout) {
    currentLayout = persisted;
    for (const listener of listeners) listener();
  }
  return persisted;
}

export function useSidebarRowLayout(): SidebarRowLayout {
  return useSyncExternalStore(subscribe, getSidebarRowLayout, getSidebarRowLayout);
}

/** Resolves a sidebar row's visual variant ("card" = two-line, "slim" = one-line). */
export function resolveSidebarRowVariant(
  section: ThreadListSection,
  parentVariant: "card" | "slim" | undefined,
  layout: SidebarRowLayout,
): "card" | "slim" {
  if (layout === "two-line") return "card";
  if (layout === "one-line") return "slim";
  return resolveNestedRowVariant(section, parentVariant);
}

/** The rows the sidebar draws: the row layout, and whether card rows get a third line (branch and model). */
export interface EffectiveSidebarRows {
  readonly layout: SidebarRowLayout;
  readonly detailLine: boolean;
  /** layout.sidebarRowSlots, or this device's own arrangement on a host that does not keep one. Read by the row. */
  readonly slots?: unknown;
}

/**
 * An agent's `layout.sidebarRowLayout` in this setting's terms: slim is one line for every thread, compact two lines
 * for active and pinned threads and one for settled ones, card three-line cards for every thread.
 */
const AGENT_ROWS: Readonly<Record<SidebarRowLayoutSlot, EffectiveSidebarRows>> = {
  slim: { layout: "one-line", detailLine: false },
  compact: { layout: "auto", detailLine: false },
  card: { layout: "two-line", detailLine: true },
};

/**
 * The rows the sidebar shows: the person's own setting when they changed it from its default, otherwise the agent's
 * `layout.sidebarRowLayout` (appearance.theme_set), otherwise the default. Safe mode passes no agent value.
 */
export function resolveEffectiveSidebarRows(person: SidebarRowLayout, agent: unknown): EffectiveSidebarRows {
  if (person === DEFAULT_SIDEBAR_ROW_LAYOUT && (agent === "slim" || agent === "compact" || agent === "card")) {
    return AGENT_ROWS[agent];
  }
  return { layout: person, detailLine: false };
}

export function useEffectiveSidebarRows(): EffectiveSidebarRows {
  const person = useSidebarRowLayout();
  const { layout } = useAppearancePaletteState();
  const device = useSyncExternalStore(subscribeDeviceRowSlots, getDeviceRowSlots, () => null);
  if (isSafeAppearance()) return resolveEffectiveSidebarRows(person, null);
  const host = (layout as { readonly sidebarRowSlots?: object } | null)?.sidebarRowSlots;
  // The host answers a cleared arrangement with an empty one.
  const slots = (host && Object.keys(host).length > 0 ? host : null) ?? device ?? undefined;
  return { ...resolveEffectiveSidebarRows(person, layout?.sidebarRowLayout), slots };
}
