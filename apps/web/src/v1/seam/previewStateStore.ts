// Seam (P3-W tab frame, P3-B slice 1): replaces v1 apps/web/src/previewStateStore.ts @916b5ccc1b2.
// v1's store holds preview sessions the server reports over its RPC atom registry (ThreadPreviewState: sessions,
// serverEpoch, desktopByTabId, ...). GOAT 2 has no preview server: until lane C's BrowserSurface/SpaceState contract and
// the goat2-host tab list land (PRD browser.md:159-161), the per-thread Browser tab list is an INTERIM registry on this
// device (plan Revision A1 P1-4 (c)), persisted in localStorage like v1's rightPanelStore surfaces: tabId, url, title,
// favicon. The desktop's live tab state (v1 desktopByTabId, fed by bridge.onStateChange through the usePreviewBridge
// seam) and v1's server-held viewport stay in memory for this app session only.
// DesktopPreviewOverlay is copied verbatim from v1 previewStateStore.ts:16-29; applyPreviewDesktopState keeps v1's name
// and equality rule (previewStateStore.ts:431-449) and also records the page into the tab entry.
// docs/PROVENANCE.md bridge table.
import { scopedThreadKey } from "@goat/client-runtime/environment";
import type {
  DesktopPreviewColorScheme,
  DesktopPreviewFavicon,
  PreviewSessionSnapshot,
  PreviewViewportSetting,
  ScopedThreadRef,
} from "@goat/contracts";
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

export interface DesktopPreviewOverlay {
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
  /**
   * Session-only runtime tab id used by the desktop preview manager when it differs from the local panel's
   * default `goat2-local` key (e.g. an agent tab request whose host threadKey carried a node_id environment).
   * Never persisted to localStorage.
   */
  readonly runtimeTabId?: string;
}

export interface Goat2ThreadBrowserState {
  readonly tabs: Readonly<Record<string, Goat2BrowserTab>>;
  /** v1 ThreadPreviewState.desktopByTabId: the desktop's live state per tab, this app session only. */
  readonly desktopByTabId: Readonly<Record<string, DesktopPreviewOverlay>>;
  /** v1 PreviewSessionSnapshot.viewport (server-held in v1), this app session only; absent means fill. */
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
    version: 1,
    storage: createJSONStorage(() => localStorage),
    // Only the tab list is kept on this device; live desktop state, viewports and session runtimeTabId belong to this app session.
    partialize: (state) => ({
      byThreadKey: Object.fromEntries(
        Object.entries(state.byThreadKey)
          .filter(([, thread]) => Object.keys(thread.tabs).length > 0)
          .map(([key, thread]) => [
            key,
            {
              tabs: Object.fromEntries(
                Object.entries(thread.tabs).map(([tabId, { runtimeTabId: _runtimeTabId, ...persistedTab }]) => [
                  tabId,
                  persistedTab,
                ]),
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
          Object.entries(thread?.tabs ?? {}).filter(([tabId, tab]) => isStoredTab(tabId, tab)),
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
    (entry.favicon === null || (typeof entry.favicon === "object" && entry.favicon !== undefined))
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

/** A new Browser tab, about to load url (the address bar's first submit on a "browser:new" surface). */
export function openGoat2BrowserTab(
  ref: ScopedThreadRef,
  tabId: string,
  url: string | null,
  runtimeTabId?: string,
): void {
  updateThread(scopedThreadKey(ref), (current) => ({
    ...current,
    tabs: {
      ...current.tabs,
      [tabId]: {
        tabId,
        url,
        title: null,
        favicon: null,
        ...(runtimeTabId !== undefined ? { runtimeTabId } : {}),
      },
    },
  }));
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

/** Drops tabs whose right panel surface closed (the host calls this; v1's server closes the session instead). */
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

/** v1 applyPreviewDesktopState (previewStateStore.ts:431-449); the page it shows becomes the tab's url/title/favicon. */
export function applyPreviewDesktopState(
  ref: ScopedThreadRef,
  tabId: string,
  overlay: DesktopPreviewOverlay | null,
): void {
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
 * The v1 PreviewSessionSnapshot the lifted tab frame reads for a tab (RightPanelTabs: title, favicon, mute): the
 * desktop's navigation when the guest reports one (v1 previewNavigationStatus), else the page this device kept.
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
