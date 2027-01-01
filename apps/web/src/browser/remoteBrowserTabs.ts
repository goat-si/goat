// Part 6A: Browser tabs the agent of a thread on another machine opens there (screen.openTab / screen.tab).
// That machine's own browser holds the page, so this window never gets a local agent-tab request for it (the desktop
// bridge's onAgentTab, Goat2BrowserHost handleAgentTab). Its completed goat_screen_run cells name the tabs they used
// (outputMeta.screenRun.targets, host supervisor note_tab_url); each new one becomes a right-panel Browser tab of the
// thread, registered in the background like a local agent tab. RemoteBrowserLiveView draws it from the machine's
// live browser frames.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { create } from "zustand";

import { extractRuntimeTabId } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import type { HostState } from "../host/store.ts";
import { type RightPanelSurface, selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;
const MAX_SEEN_TABS = 1024;

type Lines = HostState["threads"][string]["lines"];

interface RemoteBrowserTab {
  /** The thread's store key (a remote card's machine-scoped key). */
  readonly threadKey: string;
  /** The tab id on the thread's machine (bare, as its screen relay names it). */
  readonly tabId: string;
  /** Privacy-narrow site label the host recorded for the tab (registrable domain, "localhost" or "web page"). */
  readonly label: string;
}

/** The tabs one run's lines name, in first-use order, from line `from` on. */
function tabsInLines(threadKey: string, runId: string, lines: Lines, from: number): RemoteBrowserTab[] {
  const tabs: RemoteBrowserTab[] = [];
  for (let index = from; index < lines.length; index += 1) {
    const line = lines[index];
    if (!line || line.type !== "item.completed" || line.runId !== runId || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
    for (const target of item.outputMeta?.screenRun?.targets ?? []) {
      if (target.kind !== "tab" || !target.tabId) continue;
      const tabId = extractRuntimeTabId(target.tabId) ?? target.tabId;
      tabs.push({ threadKey, tabId, label: target.label });
    }
  }
  return tabs;
}

/** Site labels of the remote Browser tabs, by panel thread key and tab id (the live view's header). */
export const useRemoteBrowserTabLabels = create<{ readonly byTab: Readonly<Record<string, string>> }>()(() => ({
  byTab: {},
}));

/** Last user-submitted URL of each remote/hosted Browser tab, persisted across surface transitions. */
export const useRemoteBrowserTabUrls = create<{ readonly byTab: Readonly<Record<string, string>> }>()(() => ({
  byTab: {},
}));

export function remoteBrowserTabLabelKey(panelThreadKey: string, tabId: string): string {
  return panelThreadKey + "\0" + tabId;
}

/** Records a user-submitted URL (and its hostname label) for a remote/hosted tab before surface remount. */
export function noteRemoteBrowserTabUrl(panelThreadKey: string, tabId: string, url: string, label?: string): void {
  const key = remoteBrowserTabLabelKey(panelThreadKey, tabId);
  if (useRemoteBrowserTabUrls.getState().byTab[key] !== url) {
    useRemoteBrowserTabUrls.setState((state) => ({ byTab: { ...state.byTab, [key]: url } }));
  }
  if (label && useRemoteBrowserTabLabels.getState().byTab[key] !== label) {
    useRemoteBrowserTabLabels.setState((state) => ({ byTab: { ...state.byTab, [key]: label } }));
  }
}

/**
 * Replaces `browser:new` or a closed remote browser tab (`oldTabId`) with `newTabId` in place
 * without leaving zombie surfaces behind in the right panel.
 */
export function replaceRemoteBrowserSurface(
  panelRef: ScopedThreadRef,
  oldTabId: string | null,
  newTabId: string,
): void {
  const store = useRightPanelStore.getState();
  if (oldTabId && oldTabId !== newTabId) {
    store.closeSurface(panelRef, `browser:${oldTabId}`);
  }
  store.openBrowser(panelRef, newTabId);
}

/** The right-panel room of a thread store key (V1ThreadRightPanel rightPanelThreadRef). */
function panelRefOf(threadKey: string) {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadKey));
}

/** Keeps the tab's site label current (a tab that navigates gets a new label in a later cell). */
function noteRemoteBrowserTabLabel(tab: RemoteBrowserTab): void {
  const panelRef = panelRefOf(tab.threadKey);
  const panelKey = scopedThreadKey(panelRef);
  const labelKey = remoteBrowserTabLabelKey(panelKey, tab.tabId);
  if (useRemoteBrowserTabLabels.getState().byTab[labelKey] !== tab.label) {
    useRemoteBrowserTabLabels.setState((state) => ({ byTab: { ...state.byTab, [labelKey]: tab.label } }));
  }
}

/**
 * Adds the tab's Browser surface to its thread's panel in the background: visibility is unchanged and an existing
 * selection is kept; a panel with nothing selected selects it, so opening the panel shows the tab.
 */
function registerRemoteBrowserTab(tab: RemoteBrowserTab): void {
  const panelRef = panelRefOf(tab.threadKey);
  const panelKey = scopedThreadKey(panelRef);
  const surfaceId = `browser:${tab.tabId}` as const;
  useRightPanelStore.setState((state) => {
    const current = selectThreadRightPanelState(state.byThreadKey, panelRef);
    if (current.surfaces.some((surface) => surface.id === surfaceId)) return state;
    const surface = { id: surfaceId, kind: "preview", resourceId: tab.tabId } as RightPanelSurface;
    return {
      byThreadKey: {
        ...state.byThreadKey,
        [panelKey]: {
          ...current,
          surfaces: [...current.surfaces, surface],
          activeSurfaceId: current.activeSurfaceId ?? surfaceId,
        },
      },
    };
  });
}

/**
 * Watches the client's remote threads and opens each Browser tab the active run of their agents uses, once per tab for
 * this app session: a tab the person closed does not come back from a later cell on it. Local threads are left out
 * (their tabs reach this window through the desktop bridge) unless `includeHostThreads` is set: a window without the
 * desktop bridge (hosted web over WS) gets the host's own threads' tabs the same way and shows the host's live view
 * (Track 6A-3). Scans only the lines a view gained since the last look. Returns the unsubscribe.
 */
export function watchRemoteBrowserTabs(
  client: Pick<HostClient, "getSnapshot" | "subscribe">,
  options: { readonly includeHostThreads?: boolean; readonly includeExternalHostTabs?: boolean } = {},
): () => void {
  const includeHostThreads = options.includeHostThreads === true;
  const includeExternalHostTabs = options.includeExternalHostTabs ?? true;
  const seen = new Set<string>();
  const scanned = new Map<string, { readonly runId: string; readonly lines: Lines; readonly length: number }>();
  let lastCards: unknown;
  let lastThreads: unknown;
  const remember = (key: string): boolean => {
    if (seen.has(key)) return false;
    if (seen.size >= MAX_SEEN_TABS) {
      const oldest = seen.values().next().value;
      if (oldest !== undefined) seen.delete(oldest);
    }
    seen.add(key);
    return true;
  };
  const sync = () => {
    const { cards, threads } = client.getSnapshot().state;
    if (cards === lastCards && threads === lastThreads) return;
    lastCards = cards;
    lastThreads = threads;
    const live = new Set<string>();
    // Only a thread held here has lines to read, and streamed text wakes this too: never walk every card.
    for (const threadKey in threads) {
      const view = threads[threadKey];
      const card = cards[threadKey];
      const externalOnly = !card?.machine && !includeHostThreads && includeExternalHostTabs;
      if (!view || !card || (!card.machine && !includeHostThreads && !includeExternalHostTabs) || !card.activeRunId || card.archivedAt !== null || card.fenced) continue;
      live.add(threadKey);
      const before = scanned.get(threadKey);
      const lines = view.lines;
      if (before && before.runId === card.activeRunId && before.lines === lines) continue;
      // Appended lines keep the earlier ones; anything else (a reset, a replay) is read again from the start.
      const appended =
        before !== undefined &&
        before.runId === card.activeRunId &&
        lines.length >= before.length &&
        (before.length === 0 || lines[before.length - 1] === before.lines[before.length - 1]);
      scanned.set(threadKey, { runId: card.activeRunId, lines, length: lines.length });
      for (const tab of tabsInLines(threadKey, card.activeRunId, lines, appended ? before.length : 0)) {
        if (externalOnly && !tab.tabId.startsWith("chrome:")) continue;
        noteRemoteBrowserTabLabel(tab);
        if (remember(threadKey + "\0" + tab.tabId)) registerRemoteBrowserTab(tab);
      }
    }
    for (const threadKey of [...scanned.keys()]) if (!live.has(threadKey)) scanned.delete(threadKey);
  };
  sync();
  return client.subscribe(sync);
}

