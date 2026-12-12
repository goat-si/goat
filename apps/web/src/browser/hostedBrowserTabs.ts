// The browser tabs this window hosts, and the lookup a preview card uses to find its tab's webview. Kept apart from
// Goat2BrowserHost.tsx (the app-root host, a lazy chunk in surfaces.ts) so the preview session cards, which mount with
// every started thread, do not pull the whole browser host into the entry chunk (Perf-R6, entryIsolation.ts).
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { FILL_PREVIEW_VIEWPORT } from "@goat2/contracts";
import { useShallow } from "zustand/react/shallow";
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import { type DesktopPreviewOverlay, type Goat2ThreadBrowserState, useGoat2BrowserTabsStore } from "../previewStateStore";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { previewBridge } from "../components/preview/previewBridge";
import { goat2RuntimeTabId } from "./browserRuntimeTabId";
import { useShownBrowserTabs } from "./shownBrowserTabs";

type RightPanelsByThreadKey = Parameters<typeof selectThreadRightPanelState>[0];
const NO_RESOURCE_IDS: readonly string[] = [];

/** Preview resource ids of one thread's open surfaces in the right-panel state. */
function openPreviewResourceIds(byThreadKey: RightPanelsByThreadKey, threadKey: string): readonly string[] {
  const ref = parseScopedThreadKey(threadKey);
  if (!ref) return NO_RESOURCE_IDS;
  return selectThreadRightPanelState(byThreadKey, ref).surfaces.flatMap((surface) =>
    surface.kind === "preview" && surface.resourceId ? [surface.resourceId] : [],
  );
}

/** Preview resource ids of a thread's open Browser surfaces ("browser:<tabId>"). */
export function openBrowserTabIds(threadKey: string): ReadonlySet<string> {
  return new Set(openPreviewResourceIds(useRightPanelStore.getState().byThreadKey, threadKey));
}

/**
 * Every thread's open preview surfaces as "<threadKey>\0<resourceId>" strings: what a browser host re-renders for when
 * surfaces open or close, without re-rendering on other right-panel changes (width, active tab, scroll).
 */
export function openPreviewSurfaceKeys(byThreadKey: RightPanelsByThreadKey): readonly string[] {
  return Object.keys(byThreadKey).flatMap((threadKey) =>
    openPreviewResourceIds(byThreadKey, threadKey).map((resourceId) => threadKey + "\0" + resourceId),
  );
}

/** Every tab this window hosts, in a fixed non-display order so Electron preserves guest webviews. */
export function hostedBrowserTabs(
  byThreadKey: Readonly<Record<string, Goat2ThreadBrowserState>>,
  shown: ReadonlySet<string>,
  openByThreadKey: (threadKey: string) => ReadonlySet<string>,
) {
  const tabs = Object.entries(byThreadKey).flatMap(([threadKey, state]) => {
    const threadRef = parseScopedThreadKey(threadKey);
    if (!threadRef) return [];
    const open = openByThreadKey(threadKey);
    return Object.values(state.tabs)
      .map((tab) => ({ threadRef, tab, runtimeTabId: tab.runtimeTabId ?? goat2RuntimeTabId(threadRef, tab.tabId) }))
      .filter(({ tab, runtimeTabId }) => shown.has(runtimeTabId) && open.has(tab.tabId))
      .map((entry) => ({
        ...entry,
        viewport: state.viewportByTabId[entry.tab.tabId] ?? FILL_PREVIEW_VIEWPORT,
        zoomFactor: state.desktopByTabId[entry.tab.tabId]?.zoomFactor ?? 1,
        audioMuted: state.desktopByTabId[entry.tab.tabId]?.audioMuted ?? false,
        colorScheme: state.desktopByTabId[entry.tab.tabId]?.colorScheme ?? "system",
      }));
  });
  return tabs.toSorted((left, right) =>
    left.runtimeTabId < right.runtimeTabId ? -1 : left.runtimeTabId > right.runtimeTabId ? 1 : 0,
  );
}

/** A browser tab this window draws, as a card can show it (GOAT 1 NativeBrowserPicture.tsx useHostedTab:47-72 @916b5ccc1b2). */
export interface Goat2HostedBrowserTab {
  readonly threadId: string;
  readonly tabId: string;
  readonly runtimeTabId: string;
  readonly overlay: DesktopPreviewOverlay | null;
}

/**
 * The hosted webview of a thread's browser tab, found by the tab's id or its runtime id: null without the desktop
 * bridge, and null while the tab is not hosted here (not shown yet, closed, or hibernated), so a card never holds a
 * tab this window does not draw.
 */
export function useGoat2HostedBrowserTab(threadId: string | undefined, tabId: string | undefined): Goat2HostedBrowserTab | null {
  // Only this thread's browser state and open surfaces: other threads' tabs and panels do not re-render the card.
  const threadBrowserKey = threadId ? scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, threadId)) : null;
  const threadBrowser = useGoat2BrowserTabsStore((state) => (threadBrowserKey === null ? undefined : state.byThreadKey[threadBrowserKey]));
  const { shown, hibernated } = useShownBrowserTabs();
  // Re-render when this thread's surfaces open or close: a tab closed in its right panel is no longer hosted.
  useRightPanelStore(useShallow((state) => (threadBrowserKey === null ? NO_RESOURCE_IDS : openPreviewResourceIds(state.byThreadKey, threadBrowserKey))));
  const byThreadKey = threadBrowserKey !== null && threadBrowser ? { [threadBrowserKey]: threadBrowser } : {};
  const entry = !previewBridge || !threadId || !tabId ? undefined : hostedBrowserTabs(byThreadKey, shown, openBrowserTabIds).find(
    (candidate) =>
      candidate.threadRef.environmentId === GOAT2_ENVIRONMENT_ID &&
      candidate.threadRef.threadId === threadId &&
      (candidate.tab.tabId === tabId || candidate.runtimeTabId === tabId) &&
      !hibernated.has(candidate.runtimeTabId),
  );
  if (!entry || !threadId) return null;
  return {
    threadId,
    tabId: entry.tab.tabId,
    runtimeTabId: entry.runtimeTabId,
    overlay: threadBrowser?.desktopByTabId[entry.tab.tabId] ?? null,
  };
}
