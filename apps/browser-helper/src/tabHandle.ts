import { isHumanTakeoverActive } from "./liveControl.ts";
import {
  LOG_BUFFER_LIMIT,
  redactText,
  redactUrl,
  type AgentTabSummary,
  type LogEntry,
  type LogKind,
  type ScreenTabOutcome,
  type TabNavPhase,
} from "./observation.ts";
import type { PageDialogHandle, PageLike } from "./pageAdapter.ts";
import { refused, type LiveTabHandle } from "./tabActions.ts";
import type { TabEmulationState } from "./tabExtraActions.ts";
import { readDocIdentity, readNavigationHistory, type TabGuardStore } from "./tabGuards.ts";
import { maybeEmitTabFavicon } from "./tabFavicon.ts";
import { scrubPopupUrl } from "./tabPopups.ts";

export interface ManagedTabRecord {
  readonly tabId: string;
  readonly threadKey: string;
  readonly generation: number;
  readonly page: PageLike;
  surfaceGeneration: number;
  navPhase: TabNavPhase;
  lastUrl: string;
  lastTitle: string;
  history: string[];
  historyIndex: number;
  navigatingByHelper: boolean;
  kept: boolean;
  keptAt: number;
  keptReason: string | undefined;
  pendingDialog: PageDialogHandle | null;
  readonly logs: LogEntry[];
  nextLogSeq: number;
  droppedLogs: number;
  lastUsedAt: number;
  closed: boolean;
  isPopup?: boolean;
  openerTabId?: string;
  adopted?: boolean;
  opChain: Promise<void>;
  /** What the agent emulates on the tab now (emulate op); reset when the cell ends. */
  emulation?: TabEmulationState | null;
  /** The throwaway context of an incognito tab, closed with the tab. */
  ephemeralContext?: { close(): Promise<void> };
}

export async function buildManagedTabSummary(
  tab: ManagedTabRecord,
  guards: TabGuardStore,
): Promise<AgentTabSummary> {
  const rawUrl = tab.page.isClosed() ? tab.lastUrl : tab.page.url() || tab.lastUrl;
  const rawTitle =
    tab.page.isClosed() || tab.pendingDialog !== null
      ? tab.lastTitle
      : await tab.page.title().catch(() => tab.lastTitle);
  tab.lastUrl = rawUrl;
  tab.lastTitle = rawTitle;
  await maybeEmitTabFavicon(tab.tabId, tab.page);
  return {
    tabId: tab.tabId,
    url: tab.isPopup ? scrubPopupUrl(rawUrl) : redactUrl(rawUrl),
    title: redactText(rawTitle),
    loading: tab.navPhase === "loading",
    canGoBack: tab.historyIndex > 0,
    canGoForward: tab.historyIndex < tab.history.length - 1,
    controller: isHumanTakeoverActive(tab.page) ? "human" : guards.controllerOf(tab.tabId),
    navPhase: tab.navPhase,
    surfaceGeneration: tab.surfaceGeneration,
    kept: tab.kept,
    ...(tab.keptReason !== undefined ? { keptReason: tab.keptReason } : {}),
    ...(tab.isPopup ? { isPopup: true, adopted: tab.adopted === true } : {}),
    ...(tab.openerTabId !== undefined ? { openerTabId: tab.openerTabId } : {}),
  };
}

export async function selectOwnedManagedTab(input: {
  readonly tabs: Iterable<ManagedTabRecord>;
  readonly threadKey: string;
  readonly request: Readonly<Record<string, unknown>>;
  readonly wallNow: () => number;
  readonly buildSummary: (tab: ManagedTabRecord) => Promise<AgentTabSummary>;
}): Promise<ScreenTabOutcome> {
  const { tabs, threadKey, request, wallNow, buildSummary } = input;
  const tabId = request["tabId"];
  const url = request["url"];
  if ((tabId !== undefined && typeof tabId !== "string") || (url !== undefined && typeof url !== "string")) {
    return refused("params_not_allowed");
  }
  const wantTabId = typeof tabId === "string" && tabId.length > 0 ? tabId : undefined;
  const wantUrl = typeof url === "string" && url.length > 0 ? url : undefined;
  if (!wantTabId && !wantUrl) return refused("params_not_allowed");
  const owned = [...tabs].filter((t) => t.threadKey === threadKey && !t.closed && !t.page.isClosed());
  let chosen: { readonly tab: ManagedTabRecord; readonly summary: AgentTabSummary } | undefined;
  if (wantTabId !== undefined) {
    const candidate = owned.find((t) => t.tabId === wantTabId);
    if (candidate) {
      const summary = await buildSummary(candidate);
      if (wantUrl === undefined || summary.url === wantUrl || summary.url.includes(wantUrl)) {
        chosen = { tab: candidate, summary };
      }
    }
  } else if (wantUrl !== undefined) {
    let partial: { readonly tab: ManagedTabRecord; readonly summary: AgentTabSummary } | undefined;
    for (const candidate of owned) {
      const summary = await buildSummary(candidate);
      if (summary.url === wantUrl) {
        chosen = { tab: candidate, summary };
        break;
      }
      if (!partial && summary.url.includes(wantUrl)) partial = { tab: candidate, summary };
    }
    chosen ??= partial;
  }
  if (!chosen) return refused("tab_closed");
  if (chosen.tab.isPopup) chosen.tab.adopted = true;
  chosen.tab.lastUsedAt = wallNow();
  return {
    kind: "ok",
    tabRef: { threadId: threadKey, tabId: chosen.tab.tabId, generation: chosen.tab.generation },
    value: { owner: threadKey, url: chosen.summary.url, title: chosen.summary.title },
  };
}

export function createLiveTabHandle(input: {
  readonly tab: ManagedTabRecord;
  readonly wallNow: () => number;
  readonly guards: TabGuardStore;
  readonly allowLoopbackEgress: boolean;
  readonly buildSummary: (tab: ManagedTabRecord) => Promise<AgentTabSummary>;
}): LiveTabHandle {
  const { tab, wallNow, guards, allowLoopbackEgress, buildSummary } = input;
  return {
    ref: { threadId: tab.threadKey, tabId: tab.tabId, generation: tab.generation },
    page: tab.page,
    allowLoopbackEgress,
    guards,
    emulation: {
      get current() { return tab.emulation ?? null; },
      set current(next) { tab.emulation = next; },
    },
    bumpSurfaceGeneration() { tab.surfaceGeneration += 1; },
    get surfaceGeneration() { return tab.surfaceGeneration; },
    get navPhase() { return tab.navPhase; },
    get canGoBack() { return tab.historyIndex > 0; },
    get canGoForward() { return tab.historyIndex < tab.history.length - 1; },
    get kept() { return tab.kept; },
    get keptReason() { return tab.keptReason; },
    get pendingDialog() { return tab.pendingDialog; },
    get lastTitle() { return tab.lastTitle; },
    get logs() { return tab.logs; },
    get droppedLogs() { return tab.droppedLogs; },
    touch() { tab.lastUsedAt = wallNow(); },
    setNavState(phase, url, title) {
      tab.navPhase = phase;
      tab.navigatingByHelper = phase === "loading";
      if (url !== undefined) tab.lastUrl = url;
      if (title !== undefined) tab.lastTitle = title;
    },
    recordNavigation(url) {
      tab.surfaceGeneration += 1;
      tab.history = tab.history.slice(0, tab.historyIndex + 1);
      tab.history.push(url);
      if (tab.history.length > 512) tab.history.shift();
      tab.historyIndex = tab.history.length - 1;
    },
    stepHistory(direction, url) {
      tab.surfaceGeneration += 1;
      if (direction === "back" && tab.historyIndex > 0) tab.historyIndex -= 1;
      else if (direction === "forward" && tab.historyIndex < tab.history.length - 1) tab.historyIndex += 1;
      tab.history[tab.historyIndex] = url;
    },
    setKept(reason) {
      tab.kept = true;
      tab.keptAt = wallNow();
      tab.keptReason = reason;
    },
    clearPendingDialog() { tab.pendingDialog = null; },
    getSummary: () => buildSummary(tab),
  };
}

export function wireManagedTabPageEvents(input: {
  readonly tab: ManagedTabRecord;
  readonly wallNow: () => number;
  readonly guards: TabGuardStore;
  readonly onPageClosed: (tab: ManagedTabRecord) => void;
}): void {
  const { tab, wallNow, guards, onPageClosed } = input;
  const pushLog = (kind: LogKind, text: string, network?: LogEntry["network"]): void => {
    const entry: LogEntry = {
      seq: tab.nextLogSeq,
      timestamp: wallNow(),
      kind,
      text,
      ...(network ? { network } : {}),
    };
    tab.nextLogSeq += 1;
    tab.logs.push(entry);
    if (tab.logs.length > LOG_BUFFER_LIMIT) {
      tab.logs.shift();
      tab.droppedLogs += 1;
    }
  };
  tab.page.onConsole((kind, text) => {
    pushLog(kind, text);
  });
  tab.page.onPageError((message) => {
    pushLog("exception", message);
  });
  tab.page.onRequestFailed((info) => {
    pushLog("network_failed", info.failureText, {
      method: info.method,
      url: info.url,
      ...(info.status !== undefined ? { status: info.status } : {}),
    });
  });
  tab.page.onDialog((dialog) => {
    tab.pendingDialog = dialog;
  });
  tab.page.onMainFrameNavigated((url) => {
    if (guards.hasHistoryFence(tab.tabId)) {
      void readDocIdentity(tab.page).then((doc) => guards.learnFilledEntry(tab.tabId, doc)).catch(() => undefined);
    }
    if (tab.navigatingByHelper) return;
    tab.lastUrl = url;
    tab.surfaceGeneration += 1;
    const current = tab.history[tab.historyIndex];
    if (current !== url) {
      tab.history = tab.history.slice(0, tab.historyIndex + 1);
      tab.history.push(url);
      if (tab.history.length > 512) tab.history.shift();
      tab.historyIndex = tab.history.length - 1;
    }
  });
  tab.page.onDocumentReplaced?.(() => {
    const fenced = guards.hasHistoryFence(tab.tabId);
    guards.onDocumentReplaced(tab.tabId, { forceCrossDoc: true });
    if (fenced) {
      void readNavigationHistory(tab.page).then((history) => {
        if (history) guards.fenceEntriesLeftBehind(tab.tabId, history);
      }).catch(() => undefined);
    }
  });
  tab.page.onClose(() => {
    if (!tab.closed) {
      onPageClosed(tab);
    }
  });
}
