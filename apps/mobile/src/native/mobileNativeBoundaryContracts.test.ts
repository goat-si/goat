import type { NavigationState, ParamListBase, StackNavigationState } from "@react-navigation/native";
import { describe, expect, it } from "vite-plus/test";

import {
  acknowledgeComposerNativeEvent,
  assumeComposerControlledState,
  isComposerNativeEcho,
  pruneAcknowledgedComposerNativeEvents,
  resolveComposerControlledEventCount,
} from "./composerEditorRevision";
import {
  collapsedSplitTransition,
  nativeStackPopAction,
  nativeWorkspacePopAction,
  projectWorkspaceStack,
  reconcileStackScreens,
  type CollapsedSplitColumn,
} from "./workspace-stack-projection";
import {
  deriveAdaptiveViewport,
  deriveDetailFrame,
  deriveFoldWorkspaceBand,
  deriveHingeSafeContentPlacement,
  normalizeFoldFeature,
} from "../lib/adaptive-viewport";
import { deriveDeviceType } from "../lib/device-type";
import { alignListPaneToHinge, deriveLayout, deriveWorkspacePaneLayout } from "../lib/layout";
import type { NativeLayoutMetrics } from "../lib/reserved-regions";
import {
  androidWorkspaceSettingsOpen,
  androidWorkspaceTabFromNavigationState,
  androidWorkspaceTabNavigationState,
} from "../features/workspace/android-workspace-tabs";
import {
  NATIVE_WORKSPACE_TAB_SLOTS,
  initialWorkspaceTabsState,
  museDockBottomClearance,
  resolveWorkspaceChrome,
  resolveWorkspaceTabBottomClearance,
  workspaceDockBottomClearance,
  workspaceSearchBottomClearance,
  workspaceTabForNativeSlot,
  workspaceTabsReducer,
  type WorkspaceTab,
} from "../features/workspace/workspace-tabs-state";

function makeStackState(
  routes: StackNavigationState<ParamListBase>["routes"],
  index = routes.length - 1,
): StackNavigationState<ParamListBase> {
  return {
    key: "root-stack",
    type: "stack",
    stale: false,
    index,
    routeNames: ["Home", "Thread", "ThreadFiles", "Settings", "SettingsEnvironments"],
    routes,
    preloadedRoutes: [],
  };
}

function makeMetrics(overrides: Partial<NativeLayoutMetrics>): NativeLayoutMetrics {
  return {
    width: 1024,
    height: 1366,
    horizontalSizeClass: "regular",
    safeArea: { top: 24, bottom: 20, left: 0, right: 0 },
    verticalBarEdge: "none",
    hasHinge: false,
    reservedRegions: [],
    ...overrides,
  };
}

describe("MNB-04: coordinate-frame separation across phone, iPad, foldable, and Duo", () => {
  const viewportCases = [
    { name: "iPhone compact", platform: "ios", isPad: false, width: 393, height: 852, safeArea: { top: 59, bottom: 34, left: 0, right: 0 } },
    { name: "iPad Slide Over 320pt", platform: "ios", isPad: true, width: 320, height: 1024, safeArea: { top: 24, bottom: 20, left: 0, right: 0 } },
    { name: "iPad narrow 1/3 split", platform: "ios", isPad: true, width: 438, height: 1024, safeArea: { top: 24, bottom: 20, left: 0, right: 0 } },
    { name: "iPad portrait split", platform: "ios", isPad: true, width: 768, height: 1024, safeArea: { top: 24, bottom: 20, left: 0, right: 0 } },
    { name: "iPad 13-inch landscape", platform: "ios", isPad: true, width: 1366, height: 1024, safeArea: { top: 24, bottom: 20, left: 0, right: 0 } },
    { name: "Android phone", platform: "android", isPad: false, width: 412, height: 915, safeArea: { top: 32, bottom: 24, left: 0, right: 0 } },
    { name: "Android compact foldable", platform: "android", isPad: false, width: 690, height: 829, safeArea: { top: 24, bottom: 16, left: 0, right: 0 } },
    { name: "Android large tablet", platform: "android", isPad: false, width: 1280, height: 800, safeArea: { top: 24, bottom: 16, left: 0, right: 0 } },
  ] as const;

  it("produces finite, non-negative, in-bounds safe/detail/pane frames for every device width", () => {
    for (const c of viewportCases) {
      const viewport = deriveAdaptiveViewport({
        width: c.width,
        height: c.height,
        platform: c.platform,
        isPad: c.isPad,
        safeArea: c.safeArea,
        nativeWorkspace: c.platform === "ios" && c.isPad && c.width >= 768,
      });

      expect(viewport.safeFrame.x, c.name).toBeGreaterThanOrEqual(0);
      expect(viewport.safeFrame.y, c.name).toBeGreaterThanOrEqual(0);
      expect(viewport.safeFrame.width, c.name).toBeGreaterThanOrEqual(0);
      expect(viewport.safeFrame.x + viewport.safeFrame.width, c.name).toBeLessThanOrEqual(c.width);
      expect(viewport.safeFrame.y + viewport.safeFrame.height, c.name).toBeLessThanOrEqual(c.height);

      for (const sidebarVisible of [true, false]) {
        const detail = deriveDetailFrame({ viewport, sidebarVisible });
        expect(detail.x, `${c.name} sidebar=${sidebarVisible}`).toBeGreaterThanOrEqual(0);
        expect(detail.y, `${c.name} sidebar=${sidebarVisible}`).toBeGreaterThanOrEqual(0);
        expect(detail.width, `${c.name} sidebar=${sidebarVisible}`).toBeGreaterThanOrEqual(0);
        expect(detail.height, `${c.name} sidebar=${sidebarVisible}`).toBeGreaterThanOrEqual(0);
        expect(detail.x + detail.width, `${c.name} sidebar=${sidebarVisible}`).toBeLessThanOrEqual(c.width);
        expect(detail.y + detail.height, `${c.name} sidebar=${sidebarVisible}`).toBeLessThanOrEqual(c.height);
      }

      const panes = deriveWorkspacePaneLayout({
        layout: viewport.layout,
        viewportWidth: c.width,
        primarySidebarPreferredVisible: true,
        auxiliaryPanePreferredVisible: true,
      });
      expect(panes.contentPaneWidth, c.name).toBeGreaterThanOrEqual(0);
      expect(panes.contentPaneWidth, c.name).toBeLessThanOrEqual(c.width);
      if (viewport.layout.listPaneWidth !== null) {
        expect(viewport.layout.listPaneWidth, c.name).toBeGreaterThan(0);
        expect(viewport.layout.listPaneWidth, c.name).toBeLessThan(c.width);
      }
    }
  });

  it("separates window coordinates from column coordinates and rejects stale rotated folds", () => {
    // Late AndroidHingeObserver payload measured for pre-rotation window (width mismatch > 2dp) must be dropped.
    const staleFold = normalizeFoldFeature(
      {
        bounds: { x: 400, y: 0, width: 12, height: 800 },
        axis: "vertical",
        state: "half-opened",
        isSeparating: true,
        occlusionType: "none",
        windowWidth: 812,
        windowHeight: 800,
      },
      { width: 690, height: 829 },
    );
    expect(staleFold).toBeNull();

    // Valid book-posture vertical hinge aligns Android rail + list strictly before hinge.x in root window space.
    const hinge = normalizeFoldFeature(
      {
        bounds: { x: 360, y: 0, width: 16, height: 829 },
        axis: "vertical",
        state: "half-opened",
        isSeparating: true,
        occlusionType: "none",
        windowWidth: 740,
        windowHeight: 829,
      },
      { width: 740, height: 829 },
    );
    expect(hinge).not.toBeNull();
    const base = deriveLayout({
      width: 740,
      height: 829,
      platform: "android",
      leadingWidth: 52,
    });
    const aligned = alignListPaneToHinge({
      layout: base,
      hinge: { x: hinge!.bounds.x, width: hinge!.bounds.width },
      viewportWidth: 740,
      leadingWidth: 52,
      minSidebarWidth: 204,
    });
    expect(52 + (aligned.listPaneWidth ?? 0)).toBe(360);
    expect(aligned.listPaneGap).toBe(16);

    // When the list hides on a spanned dual-screen window, detail content anchors strictly off the hinge.
    const placement = deriveHingeSafeContentPlacement({
      contentStart: 0,
      contentEnd: 1114,
      hinge: { x: 540, y: 0, width: 34, height: 720 },
    });
    expect(placement).toEqual({ width: 540, anchorEnd: true });

    // Horizontal tabletop fold isolates workspace band into one half without negative safe insets.
    const tabletop = deriveAdaptiveViewport({
      width: 800,
      height: 700,
      platform: "android",
      safeArea: { top: 24, bottom: 16, left: 0, right: 0 },
      fold: normalizeFoldFeature(
        {
          bounds: { x: 0, y: 340, width: 800, height: 20 },
          axis: "horizontal",
          state: "half-opened",
          isSeparating: true,
          occlusionType: "none",
        },
        { width: 800, height: 700 },
      ),
    });
    const band = deriveFoldWorkspaceBand(tabletop);
    expect(band).not.toBeNull();
    expect(band!.paddingTop).toBeGreaterThanOrEqual(0);
    expect(band!.paddingBottom).toBeGreaterThan(340);
    expect(band!.safeTop).toBeGreaterThanOrEqual(0);
    expect(band!.safeBottom).toBeGreaterThanOrEqual(0);
  });
});

describe("MNB-05: mutually exclusive TabBar vs Rail vs MuseDock across every device mode", () => {
  function countActivePrimaryChrome(chrome: ReturnType<typeof resolveWorkspaceChrome>) {
    // NativeTabs SidebarTabBar and Root SidebarTabBar must never both mount at the same time.
    expect(chrome.showsNativeTabsSidebarBar && chrome.showsRootSidebarBar).toBe(false);
    const surfaces = [
      chrome.usesMuseDock ? "museDock" : null,
      chrome.showsNativeTabsSidebarBar || chrome.showsRootSidebarBar ? "sidebarTabBar" : null,
      chrome.systemTabBar ? "systemTabBar" : null,
      chrome.androidRail ? "androidRail" : null,
    ].filter((entry): entry is string => entry !== null);
    return surfaces;
  }

  it("enforces exactly one active primary navigation surface across Phone, iPad, Android Rail, and Duo", () => {
    const scenarios = [
      {
        name: "iPhone compact",
        platform: "ios",
        isPad: false,
        width: 393,
        height: 852,
        nativeWorkspace: false,
        nativeMetrics: null,
        selectedTab: "threads" as WorkspaceTab,
        expectedSurface: "museDock",
      },
      {
        name: "iPad Native Split",
        platform: "ios",
        isPad: true,
        width: 1024,
        height: 1366,
        nativeWorkspace: true,
        nativeMetrics: makeMetrics({ width: 1024, height: 1366 }),
        selectedTab: "threads" as WorkspaceTab,
        expectedSurface: "sidebarTabBar",
      },
      {
        name: "iPad JS Split",
        platform: "ios",
        isPad: true,
        width: 1024,
        height: 1366,
        nativeWorkspace: false,
        nativeMetrics: null,
        selectedTab: "threads" as WorkspaceTab,
        expectedSurface: "sidebarTabBar",
      },
      {
        name: "iPad narrow Slide Over 320pt",
        platform: "ios",
        isPad: true,
        width: 320,
        height: 1024,
        nativeWorkspace: false,
        nativeMetrics: null,
        selectedTab: "threads" as WorkspaceTab,
        expectedSurface: "sidebarTabBar",
      },
      {
        name: "Android phone",
        platform: "android",
        isPad: false,
        width: 412,
        height: 915,
        nativeWorkspace: false,
        nativeMetrics: null,
        selectedTab: "bots" as WorkspaceTab,
        expectedSurface: "museDock",
      },
      {
        name: "Android unfolded foldable Rail",
        platform: "android",
        isPad: false,
        width: 690,
        height: 829,
        nativeWorkspace: false,
        nativeMetrics: null,
        selectedTab: "threads" as WorkspaceTab,
        expectedSurface: "androidRail",
      },
      {
        name: "Android large tablet Rail",
        platform: "android",
        isPad: false,
        width: 1280,
        height: 800,
        nativeWorkspace: false,
        nativeMetrics: null,
        selectedTab: "inbox" as WorkspaceTab,
        expectedSurface: "androidRail",
      },
      {
        name: "Duo unfolded portrait (columns tab)",
        platform: "ios",
        isPad: false,
        width: 720,
        height: 960,
        nativeWorkspace: true,
        nativeMetrics: makeMetrics({
          width: 720,
          height: 960,
          hasHinge: true,
          verticalBarEdge: "none",
        }),
        selectedTab: "threads" as WorkspaceTab,
        expectedSurface: "sidebarTabBar",
      },
      {
        name: "Duo unfolded portrait (page tab: inbox)",
        platform: "ios",
        isPad: false,
        width: 720,
        height: 960,
        nativeWorkspace: true,
        nativeMetrics: makeMetrics({
          width: 720,
          height: 960,
          hasHinge: true,
          verticalBarEdge: "none",
        }),
        selectedTab: "inbox" as WorkspaceTab,
        expectedSurface: "sidebarTabBar",
      },
      {
        name: "Duo unfolded landscape (system rail)",
        platform: "ios",
        isPad: false,
        width: 960,
        height: 720,
        nativeWorkspace: true,
        nativeMetrics: makeMetrics({
          width: 960,
          height: 720,
          hasHinge: true,
          verticalBarEdge: "left",
        }),
        selectedTab: "threads" as WorkspaceTab,
        expectedSurface: "systemTabBar",
      },
    ];

    for (const scenario of scenarios) {
      const viewport = deriveAdaptiveViewport({
        width: scenario.width,
        height: scenario.height,
        platform: scenario.platform,
        isPad: scenario.isPad,
        nativeMetrics: scenario.nativeMetrics,
        nativeWorkspace: scenario.nativeWorkspace,
      });
      const deviceType = deriveDeviceType({
        isPad: scenario.isPad,
        metrics: scenario.nativeMetrics,
      });
      const chrome = resolveWorkspaceChrome({
        platform: scenario.platform,
        deviceType,
        layout: viewport.layout,
        nativeWorkspace: scenario.nativeWorkspace,
        verticalBarEdge: scenario.nativeMetrics?.verticalBarEdge,
        selectedTab: scenario.selectedTab,
        settingsOpen: false,
        tabsHidden: false,
      });

      const active = countActivePrimaryChrome(chrome);
      expect(active, scenario.name).toEqual([scenario.expectedSurface]);

      if (scenario.name === "iPad JS Split") {
        expect(chrome.centeredJsSplitBar).toBe(true);
      } else if (scenario.name === "iPad Native Split") {
        expect(chrome.centeredJsSplitBar).toBe(false);
      } else if (scenario.name === "iPad narrow Slide Over 320pt") {
        expect(chrome.compactSidebarTabs).toBe(true);
      }
    }
  });
});

describe("MNB-06: single-axis bottom clearance (zero double-counting)", () => {
  it("keeps floating MuseDock and docked tablet/rail clearances strictly disjoint", () => {
    // iOS phone with MuseDock never stacks workspaceBottomClearance on top of MuseDock height.
    const iosDockComposer = museDockBottomClearance({ bottomInset: 34, showsComposer: true });
    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "ios",
        bottomInset: 34,
        showsComposer: true,
        usesFloatingDock: true,
        workspaceBottomClearance: 120,
      }),
    ).toBe(iosDockComposer);

    // iOS iPad / docked sidebar uses workspaceBottomClearance alone, never adding MuseDock height.
    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "ios",
        bottomInset: 20,
        showsComposer: true,
        usesFloatingDock: false,
        workspaceBottomClearance: 100,
      }),
    ).toBe(100);

    // Android phone with MuseDock collapses clearance to 16 when keyboard opens (no keyboard + dock sum).
    const androidDock = museDockBottomClearance({ bottomInset: 24, showsComposer: true });
    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "android",
        bottomInset: 24,
        showsComposer: true,
        usesFloatingDock: true,
        keyboardVisible: false,
      }),
    ).toBe(androidDock);
    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "android",
        bottomInset: 24,
        showsComposer: true,
        usesFloatingDock: true,
        keyboardVisible: true,
      }),
    ).toBe(16);

    // Android Rail uses workspaceBottomClearance or safe inset floor, never MuseDock height.
    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "android",
        bottomInset: 24,
        showsComposer: true,
        usesFloatingDock: false,
        workspaceBottomClearance: 24,
      }),
    ).toBe(24);
    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "android",
        bottomInset: 0,
        showsComposer: false,
        usesFloatingDock: false,
      }),
    ).toBe(16);

    // Dock and search clearance helpers take max(bottomInset, keyboardHeight), never their sum.
    expect(workspaceDockBottomClearance({ bottomInset: 34, keyboardHeight: 300 })).toBe(
      workspaceDockBottomClearance({ bottomInset: 0, keyboardHeight: 300 }),
    );
    expect(workspaceSearchBottomClearance({ bottomInset: 34, keyboardHeight: 300 })).toBe(
      workspaceSearchBottomClearance({ bottomInset: 0, keyboardHeight: 300 }),
    );
  });
});

describe("MNB-07: single-commit transitions and device-gated native tab invariants", () => {
  const home = { key: "home", name: "Home" };
  const thread = { key: "thread-1", name: "Thread" };
  const files = { key: "files-1", name: "ThreadFiles" };
  const settings = { key: "settings-1", name: "Settings" };

  it("emits zero pops on cancelled swipe and at most one pop across completed Back + late resync", () => {
    const state = makeStackState([home, thread]);

    // Cancelled interactive back swipe produces zero pop actions.
    let col: CollapsedSplitColumn = { visible: "secondary", leaving: null };
    const cancelledSteps = [
      { type: "willDisappear" as const, key: thread.key },
      { type: "willAppear" as const, key: home.key },
      { type: "willAppear" as const, key: thread.key },
      { type: "didAppear" as const, key: thread.key },
    ];
    for (const step of cancelledSteps) {
      const res = collapsedSplitTransition(col, step, state, home.key);
      col = res.column;
      expect(res.pop).toBeNull();
    }
    expect(col).toEqual({ visible: "secondary", leaving: null });

    // Completed native Back emits exactly one pop; a duplicate late didAppear emits null.
    col = { visible: "secondary", leaving: null };
    const pops: Array<ReturnType<typeof nativeStackPopAction>> = [];
    for (const step of [
      { type: "willDisappear" as const, key: thread.key },
      { type: "willAppear" as const, key: home.key },
      { type: "didAppear" as const, key: home.key },
      { type: "didAppear" as const, key: home.key },
    ]) {
      const res = collapsedSplitTransition(col, step, state, home.key);
      col = res.column;
      if (res.pop) pops.push(res.pop);
    }
    expect(pops).toHaveLength(1);
    expect(pops[0]).toMatchObject({ type: "POP", payload: { count: 1 }, source: thread.key });

    // Late dismissal after a push must not pop the newly pushed route.
    const pushedState = makeStackState([home, thread, files, settings]);
    const latePop = nativeStackPopAction(pushedState, files.key, thread.key);
    expect(latePop).toMatchObject({ type: "POP", payload: { count: 1 }, source: files.key });
    expect(nativeWorkspacePopAction(makeStackState([home]), thread.key)).toBeNull();
  });

  it("reconciles outgoing screens without duplicates and maps native slots / Android tabs idempotently", () => {
    const popped = reconcileStackScreens([home, thread, files], [home, thread]);
    const replacement = { key: "files-2", name: "ThreadFiles" };
    const withReplacement = reconcileStackScreens(popped, [home, thread, replacement]);
    const keys = withReplacement.map((route) => route.key);
    expect(new Set(keys).size).toBe(keys.length);
    expect(keys).toEqual([home.key, thread.key, files.key, replacement.key]);

    const settled = reconcileStackScreens(withReplacement, [home, thread, replacement], new Set([files.key]));
    expect(settled.map((route) => route.key)).toEqual([home.key, thread.key, replacement.key]);

    // Projecting workspace routes separates primary, detail, and overlays cleanly.
    const projected = projectWorkspaceStack(
      makeStackState([home, thread, files, settings]),
      (route) => route.name === "Settings",
    );
    expect(projected.primary).toBe(home);
    expect(projected.detail).toEqual([thread, files]);
    expect(projected.overlays).toEqual([settings]);

    // Native tab slot mapping covers all 5 slots deterministically.
    const customOrder: readonly WorkspaceTab[] = ["threads", "bots", "library", "inbox"];
    expect(NATIVE_WORKSPACE_TAB_SLOTS.map((slot) => workspaceTabForNativeSlot(customOrder, slot))).toEqual([
      "threads",
      "bots",
      "library",
      "inbox",
      "settings",
    ]);

    // Android root-stack tab reset never duplicates Home or Settings on repeated resync.
    const initialAndroid: NavigationState = makeStackState([home, thread]);
    const toSettingsOnce = androidWorkspaceTabNavigationState(initialAndroid, "settings");
    const toSettingsTwice = androidWorkspaceTabNavigationState(
      makeStackState(
        toSettingsOnce.routes.map((route, i) => ({
          key: `s-${i}`,
          name: route.name,
        })),
      ),
      "settings",
    );
    expect(toSettingsTwice.routes.map((r) => r.name)).toEqual(["Home", "Settings"]);
    expect(
      androidWorkspaceSettingsOpen(
        makeStackState(toSettingsTwice.routes.map((r, i) => ({ key: `s2-${i}`, name: r.name }))),
      ),
    ).toBe(true);
    expect(
      androidWorkspaceTabFromNavigationState(
        makeStackState(toSettingsTwice.routes.map((r, i) => ({ key: `s2-${i}`, name: r.name }))),
        "threads",
      ),
    ).toBe("settings");
  });
});

describe("MNB-08: composerEditorRevision stale-revision rejection and scroll anchor preservation", () => {
  it("rejects older native event revisions and pre-replacement stale events without clobbering newer state", () => {
    expect(acknowledgeComposerNativeEvent(5, 4)).toBeNull();
    expect(acknowledgeComposerNativeEvent(5, Number.NaN)).toBeNull();
    expect(acknowledgeComposerNativeEvent(5, Number.POSITIVE_INFINITY)).toBeNull();
    expect(acknowledgeComposerNativeEvent(5, 4.5)).toBeNull();
    // Stale replaceRevision (e.g., native selection event emitted before Send clear reached native).
    expect(acknowledgeComposerNativeEvent(5, 6, 1, 2)).toBeNull();
    // Current post-replacement revision is accepted.
    expect(acknowledgeComposerNativeEvent(5, 6, 2, 2)).toBe(6);

    // Intermediate stale selection stays strictly behind mostRecentEventCount so native never yanks caret.
    const snapshots = [
      { eventCount: 0, value: "", selection: { start: 0, end: 0 } },
      { eventCount: 2, value: "hello", selection: { start: 5, end: 5 } },
      { eventCount: 3, value: "hello", selection: { start: 2, end: 2 } },
    ];
    expect(resolveComposerControlledEventCount("hello", { start: 1, end: 1 }, 3, snapshots)).toBe(2);

    // Parent replacement (Send clear) wins at latest native revision even though revision 0 was also "".
    expect(resolveComposerControlledEventCount("", null, 3, snapshots, "")).toBe(3);

    // Pruning retains the latest acknowledged snapshot so settled re-renders remain echoes.
    const assumed = assumeComposerControlledState(snapshots, 3, "hello");
    const pruned = pruneAcknowledgedComposerNativeEvents(assumed, 3);
    expect(isComposerNativeEcho("hello", null, 3, pruned)).toBe(true);
    expect(isComposerNativeEcho("hello", { start: 1, end: 1 }, 3, pruned)).toBe(false);
  });

  it("preserves per-tab scroll anchors across search entry, querying, expansion, cancel, and tab switches", () => {
    let state = initialWorkspaceTabsState("threads");
    state = workspaceTabsReducer(state, { type: "scroll", tab: "threads", offset: 420 });
    state = workspaceTabsReducer(state, { type: "search", tab: "threads" });
    expect(state.tabs.threads.searchEntryOffset).toBe(420);

    // Querying, scrolling search results, expanding, or redundant search must not overwrite the saved anchor.
    state = workspaceTabsReducer(state, { type: "query", tab: "threads", query: "release" });
    state = workspaceTabsReducer(state, { type: "scroll", tab: "threads", offset: 96 });
    state = workspaceTabsReducer(state, { type: "expand", tab: "threads" });
    state = workspaceTabsReducer(state, { type: "search", tab: "threads" });
    expect(state.tabs.threads.searchEntryOffset).toBe(420);

    // Switching tabs keeps threads' anchor intact while tracking bots independently.
    state = workspaceTabsReducer(state, { type: "select", tab: "bots" });
    state = workspaceTabsReducer(state, { type: "scroll", tab: "bots", offset: 180 });
    expect(state.tabs.threads.searchEntryOffset).toBe(420);
    expect(state.tabs.bots.scrollOffset).toBe(180);

    // Cancelling search restores the original pre-search anchor; scrollToTop overrides to 0.
    const restored = workspaceTabsReducer(state, { type: "cancel", tab: "threads" });
    expect(restored.tabs.threads.searchMode).toBe("resting");
    expect(restored.tabs.threads.query).toBe("");
    expect(restored.tabs.threads.scrollOffset).toBe(420);

    const resetTop = workspaceTabsReducer(state, {
      type: "cancel",
      tab: "threads",
      scrollToTop: true,
    });
    expect(resetTop.tabs.threads.scrollOffset).toBe(0);
    expect(resetTop.tabs.threads.searchEntryOffset).toBe(0);
  });
});
