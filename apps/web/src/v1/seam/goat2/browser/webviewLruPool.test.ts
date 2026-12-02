// @vitest-environment jsdom
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { afterEach, describe, expect, it } from "vitest";

import {
  acquireBrowserSurface,
  acquireBrowserSurfaceActivity,
  useBrowserSurfaceStore,
} from "../../../browser/browserSurfaceStore";
import { useRightPanelStore } from "../../../rightPanelStore";
import {
  applyPreviewDesktopState,
  type DesktopPreviewOverlay,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} from "../../previewStateStore";
import {
  resetSpaceThumbnailsForTests,
  setSpacePreviewPrivate,
  setSpacePreviewThumbnail,
} from "../preview/spacePreviewModel";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { applyAgentCursorFrame, resetAgentCursorStoreForTests } from "./agentCursorStore";
import { goat2RuntimeTabId } from "./Goat2BrowserHost";
import {
  buildSuspendedWebviewSnapshot,
  isTabAgentAttached,
  MAX_LIVE_WEBVIEWS,
  partitionWebviewLruPool,
  reconcileWebviewLruPool,
  resetWebviewLruPoolForTests,
  restoreSuspendedWebviewTab,
  touchAndReconcileWebviewTab,
  useWebviewLruPoolStore,
  type WebviewLruCandidate,
} from "./webviewLruPool";

const THREAD = "webview-lru-unit";
const ref = rightPanelThreadRef(THREAD);
const threadKey = `${ref.environmentId}:${ref.threadId}`;

const cleanups: Array<() => void> = [];

function makeOverlay(
  url: string,
  title: string,
  patch: Partial<DesktopPreviewOverlay> = {},
): DesktopPreviewOverlay {
  return {
    hasWebContents: true,
    navStatus: { _tag: "Success", url, title },
    canGoBack: false,
    canGoForward: false,
    loading: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    favicon: { dataUrl: "data:image/png;base64,AAAA", pageUrl: url },
    ...patch,
  };
}

function makeCursorSnapshot(
  targetId: string,
  phase: AgentCursorSnapshot["phase"],
  sequence: number,
): AgentCursorSnapshot {
  return {
    identity: {
      environmentId: ref.environmentId,
      runId: "run-1",
      turnId: "turn-1",
      targetId,
      generation: 1,
      sequence,
    },
    phase,
    point: { x: 0.5, y: 0.5 },
    label: "Agent",
  };
}

function seedTab(
  tabId: string,
  url: string,
  title: string,
  overlayPatch: Partial<DesktopPreviewOverlay> = {},
): string {
  openGoat2BrowserTab(ref, tabId, url);
  useRightPanelStore.getState().openBrowser(ref, tabId);
  applyPreviewDesktopState(ref, tabId, makeOverlay(url, title, overlayPatch));
  return goat2RuntimeTabId(ref, tabId);
}

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  const tabIds = Object.keys(readGoat2ThreadBrowser(ref).tabs);
  removeGoat2BrowserTabs(threadKey, tabIds);
  useRightPanelStore.getState().removeThread(ref);
  useBrowserSurfaceStore.setState({ byTabId: {}, activityByTabId: {} });
  resetAgentCursorStoreForTests();
  resetSpaceThumbnailsForTests();
  resetWebviewLruPoolForTests();
});

describe("partitionWebviewLruPool", () => {
  const candidate = (
    runtimeTabId: string,
    lastUsedSeq: number,
    overrides: Partial<WebviewLruCandidate> = {},
  ): WebviewLruCandidate => ({
    runtimeTabId,
    lastUsedSeq,
    isVisible: false,
    isAgentAttached: false,
    isRecording: false,
    hasBackgroundActivity: false,
    isPictureInPicture: false,
    ...overrides,
  });

  it("caps live idle tabs at MAX_LIVE_WEBVIEWS = 3 and evicts oldest LRU idle tabs first", () => {
    expect(MAX_LIVE_WEBVIEWS).toBe(3);
    const result = partitionWebviewLruPool([
      candidate("tab-1", 1),
      candidate("tab-2", 2),
      candidate("tab-3", 3),
      candidate("tab-4", 4),
      candidate("tab-5", 5),
    ]);
    expect(result.protectedRuntimeTabIds).toEqual([]);
    expect(result.keptIdleRuntimeTabIds).toEqual(["tab-5", "tab-4", "tab-3"]);
    expect(result.liveRuntimeTabIds).toEqual(["tab-5", "tab-4", "tab-3"]);
    expect(result.evictedRuntimeTabIds).toEqual(["tab-2", "tab-1"]);
  });

  it("never evicts visible, agent-attached, recording, capture-active, PiP, or restoring tabs even when >3 protected tabs exist", () => {
    const result = partitionWebviewLruPool([
      candidate("visible-tab", 1, { isVisible: true }),
      candidate("agent-tab", 2, { isAgentAttached: true }),
      candidate("recording-tab", 3, { isRecording: true }),
      candidate("capture-tab", 4, { hasBackgroundActivity: true }),
      candidate("pip-tab", 5, { isPictureInPicture: true }),
      candidate("restoring-tab", 6, { isRestoring: true }),
      candidate("idle-recent", 99),
      candidate("idle-older", 50),
    ]);
    expect(result.protectedRuntimeTabIds).toEqual([
      "visible-tab",
      "agent-tab",
      "recording-tab",
      "capture-tab",
      "pip-tab",
      "restoring-tab",
    ]);
    expect(result.keptIdleRuntimeTabIds).toEqual([]);
    expect(result.liveRuntimeTabIds).toHaveLength(6);
    expect(result.evictedRuntimeTabIds).toEqual(["idle-recent", "idle-older"]);
  });

  it("keeps the active tab plus 2 MRU idle tabs when 1 tab is protected", () => {
    const result = partitionWebviewLruPool([
      candidate("idle-oldest", 1),
      candidate("idle-mid", 2),
      candidate("idle-newest", 3),
      candidate("active-tab", 4, { isVisible: true }),
    ]);
    expect(result.protectedRuntimeTabIds).toEqual(["active-tab"]);
    expect(result.keptIdleRuntimeTabIds).toEqual(["idle-newest", "idle-mid"]);
    expect(result.evictedRuntimeTabIds).toEqual(["idle-oldest"]);
  });
});

describe("isTabAgentAttached", () => {
  it("detects controller === agent, active agent cursor, and agentPinnedTabIds", () => {
    const rt = goat2RuntimeTabId(ref, "t1");
    expect(
      isTabAgentAttached({
        threadId: ref.threadId,
        tabId: "t1",
        runtimeTabId: rt,
        desktopOverlay: makeOverlay("https://a.test/", "A", { controller: "agent" }),
        agentCursorsByThreadId: {},
        agentPinnedTabIds: new Set(),
      }),
    ).toBe(true);

    expect(
      isTabAgentAttached({
        threadId: ref.threadId,
        tabId: "t1",
        runtimeTabId: rt,
        desktopOverlay: makeOverlay("https://a.test/", "A", { controller: "none" }),
        agentCursorsByThreadId: {},
        agentPinnedTabIds: new Set([rt]),
      }),
    ).toBe(true);

    applyAgentCursorFrame(ref.threadId, makeCursorSnapshot(rt, "acting", 1));
    expect(
      isTabAgentAttached({
        threadId: ref.threadId,
        tabId: "t1",
        runtimeTabId: rt,
        desktopOverlay: null,
        agentCursorsByThreadId: { [ref.threadId]: { [rt]: makeCursorSnapshot(rt, "acting", 1) } },
        agentPinnedTabIds: new Set(),
      }),
    ).toBe(true);

    // Hidden / yielded cursor does not keep tab attached.
    expect(
      isTabAgentAttached({
        threadId: ref.threadId,
        tabId: "t1",
        runtimeTabId: rt,
        desktopOverlay: null,
        agentCursorsByThreadId: { [ref.threadId]: { [rt]: makeCursorSnapshot(rt, "yielded", 2) } },
        agentPinnedTabIds: new Set(),
      }),
    ).toBe(false);
  });
});

describe("useWebviewLruPoolStore & reconcileWebviewLruPool", () => {
  it("evicts LRU idle tab on >3 tabs, resets back/forward history, captures url/title/favicon/scroll/thumbnail, and redacts private or sensitive thumbnails", () => {
    const rt1 = seedTab("tab-1", "https://docs.example.test/page-1", "Docs Page 1", {
      canGoBack: true,
      canGoForward: true,
    });
    const rt2 = seedTab("tab-2", "https://accounts.example.test/login", "Sign In");
    const rt3 = seedTab("tab-3", "https://app.example.test/private", "Private Tab");
    const rt4 = seedTab("tab-4", "https://news.example.test/latest", "Latest News");

    // Seed thumbnails and scroll offsets.
    setSpacePreviewThumbnail(ref.threadId, "tab-1", "data:image/jpeg;base64,THUMB1");
    useBrowserSurfaceStore.getState().presentContent(rt1, {
      x: 0,
      y: 0,
      width: 800,
      height: 600,
      scale: 1,
      scrollLeft: 24,
      scrollTop: 420,
    });

    // Touch tab-1, tab-2, tab-3, then tab-4 -> tab-1 is LRU and must be evicted.
    touchAndReconcileWebviewTab(rt1);
    touchAndReconcileWebviewTab(rt2);
    touchAndReconcileWebviewTab(rt3);
    expect(useWebviewLruPoolStore.getState().liveTabIds.size).toBe(3);

    const evicted = touchAndReconcileWebviewTab(rt4);
    expect(evicted).toHaveLength(1);
    expect(evicted[0]).toMatchObject({
      runtimeTabId: rt1,
      tabId: "tab-1",
      threadId: ref.threadId,
      url: "https://docs.example.test/page-1",
      title: "Docs Page 1",
      thumbnailDataUrl: "data:image/jpeg;base64,THUMB1",
      isPrivate: false,
      scrollLeft: 24,
      scrollTop: 420,
    });
    expect(useWebviewLruPoolStore.getState().liveTabIds.has(rt1)).toBe(false);
    expect(useWebviewLruPoolStore.getState().liveTabIds.size).toBe(3);
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rt1]).toEqual(evicted[0]);
    // Evicted tab overlay marks hasWebContents: false and resets back/forward history while retaining URL/title.
    expect(readGoat2ThreadBrowser(ref).desktopByTabId["tab-1"]?.hasWebContents).toBe(false);
    expect(readGoat2ThreadBrowser(ref).desktopByTabId["tab-1"]?.canGoBack).toBe(false);
    expect(readGoat2ThreadBrowser(ref).desktopByTabId["tab-1"]?.canGoForward).toBe(false);
    expect(readGoat2ThreadBrowser(ref).tabs["tab-1"]?.url).toBe("https://docs.example.test/page-1");

    // Sensitive URL snapshot always redacts thumbnail and marks isPrivate = true.
    const sensitiveSnapshot = buildSuspendedWebviewSnapshot({
      threadId: ref.threadId,
      tab: readGoat2ThreadBrowser(ref).tabs["tab-2"]!,
      runtimeTabId: rt2,
      desktopOverlay: readGoat2ThreadBrowser(ref).desktopByTabId["tab-2"] ?? null,
      contentPresentation: null,
      thumbnailsByKey: { [`${ref.threadId}\u0000tab-2`]: { dataUrl: "data:image/jpeg;base64,SECRET", capturedAt: 1 } },
      privateByKey: {},
    });
    expect(sensitiveSnapshot.isPrivate).toBe(true);
    expect(sensitiveSnapshot.thumbnailDataUrl).toBeNull();

    // Explicitly private tab redacts thumbnail even on non-sensitive URL.
    setSpacePreviewPrivate(ref.threadId, "tab-3", true);
    const privateSnapshot = buildSuspendedWebviewSnapshot({
      threadId: ref.threadId,
      tab: readGoat2ThreadBrowser(ref).tabs["tab-3"]!,
      runtimeTabId: rt3,
      desktopOverlay: readGoat2ThreadBrowser(ref).desktopByTabId["tab-3"] ?? null,
      contentPresentation: null,
      thumbnailsByKey: { [`${ref.threadId}\u0000tab-3`]: { dataUrl: "data:image/jpeg;base64,PRIVATE", capturedAt: 1 } },
      privateByKey: { [`${ref.threadId}\u0000tab-3`]: true },
    });
    expect(privateSnapshot.isPrivate).toBe(true);
    expect(privateSnapshot.thumbnailDataUrl).toBeNull();
  });

  it("updates MRU order deterministically on touch and evicts the new LRU idle tab on restore", () => {
    const rt1 = seedTab("tab-1", "https://one.test/", "One");
    const rt2 = seedTab("tab-2", "https://two.test/", "Two");
    const rt3 = seedTab("tab-3", "https://three.test/", "Three");
    const rt4 = seedTab("tab-4", "https://four.test/", "Four");

    touchAndReconcileWebviewTab(rt1);
    touchAndReconcileWebviewTab(rt2);
    touchAndReconcileWebviewTab(rt3);
    // Re-touch tab-1 so tab-2 becomes the LRU idle tab!
    touchAndReconcileWebviewTab(rt1);
    const seq = useWebviewLruPoolStore.getState().lastUsedSeqByTabId;
    expect(seq[rt1]!).toBeGreaterThan(seq[rt3]!);
    expect(seq[rt3]!).toBeGreaterThan(seq[rt2]!);

    const evictedOnFourth = touchAndReconcileWebviewTab(rt4);
    expect(evictedOnFourth.map((s) => s.runtimeTabId)).toEqual([rt2]);
    expect(useWebviewLruPoolStore.getState().liveTabIds).toEqual(new Set([rt1, rt3, rt4]));

    // Restoring tab-2 promotes it to live, puts snapshot into restoringByRuntimeTabId, and evicts tab-3 (next LRU).
    const evictedOnRestore = restoreSuspendedWebviewTab(rt2);
    expect(evictedOnRestore.map((s) => s.runtimeTabId)).toEqual([rt3]);
    expect(useWebviewLruPoolStore.getState().liveTabIds).toEqual(new Set([rt1, rt4, rt2]));
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rt2]).toBeUndefined();
    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rt2]?.url).toBe("https://two.test/");

    // Clearing restoring removes restore metadata once guest attaches.
    useWebviewLruPoolStore.getState().clearRestoring(rt2);
    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rt2]).toBeUndefined();
  });

  it("never evicts agent-attached, capture-active, or visible tabs and keeps agent-pinned tabs pinned across transient controller === human events", () => {
    const rtAgent = seedTab("tab-agent", "https://agent.test/", "Agent", { controller: "agent" });
    const rtCursor = seedTab("tab-cursor", "https://cursor.test/", "Cursor");
    const rtPinned = seedTab("tab-pinned", "https://pinned.test/", "Pinned");
    const rtCapture = seedTab("tab-capture", "https://capture.test/", "Capture");
    const rtVisible = seedTab("tab-visible", "https://visible.test/", "Visible");
    const rtIdle = seedTab("tab-idle", "https://idle.test/", "Idle");

    applyAgentCursorFrame(ref.threadId, makeCursorSnapshot(rtCursor, "moving", 1));
    const releaseActivity = acquireBrowserSurfaceActivity(rtCapture);
    cleanups.push(releaseActivity);
    const lease = acquireBrowserSurface(rtVisible);
    lease.present({ x: 0, y: 0, width: 800, height: 600 }, true);
    cleanups.push(() => lease.release());

    touchAndReconcileWebviewTab(rtAgent);
    touchAndReconcileWebviewTab(rtCursor);
    touchAndReconcileWebviewTab(rtPinned, { pinAgent: true });
    touchAndReconcileWebviewTab(rtCapture);
    touchAndReconcileWebviewTab(rtVisible);
    // All 5 protected tabs stay live simultaneously.
    expect(useWebviewLruPoolStore.getState().liveTabIds).toEqual(
      new Set([rtAgent, rtCursor, rtPinned, rtCapture, rtVisible]),
    );

    // Touching an idle tab when 5 protected tabs are live immediately evicts the idle tab and spares all 5 protected tabs.
    const evicted = touchAndReconcileWebviewTab(rtIdle);
    expect(evicted.map((s) => s.runtimeTabId)).toEqual([rtIdle]);
    expect(useWebviewLruPoolStore.getState().liveTabIds).toEqual(
      new Set([rtAgent, rtCursor, rtPinned, rtCapture, rtVisible]),
    );

    // Transient controller === "human" (from a mouse click/scroll/keypress inside the guest) followed by "none"
    // must NEVER unpin or evict an agent-opened tab!
    applyPreviewDesktopState(ref, "tab-pinned", makeOverlay("https://pinned.test/", "Pinned", { controller: "human" }));
    expect(reconcileWebviewLruPool()).toEqual([]);
    expect(useWebviewLruPoolStore.getState().agentPinnedTabIds.has(rtPinned)).toBe(true);
    expect(useWebviewLruPoolStore.getState().liveTabIds.has(rtPinned)).toBe(true);

    applyPreviewDesktopState(ref, "tab-pinned", makeOverlay("https://pinned.test/", "Pinned", { controller: "none" }));
    expect(reconcileWebviewLruPool()).toEqual([]);
    expect(useWebviewLruPoolStore.getState().agentPinnedTabIds.has(rtPinned)).toBe(true);
    expect(useWebviewLruPoolStore.getState().liveTabIds.has(rtPinned)).toBe(true);

    // Explicit tab close (forgetTabs) releases the pin and live membership.
    useWebviewLruPoolStore.getState().forgetTabs([rtPinned]);
    expect(useWebviewLruPoolStore.getState().agentPinnedTabIds.has(rtPinned)).toBe(false);
    expect(useWebviewLruPoolStore.getState().liveTabIds.has(rtPinned)).toBe(false);
  });

  it("protects restoring tabs from immediate re-eviction even when >=3 protected agent tabs are live", () => {
    const rtAgent1 = seedTab("agent-1", "https://agent1.test/", "Agent 1");
    const rtAgent2 = seedTab("agent-2", "https://agent2.test/", "Agent 2");
    const rtAgent3 = seedTab("agent-3", "https://agent3.test/", "Agent 3");
    const rtUser = seedTab("user-tab", "https://user.test/", "User Tab");

    touchAndReconcileWebviewTab(rtAgent1, { pinAgent: true });
    touchAndReconcileWebviewTab(rtAgent2, { pinAgent: true });
    touchAndReconcileWebviewTab(rtAgent3, { pinAgent: true });

    // Opening user tab when 3 protected agent tabs are live suspends the idle user tab.
    const evicted = touchAndReconcileWebviewTab(rtUser);
    expect(evicted.map((s) => s.runtimeTabId)).toEqual([rtUser]);
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rtUser]).toBeDefined();

    // Explicitly restoring the suspended user tab keeps it live in restoring state rather than re-evicting it.
    const evictedOnRestore = restoreSuspendedWebviewTab(rtUser);
    expect(evictedOnRestore).toEqual([]);
    expect(useWebviewLruPoolStore.getState().liveTabIds.has(rtUser)).toBe(true);
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rtUser]).toBeUndefined();
    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rtUser]?.url).toBe("https://user.test/");
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rtUser]).toBe(1);
  });

  it("increments mountGenerationByTabId only on suspended->restoring or overrideUrl, never during normal live touches", () => {
    const rt1 = seedTab("gen-1", "https://gen1.test/", "Gen 1");
    const rt2 = seedTab("gen-2", "https://gen2.test/", "Gen 2");
    const rt3 = seedTab("gen-3", "https://gen3.test/", "Gen 3");
    const rt4 = seedTab("gen-4", "https://gen4.test/", "Gen 4");

    touchAndReconcileWebviewTab(rt1);
    touchAndReconcileWebviewTab(rt2);
    touchAndReconcileWebviewTab(rt3);
    // Repeated touches on live tabs never bump mount generation.
    touchAndReconcileWebviewTab(rt1);
    touchAndReconcileWebviewTab(rt2);
    touchAndReconcileWebviewTab(rt3);
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rt1]).toBeUndefined();

    // Evict rt1, then restore it -> generation bumps to 1.
    touchAndReconcileWebviewTab(rt4);
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rt1]).toBeDefined();
    restoreSuspendedWebviewTab(rt1);
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rt1]).toBe(1);

    // Override URL while restoring -> generation bumps to 2, updates restoring URL, and clears stale metadata.
    useWebviewLruPoolStore.setState((state) => ({
      restoringByRuntimeTabId: {
        ...state.restoringByRuntimeTabId,
        [rt1]: {
          ...state.restoringByRuntimeTabId[rt1]!,
          title: "Old Title",
          thumbnailDataUrl: "data:image/jpeg;base64,old",
          scrollLeft: 30,
          scrollTop: 420,
          isPrivate: false,
        },
      },
    }));
    restoreSuspendedWebviewTab(rt1, { overrideUrl: "https://auth.example.test/login" });
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rt1]).toBe(2);
    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rt1]).toMatchObject({
      url: "https://auth.example.test/login",
      title: null,
      favicon: null,
      thumbnailDataUrl: null,
      isPrivate: true,
      scrollLeft: 0,
      scrollTop: 0,
    });

    // Closing the tab clears its mount generation entry.
    useWebviewLruPoolStore.getState().forgetTabs([rt1]);
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rt1]).toBeUndefined();
  });
});
