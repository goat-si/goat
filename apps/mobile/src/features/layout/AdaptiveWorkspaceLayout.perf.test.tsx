// @vitest-environment jsdom
import { Module } from "node:module";
import { act, createContext, memo, useState, type ComponentProps, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  platform: "ios" as "ios" | "android",
  width: 393,
  height: 852,
  nativeWorkspace: true,
  paneAnimationCalls: 0,
  androidContentStyleCalls: 0,
  selectedTab: "bots" as "bots" | "threads",
  openPendingTask: vi.fn(),
  openPullRequests: vi.fn(),
  navigationRailMounts: 0,
  inspectorPaneMounts: 0,
  openWorkspaceTabCalls: [] as Array<unknown>,
  navigateCalls: [] as Array<unknown>,
  onHinge: null as null | ((hinge: unknown, windowHinge: unknown, feature: unknown) => void),
  contentTargetWidths: [] as Array<number | null>,
  contentAlignments: [] as Array<unknown>,
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return harness.platform;
    },
    Version: 35,
  },
  Keyboard: { dismiss: vi.fn() },
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) => (
    <div data-testid={testID}>{children}</div>
  ),
  useWindowDimensions: () => ({ width: harness.width, height: harness.height, scale: 3, fontScale: 1 }),
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children, style }: { children?: ReactNode; style?: unknown }) => {
      const flat = [style].flat(2) as Array<{ alignSelf?: unknown; width?: unknown } | null | undefined>;
      const placed = flat.find((entry) => entry && typeof entry.width === "number" && "alignSelf" in entry);
      if (placed) harness.contentAlignments.push(placed.alignSelf);
      return <div>{children}</div>;
    },
  },
}));

vi.mock("react-native-safe-area-context", () => {
  const insets = { top: 47, bottom: 34, left: 0, right: 0 };
  return {
    SafeAreaInsetsContext: createContext(insets),
    useSafeAreaInsets: () => insets,
  };
});

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { dismiss: vi.fn() },
}));

vi.mock("@react-navigation/native", () => ({
  CommonActions: { navigate: (name: string) => ({ type: "NAVIGATE", name }) },
  useFocusEffect: () => {},
  useNavigation: () => ({
    navigate: (...args: unknown[]) => harness.navigateCalls.push(args),
    dispatch: vi.fn(),
    getState: () => ({ routes: [{ key: "home", name: "Home" }], index: 0 }),
  }),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ _tag: "Success", value: { sidebarProjectGroupingMode: "none" } }),
}));

vi.mock("effect/reactivity", () => ({
  AsyncResult: {
    isSuccess: () => true,
    isFailure: () => false,
  },
}));

vi.mock("@goat2/contracts", () => ({
  EnvironmentId: { make: (v: string) => v },
  ThreadId: { make: (v: string) => v },
}));

vi.mock("../../lib/uuid", () => ({ uuidv4: () => "req-1" }));
vi.mock("../../lib/scopedEntities", () => ({ scopedThreadKey: (e: string, t: string) => `${e}:${t}` }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => [] } }));
vi.mock("../../state/projects", () => ({ environmentProjects: { projectsAtom: {} } }));
vi.mock("../../state/threads", () => ({
  environmentThreadShells: { environmentThreadIndexAtom: () => ({}) },
}));
vi.mock("../../state/use-thread-pr", () => ({ withKnownPullRequestSummary: (x: unknown) => x }));
vi.mock("../../state/preferences", () => ({ mobilePreferencesAtom: {} }));
vi.mock("../../state/use-remote-environment-registry", () => ({ savedConnectionsByIdAtom: {} }));
vi.mock("../../state/project-grouping", () => ({
  DEFAULT_MOBILE_PROJECT_GROUPING_SETTINGS: { sidebarProjectGroupingMode: "none" },
  resolveMobileProjectGroupingSettings: () => ({ sidebarProjectGroupingMode: "none" }),
}));
vi.mock("../../state/workspace", () => ({ workspaceConnections: { environmentsAtom: {} } }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({
  parseActiveThreadPath: () => null,
  useHardwareKeyboardCommand: () => {},
}));
vi.mock("../goat-bot/useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotModeWithOfflineSummary: () => ({ mode: "threads" }),
}));
vi.mock("./SplitSidebarHome", () => import("./SplitSidebarHome.native"));
vi.mock("../home/AndroidHomeFab", () => ({
  AndroidHomeFabLayout: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("../threads/ThreadNavigationSidebar", () => ({
  ThreadNavigationSidebar: (props: ComponentProps<typeof import("../threads/ThreadNavigationSidebar").ThreadNavigationSidebar>) => (
    <aside
      data-width={props.width}
      data-pending={props.onOpenPendingTask === harness.openPendingTask}
      data-pr={props.onOpenThreadPullRequests === harness.openPullRequests}
    >
      <button onClick={props.onOpenDecisions}>Decisions</button>
      <button onClick={() => props.onSearchQueryChange("query")}>{props.searchQuery || "Search"}</button>
    </aside>
  ),
}));
vi.mock("../workspace/AndroidWorkspaceNavigation", () => ({
  ANDROID_WORKSPACE_RAIL_WIDTH: 72,
  AndroidWorkspaceNavigation: () => {
    harness.navigationRailMounts += 1;
    return <nav data-testid="android-rail" />;
  },
}));
vi.mock("../workspace/WorkspaceMuseDock", () => ({
  WorkspaceMuseDock: () => <footer data-testid="muse-dock" />,
}));
vi.mock("../workspace/AndroidWorkspaceSidebar", () => import("../workspace/AndroidWorkspaceSidebar.android"));
vi.mock("../workspace/navigation-tabs", () => ({ useEnabledNavigationTabs: () => ["bots", "threads"] }));
vi.mock("../workspace/WorkspaceNoTabs", () => ({ WorkspaceNoTabs: () => null }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "light", themeId: "default", systemColorsActive: false }),
}));
vi.mock("../workspace/workspace-detail-selection", () => ({
  selectWorkspaceDetail: (detail: unknown) => ({ type: "SELECT_DETAIL", detail }),
}));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  startOpeningDetail: vi.fn(),
}));
vi.mock("../workspace/WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => ({
    state: { selectedTab: harness.selectedTab, selectionRevision: 0, tabs: {} },
    dispatch: vi.fn(),
    settingsOpen: false,
  }),
}));
vi.mock("../home/home-list-options", () => ({
  HomeListOptionsProvider: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../home/homeThreadList", () => ({
  buildHomeProjectScopes: () => [],
  resolveHomeProjectFilterScope: () => null,
}));
vi.mock("../threads/new-task-project-selection", () => ({
  newTaskDestination: () => ({ draft: {} }),
  newTaskFilteredProject: () => undefined,
}));
vi.mock("../home/usePendingTaskListActions", () => ({
  usePendingTaskListActions: () => ({ openPendingTask: harness.openPendingTask }),
}));
vi.mock("../threads/use-open-thread-pull-requests", () => ({
  useOpenThreadPullRequests: () => harness.openPullRequests,
}));
vi.mock("../../components/RenderErrorBoundary", () => ({
  RenderErrorBoundary: ({ children }: { children?: ReactNode }) => children,
  RenderFailureView: () => null,
}));
vi.mock("./workspace-inspector-pane", () => ({
  WorkspaceInspectorPane: () => {
    harness.inspectorPaneMounts += 1;
    return null;
  },
}));
vi.mock("../../native/v5-workspace-context", () => ({
  NativeWorkspaceModeContext: createContext(true),
  NativeWorkspaceInspectorContext: createContext(null),
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useNativeLayoutMetrics: () => null,
}));
vi.mock("../goat-bot/MobileBotList", () => ({
  MobileBotList: ({ visible, showSegments }: { visible: boolean; showSegments: boolean }) => (
    <section data-visible={visible} data-segments={showSegments}>Bots</section>
  ),
}));
vi.mock("../../native/AndroidHingeObserver", () => ({
  AndroidHingeObserver: (props: { onChange: typeof harness.onHinge }) => {
    harness.onHinge = props.onChange;
    return null;
  },
}));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  nativeWorkspaceColumnsSupportedFor: () => false,
}));
vi.mock("../../native/window-hinge-context", () => ({
  WindowHingeContext: createContext(null),
}));
vi.mock("../workspace/AndroidWorkspaceTabsProvider", () => ({
  useAndroidWorkspaceRoot: () => ({ settingsOpen: false }),
}));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("../../lib/root-stack-reset", () => ({ rootStackState: () => null }));
vi.mock("../workspace/workspace-selection-store", () => ({
  currentWorkspaceSelections: () => ({}),
  workspaceSelectionCheck: {},
}));
vi.mock("../workspace/workspace-tab-switch", () => ({
  openWorkspaceTabOnRootStack: (...args: unknown[]) => {
    harness.openWorkspaceTabCalls.push(args);
    return null;
  },
  unlessTabSelectedSince: (fn: () => void) => fn,
}));
vi.mock("../workspace/workspace-tabs-state", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../workspace/workspace-tabs-state")>()),
  workspaceTabOf: () => "threads",
}));
vi.mock("./workspace-overlay-routes", () => ({
  workspaceRoutesOf: () => ({ workspace: [], overlays: [] }),
}));
vi.mock("./android-content-styles", () => ({
  useAndroidContentStyles: (_split: boolean, _rendered: unknown, contentTargetWidth: number | null) => {
    harness.androidContentStyleCalls += 1;
    harness.contentTargetWidths.push(contentTargetWidth);
    return { androidContentSlotStyle: {}, androidNavigatorLimit: {} };
  },
}));
vi.mock("./auxiliary-pane-focus", () => ({
  useAuxiliaryPaneFocus: () => ({
    focusedAuxiliaryPaneRole: null,
    focusAuxiliaryPane: vi.fn(),
  }),
}));
vi.mock("./android-split-helpers", () => ({
  AndroidSplitKeyboardObserver: () => null,
  useWorkspacePaneAnimations: () => {
    harness.paneAnimationCalls += 1;
    return {
      railAnimatedStyle: {},
      listPaneAnimatedStyle: {},
      sidebarAnimatedStyle: {},
      renderedInspectorWidth: 0,
      renderedContentWidth: 393,
    };
  },
}));

import { NativeWorkspaceModeContext } from "../../native/v5-workspace-context";
import { AdaptiveWorkspaceLayout, useAdaptiveWorkspaceLayout } from "./AdaptiveWorkspaceLayout";
import { AdaptiveLayoutProvider, useWindowDetailFrame } from "../../native/AdaptiveLayoutProvider";
import * as homeSwitch from "./AndroidSidebarHomeSwitch";
import * as botList from "../goat-bot/MobileBotList";

describe("AdaptiveWorkspaceLayout startup & navigation perf", () => {
  it("skips Android Reanimated pane animation hooks on iOS nativeWorkspace and keeps context stable across route changes", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.platform = "ios";
    harness.width = 393;
    harness.height = 852;
    harness.paneAnimationCalls = 0;
    harness.androidContentStyleCalls = 0;

    let consumerRenders = 0;
    const seenContexts: Array<ReturnType<typeof useAdaptiveWorkspaceLayout>> = [];
    const Consumer = memo(function Consumer() {
      consumerRenders += 1;
      const ctx = useAdaptiveWorkspaceLayout();
      seenContexts.push(ctx);
      return <span>ok</span>;
    });

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() =>
        root.render(
          <NativeWorkspaceModeContext value={true}>
            <AdaptiveWorkspaceLayout pathname="/" workspaceRouteKey="home">
              <Consumer />
            </AdaptiveWorkspaceLayout>
          </NativeWorkspaceModeContext>,
        ),
      );
      expect(harness.paneAnimationCalls).toBe(0);
      expect(harness.androidContentStyleCalls).toBe(0);
      expect(consumerRenders).toBe(1);

      // Push a route (pathname and workspaceRouteKey change, layout/panes unchanged on compact iPhone)
      act(() =>
        root.render(
          <NativeWorkspaceModeContext value={true}>
            <AdaptiveWorkspaceLayout pathname="/threads/env-1/t-1" workspaceRouteKey="thread-1">
              <Consumer />
            </AdaptiveWorkspaceLayout>
          </NativeWorkspaceModeContext>,
        ),
      );
      expect(consumerRenders).toBe(1);
      expect(seenContexts).toHaveLength(1);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });

  it("loads each split list on first mount and keeps the Android screen across fold changes", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.platform = "android";
    harness.width = 412;
    harness.height = 915;
    harness.selectedTab = "bots";
    // Metro resolves literal TSX requires. Supply the same modules through Vite's TSX loader.
    const loads: string[] = [];
    const original = Module.prototype.require;
    using _metro = vi.spyOn(Module.prototype, "require").mockImplementation(function (this: Module, path: string) {
      if (path !== "../goat-bot/MobileBotList" && path !== "./AndroidSidebarHomeSwitch") return original.call(this, path);
      loads.push(path);
      return path === "./AndroidSidebarHomeSwitch" ? homeSwitch : botList;
    });
    harness.navigationRailMounts = 0;
    harness.inspectorPaneMounts = 0;

    let childInstanceCount = 0;
    const StatefulScreen = memo(function StatefulScreen() {
      const [instanceId] = useState(() => ++childInstanceCount);
      return <span data-testid="screen-instance">{instanceId}</span>;
    });

    const container = document.createElement("div");
    const root = createRoot(container);
    const render = () =>
      act(() =>
        root.render(
          <NativeWorkspaceModeContext value={false}>
            <AdaptiveWorkspaceLayout pathname="/" workspaceRouteKey="home">
              <StatefulScreen />
            </AdaptiveWorkspaceLayout>
          </NativeWorkspaceModeContext>,
        ),
      );
    try {
      render();
      expect(container.querySelector('[data-testid="screen-instance"]')?.textContent).toBe("1");
      expect(loads).toEqual([]);
      expect(container.querySelector("aside, section")).toBeNull();
      expect(harness.navigationRailMounts).toBe(0);
      expect(harness.inspectorPaneMounts).toBe(0);

      harness.width = 1100;
      harness.height = 800;
      render();
      expect(container.querySelector('[data-testid="screen-instance"]')?.textContent).toBe("1");
      const bots = container.querySelector("section");
      expect(bots?.dataset.visible).toBe("true");
      expect(bots?.dataset.segments).toBe("false");
      expect(loads).toEqual(["../goat-bot/MobileBotList"]);
      expect(harness.navigationRailMounts).toBeGreaterThan(0);

      harness.selectedTab = "threads";
      render();
      expect(loads).toEqual(["../goat-bot/MobileBotList", "./AndroidSidebarHomeSwitch"]);
      const sidebar = container.querySelector("aside");
      expect(Number(sidebar?.dataset.width)).toBeGreaterThan(0);
      expect(sidebar?.dataset.pending).toBe("true");
      expect(sidebar?.dataset.pr).toBe("true");
      act(() => sidebar?.querySelector("button")?.click());
      expect(harness.navigateCalls).toContainEqual(["Decisions"]);
      act(() => sidebar?.querySelector<HTMLButtonElement>("button:last-child")?.click());
      expect(sidebar?.textContent).toContain("query");

      harness.selectedTab = "bots";
      render();
      expect(container.querySelector("section")).toBe(bots);
      harness.selectedTab = "threads";
      render();
      expect(container.querySelector("aside")).toBe(sidebar);
      expect(sidebar?.textContent).toContain("query");
      expect(loads).toHaveLength(2);

      harness.width = 412;
      harness.height = 915;
      render();
      expect(container.querySelector("aside, section, nav")).toBeNull();
      expect(childInstanceCount).toBe(1);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});

describe("AdaptiveWorkspaceLayout under the root adaptive layout", () => {
  it("keeps one detail instance from phone to Fold to spanned Duo and back, and never lays it across the hinge", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.platform = "android";
    harness.selectedTab = "threads";
    harness.contentTargetWidths = [];
    harness.contentAlignments = [];
    const original = Module.prototype.require;
    using _metro = vi.spyOn(Module.prototype, "require").mockImplementation(function (this: Module, path: string) {
      if (path === "./AndroidSidebarHomeSwitch") return homeSwitch;
      if (path === "../goat-bot/MobileBotList") return botList;
      return original.call(this, path);
    });

    let instances = 0;
    const Detail = memo(function Detail() {
      const [instance] = useState(() => ++instances);
      const [draft] = useState("unsent 초안");
      return <span data-testid="detail">{instance + ":" + draft}</span>;
    });
    let workspace: ReturnType<typeof useAdaptiveWorkspaceLayout> | null = null;
    function Controls() {
      workspace = useAdaptiveWorkspaceLayout();
      return null;
    }
    let detailFrame: ReturnType<typeof useWindowDetailFrame> = null;
    function Overlay() {
      detailFrame = useWindowDetailFrame();
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    const render = () =>
      act(() =>
        root.render(
          <AdaptiveLayoutProvider>
            <NativeWorkspaceModeContext value={false}>
              <AdaptiveWorkspaceLayout pathname="/threads/env-1/t-1" workspaceRouteKey="thread-1">
                <Detail />
                <Controls />
              </AdaptiveWorkspaceLayout>
            </NativeWorkspaceModeContext>
            <Overlay />
          </AdaptiveLayoutProvider>,
        ),
      );
    const resize = (width: number, height: number) => {
      harness.width = width;
      harness.height = height;
      render();
    };
    try {
      resize(390, 844);
      expect(detailFrame).toMatchObject({ x: 0, width: 390 });
      resize(717, 841);
      expect(detailFrame).toMatchObject({ x: 264, width: 453 });

      // Spanned across a dual-screen gap: the list ends at the hinge and the detail starts after it.
      harness.width = 1114;
      harness.height = 720;
      act(() =>
        harness.onHinge!({ x: 540, width: 34 }, { x: 540, width: 34 }, {
          bounds: { x: 540, y: 0, width: 34, height: 720 },
          axis: "vertical",
          state: "flat",
          isSeparating: true,
          occlusionType: "full",
          windowWidth: 1114,
          windowHeight: 720,
        }),
      );
      render();
      expect(detailFrame).toMatchObject({ x: 574, width: 540 });
      expect(workspace!.layout.listPaneWidth).toBe(468);

      // Hiding the list leaves the detail beside the hinge instead of across it.
      harness.contentTargetWidths = [];
      harness.contentAlignments = [];
      act(() => workspace!.togglePrimarySidebar());
      expect(workspace!.panes.primarySidebarVisible).toBe(false);
      expect(detailFrame).toMatchObject({ x: 574, width: 540 });
      expect(harness.contentTargetWidths.at(-1)).toBe(540);
      expect(harness.contentAlignments.at(-1)).toBe("flex-end");
      act(() => workspace!.togglePrimarySidebar());

      act(() => harness.onHinge!(null, null, null));
      resize(717, 841);
      expect(detailFrame).toMatchObject({ x: 264, width: 453 });
      resize(390, 844);

      expect(container.querySelector('[data-testid="detail"]')?.textContent).toBe("1:unsent 초안");
      expect(instances).toBe(1);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
