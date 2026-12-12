// Per-thread built-in browser tab registry and live desktop state store.
// Persists tab metadata (tabId, url, title, favicon, profileId, runtimeTabId) in localStorage while
// keeping live desktop overlays and viewport settings in memory.
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import type {
  DesktopPreviewColorScheme,
  DesktopPreviewFavicon,
  PreviewSessionSnapshot,
  PreviewViewportSetting,
  ScopedThreadRef,
} from "@goat2/contracts";
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

import { stripPreviewUrlUserinfo } from "./browserHistoryStore";

export interface DesktopPreviewOverlay {
  slowLoading?: boolean;
  unresponsive: boolean;
  responsivenessKnown: boolean;
  capturing: boolean;
  captureKnown: boolean;
  updatedAt?: string;
  hasWebContents: boolean;
  navStatus: PreviewSessionSnapshot["navStatus"];
  canGoBack: boolean;
  canGoForward: boolean;
  loading: boolean;
  zoomFactor: number;
  pictureInPicture: boolean;
  colorScheme: DesktopPreviewColorScheme;
  audioMuted: boolean;
  audible: boolean;
  downloading?: boolean;
  controller: "human" | "agent" | "none";
  favicon: DesktopPreviewFavicon | null;
}

/** One Browser tab this device keeps for a thread (the right panel surface "browser:<tabId>"). */
export interface Goat2BrowserTab {
  readonly tabId: string;
  /** The page last shown, or null for a tab that never loaded one. */
  readonly url: string | null;
  readonly title: string | null;
  readonly favicon: DesktopPreviewFavicon | null;
  /** Chosen browser profile partition id for this tab; absent uses the default browser profile. */
  readonly profileId?: string;
  /**
   * Explicit runtime tab id used by the desktop preview manager when it differs from the local panel's
   * default key (e.g. an agent tab request whose host threadKey carried a node_id environment).
   * Preserved across reloads so right panel, webviews, and preview cards keep consistent identity.
   */
  readonly runtimeTabId?: string;
}

export interface Goat2ThreadBrowserState {
  readonly tabs: Readonly<Record<string, Goat2BrowserTab>>;
  /** Desktop live state per tab for this app session only. */
  readonly desktopByTabId: Readonly<Record<string, DesktopPreviewOverlay>>;
  /** Responsive viewport override per tab for this app session only; absent means fill. */
  readonly viewportByTabId: Readonly<Record<string, PreviewViewportSetting>>;
}

interface Goat2BrowserTabsState {
  readonly byThreadKey: Readonly<Record<string, Goat2ThreadBrowserState>>;
}

export const GOAT2_BROWSER_TABS_STORAGE_KEY = "goat2:browser-tabs";

const EMPTY_THREAD: Goat2ThreadBrowserState = { tabs: {}, desktopByTabId: {}, viewportByTabId: {} };

export const useGoat2BrowserTabsStore = create<Goat2BrowserTabsState>()(
  persist(() => ({ byThreadKey: {} }) as Goat2BrowserTabsState, {
    name: GOAT2_BROWSER_TABS_STORAGE_KEY,
    version: 2,
    migrate: (persisted, version) => version === 1
      ? persisted as Goat2BrowserTabsState
      : { byThreadKey: {} } as Goat2BrowserTabsState,
    storage: createJSONStorage(() => localStorage),
    // Persist tab list metadata (including explicit runtimeTabId) while keeping live desktop state and viewports in memory.
    partialize: (state) => ({
      byThreadKey: Object.fromEntries(
        Object.entries(state.byThreadKey)
          .filter(([, thread]) => Object.keys(thread.tabs).length > 0)
          .map(([key, thread]) => [
            key,
            {
              tabs: Object.fromEntries(
                Object.entries(thread.tabs).map(([tabId, persistedTab]) => [tabId, persistedTab]),
              ),
            },
          ]),
      ),
    }),
    merge: (persisted, current) => {
      const stored = (persisted as { byThreadKey?: Record<string, { tabs?: Record<string, Goat2BrowserTab> }> } | null)
        ?.byThreadKey;
      if (!stored) return current;
      const byThreadKey: Record<string, Goat2ThreadBrowserState> = { ...current.byThreadKey };
      for (const [key, thread] of Object.entries(stored)) {
        const tabs = Object.fromEntries(
          Object.entries(thread?.tabs ?? {})
            .filter(([tabId, tab]) => isStoredTab(tabId, tab))
            .map(([tabId, tab]) => [
              tabId,
              { ...tab, url: tab.url === null ? null : stripPreviewUrlUserinfo(tab.url) },
            ]),
        );
        byThreadKey[key] = { ...(byThreadKey[key] ?? EMPTY_THREAD), tabs: { ...tabs, ...byThreadKey[key]?.tabs } };
      }
      return { ...current, byThreadKey };
    },
  }),
);

function isStoredTab(tabId: string, tab: unknown): tab is Goat2BrowserTab {
  if (typeof tab !== "object" || tab === null) return false;
  const entry = tab as Record<string, unknown>;
  return (
    entry.tabId === tabId &&
    (entry.url === null || typeof entry.url === "string") &&
    (entry.title === null || typeof entry.title === "string") &&
    (entry.favicon === null || (typeof entry.favicon === "object" && entry.favicon !== undefined)) &&
    (entry.profileId === undefined || typeof entry.profileId === "string") &&
    (entry.runtimeTabId === undefined || typeof entry.runtimeTabId === "string")
  );
}

function updateThread(
  threadKey: string,
  update: (current: Goat2ThreadBrowserState) => Goat2ThreadBrowserState,
): void {
  useGoat2BrowserTabsStore.setState((state) => {
    const current = state.byThreadKey[threadKey] ?? EMPTY_THREAD;
    const next = update(current);
    return next === current ? state : { byThreadKey: { ...state.byThreadKey, [threadKey]: next } };
  });
}

export function readGoat2ThreadBrowser(ref: ScopedThreadRef): Goat2ThreadBrowserState {
  return useGoat2BrowserTabsStore.getState().byThreadKey[scopedThreadKey(ref)] ?? EMPTY_THREAD;
}

export function useGoat2ThreadBrowser(ref: ScopedThreadRef): Goat2ThreadBrowserState {
  const key = scopedThreadKey(ref);
  return useGoat2BrowserTabsStore((state) => state.byThreadKey[key] ?? EMPTY_THREAD);
}

/** Registers or updates a Browser tab, preserving optional session runtimeTabId and profileId. */
export function openGoat2BrowserTab(
  ref: ScopedThreadRef,
  tabId: string,
  url: string | null,
  runtimeTabId?: string,
  profileId?: string,
): void {
  updateThread(scopedThreadKey(ref), (current) => {
    const existing = current.tabs[tabId];
    const resolvedRuntimeTabId = runtimeTabId ?? existing?.runtimeTabId;
    const resolvedProfileId = profileId ?? existing?.profileId;
    return {
      ...current,
      tabs: {
        ...current.tabs,
        [tabId]: {
          tabId,
          url: url === null ? null : stripPreviewUrlUserinfo(url),
          title: null,
          favicon: null,
          ...(resolvedProfileId !== undefined ? { profileId: resolvedProfileId } : {}),
          ...(resolvedRuntimeTabId !== undefined ? { runtimeTabId: resolvedRuntimeTabId } : {}),
        },
      },
    };
  });
}

/** Resolves the desktop runtime tab id for a tab, honoring any session-specific override from an agent open. */
export function resolveGoat2RuntimeTabId(
  threadRef: ScopedThreadRef,
  tab: Pick<Goat2BrowserTab, "tabId" | "runtimeTabId"> | null | undefined,
  defaultFn: (ref: ScopedThreadRef, tabId: string) => string,
  fallbackTabId?: string | null,
): string | null {
  if (tab?.runtimeTabId !== undefined) return tab.runtimeTabId;
  const resolvedTabId = tab?.tabId ?? fallbackTabId;
  return resolvedTabId ? defaultFn(threadRef, resolvedTabId) : null;
}

/** Drops tabs whose right panel surface closed so the browser host releases their guests. */
export function removeGoat2BrowserTabs(threadKey: string, tabIds: ReadonlyArray<string>): void {
  if (tabIds.length === 0) return;
  updateThread(threadKey, (current) => {
    if (!tabIds.some((tabId) => tabId in current.tabs || tabId in current.desktopByTabId)) return current;
    const drop = <T,>(record: Readonly<Record<string, T>>) =>
      Object.fromEntries(Object.entries(record).filter(([tabId]) => !tabIds.includes(tabId)));
    return {
      tabs: drop(current.tabs),
      desktopByTabId: drop(current.desktopByTabId),
      viewportByTabId: drop(current.viewportByTabId),
    };
  });
}

export function setGoat2BrowserTabViewport(
  ref: ScopedThreadRef,
  tabId: string,
  viewport: PreviewViewportSetting,
): void {
  updateThread(scopedThreadKey(ref), (current) => ({
    ...current,
    viewportByTabId: { ...current.viewportByTabId, [tabId]: viewport },
  }));
}

function isPreviewStateEqual(left: DesktopPreviewOverlay | null, right: DesktopPreviewOverlay | null): boolean {
  return JSON.stringify(left) === JSON.stringify(right);
}

/** Applies live desktop navigation and controller state to a tab and keeps its metadata in sync. */
export function applyPreviewDesktopState(
  ref: ScopedThreadRef,
  tabId: string,
  overlay: DesktopPreviewOverlay | null,
): void {
  const status = overlay?.navStatus;
  if (overlay && status && status._tag !== "Idle") {
    const url = stripPreviewUrlUserinfo(status.url);
    if (url !== status.url) overlay = { ...overlay, navStatus: { ...status, url } };
  }
  updateThread(scopedThreadKey(ref), (current) => {
    const tab = current.tabs[tabId];
    const page = overlay && overlay.navStatus._tag !== "Idle" ? overlay.navStatus : null;
    const nextTab: Goat2BrowserTab | undefined =
      tab && page
        ? {
            tabId,
            url: page.url,
            title: page.title.trim().length > 0 ? page.title : tab.url === page.url ? tab.title : null,
            favicon: overlay?.favicon ?? (tab.url !== null && sameOrigin(tab.url, page.url) ? tab.favicon : null),
            ...(tab.profileId !== undefined ? { profileId: tab.profileId } : {}),
            ...(tab.runtimeTabId !== undefined ? { runtimeTabId: tab.runtimeTabId } : {}),
          }
        : tab;
    const tabChanged =
      nextTab !== tab &&
      (nextTab?.url !== tab?.url || nextTab?.title !== tab?.title || nextTab?.favicon?.dataUrl !== tab?.favicon?.dataUrl);
    if (isPreviewStateEqual(current.desktopByTabId[tabId] ?? null, overlay) && !tabChanged) {
      return current;
    }
    const desktopByTabId = { ...current.desktopByTabId };
    if (overlay) desktopByTabId[tabId] = overlay;
    else delete desktopByTabId[tabId];
    return {
      ...current,
      tabs: tabChanged && nextTab ? { ...current.tabs, [tabId]: nextTab } : current.tabs,
      desktopByTabId,
    };
  });
}

function sameOrigin(left: string, right: string): boolean {
  try {
    return new URL(left).origin === new URL(right).origin;
  } catch {
    return false;
  }
}

/**
 * Builds the PreviewSessionSnapshot consumed by right-panel tab chrome: uses live desktop
 * navigation when available and falls back to the stored page metadata.
 */
export function goat2PreviewSnapshot(
  threadId: string,
  tab: Goat2BrowserTab,
  overlay: DesktopPreviewOverlay | null,
  viewport: PreviewViewportSetting | undefined,
): PreviewSessionSnapshot {
  const kept: PreviewSessionSnapshot["navStatus"] =
    tab.url === null ? { _tag: "Idle" } : { _tag: "Success", url: tab.url, title: tab.title ?? "" };
  return {
    threadId,
    tabId: tab.tabId,
    navStatus: overlay && overlay.navStatus._tag !== "Idle" ? overlay.navStatus : kept,
    canGoBack: overlay?.canGoBack ?? false,
    canGoForward: overlay?.canGoForward ?? false,
    ...(viewport ? { viewport } : {}),
    updatedAt: "",
  };
}
