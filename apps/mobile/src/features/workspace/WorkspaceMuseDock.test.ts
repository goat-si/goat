import { describe, expect, it, vi } from "vite-plus/test";

import {
  dismissMobileDemoInboxItem,
  getMobilePreviewDemoState,
  parseDemoDeepLink,
  setMobilePreviewDemoState,
} from "../showcase/mobilePreviewDemo";
import { NAVIGATION_TAB_ORDER, resolveNavigationTabOrder } from "./navigation-tab-order";
import {
  initialWorkspaceTabsState,
  museDockBottomClearance,
  workspaceTabsReducer,
} from "./workspace-tabs-state";

describe("GOAT 2 Muse dock and 4-tab shell", () => {
  it("defaults to the Bots tab and exposes Bots, Threads, Inbox, Library in order", () => {
    expect(NAVIGATION_TAB_ORDER).toEqual(["bots", "threads", "inbox", "library"]);
    const initial = initialWorkspaceTabsState();
    expect(initial.selectedTab).toBe("bots");
    // Old v1 saved tab orders migrate cleanly to the 4 GOAT 2 tabs
    expect(resolveNavigationTabOrder(["threads", "pullRequests", "usage"])).toEqual([
      "threads",
      "bots",
      "inbox",
      "library",
    ]);
  });

  it("computes larger bottom clearance when the Muse composer row is shown", () => {
    const withComposer = museDockBottomClearance({ bottomInset: 34, showsComposer: true });
    const tabsOnly = museDockBottomClearance({ bottomInset: 34, showsComposer: false });
    expect(withComposer).toBeGreaterThan(tabsOnly);
    expect(tabsOnly).toBe(34 + 74 + 12);
    expect(withComposer).toBe(34 + 124 + 12);
  });

  it("tracks tab switching across all four GOAT 2 tabs without losing Threads search state", () => {
    let state = initialWorkspaceTabsState("threads");
    state = workspaceTabsReducer(state, { type: "search" });
    state = workspaceTabsReducer(state, { type: "query", query: "pen" });
    state = workspaceTabsReducer(state, { type: "select", tab: "inbox" });
    expect(state.selectedTab).toBe("inbox");
    state = workspaceTabsReducer(state, { type: "select", tab: "library" });
    expect(state.selectedTab).toBe("library");
    state = workspaceTabsReducer(state, { type: "select", tab: "bots" });
    expect(state.selectedTab).toBe("bots");
    state = workspaceTabsReducer(state, { type: "select", tab: "threads" });
    expect(state.tabs.threads.query).toBe("pen");
  });

  it("fails closed outside dev/showcase and parses demo deep links in dev mode", () => {
    expect(parseDemoDeepLink("goat2-dev://demo?tab=inbox")).toBeNull();
    vi.stubGlobal("__DEV__", true);
    try {
      expect(parseDemoDeepLink("goat2-dev://demo?tab=inbox")).toEqual({
        tab: "inbox",
        empty: false,
        accountMenuOpen: false,
        librarySegment: undefined,
      });
      expect(parseDemoDeepLink("goat2-dev://demo?tab=library&segment=files")).toEqual({
        tab: "library",
        empty: false,
        accountMenuOpen: false,
        librarySegment: "files",
      });
      expect(parseDemoDeepLink("goat2-dev://demo?tab=bots&menu=1")).toEqual({
        tab: "bots",
        empty: false,
        accountMenuOpen: true,
        librarySegment: undefined,
      });
      expect(parseDemoDeepLink("goat2-dev://demo?reset=1")).toEqual({ reset: true });
      expect(parseDemoDeepLink("goat2-dev://threads/env/123")).toBeNull();

      setMobilePreviewDemoState({});
      const before = getMobilePreviewDemoState();
      expect(before.enabled).toBe(true);
      expect(before.inbox.length).toBeGreaterThanOrEqual(3);
      const firstId = before.inbox[0]?.id;
      expect(firstId).toBeDefined();
      if (firstId) dismissMobileDemoInboxItem(firstId);
      expect(getMobilePreviewDemoState().inbox.length).toBe(before.inbox.length - 1);

      setMobilePreviewDemoState(null);
      expect(getMobilePreviewDemoState().enabled).toBe(false);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
