// @vitest-environment jsdom
import { act, createContext, memo, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  platform: "ios" as "ios" | "android",
  width: 393,
  height: 852,
  nativeWorkspace: true,
  paneAnimationCalls: 0,
  androidContentStyleCalls: 0,
  sidebarMounts: 0,
  navigationRailMounts: 0,
  inspectorPaneMounts: 0,
  openWorkspaceTabCalls: [] as Array<unknown>,
  navigateCalls: [] as Array<unknown>,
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
    View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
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
vi.mock("./AndroidSidebarHomeSwitch", () => ({
  AndroidSidebarHomeSwitch: () => null,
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
vi.mock("../workspace/AndroidWorkspaceSidebar", () => ({
  AndroidWorkspaceSidebar: ({ children }: { children?: ReactNode }) => {
    harness.sidebarMounts += 1;
    return <aside data-testid="android-sidebar">{children}</aside>;
  },
}));
vi.mock("../workspace/workspace-detail-selection", () => ({
  selectWorkspaceDetail: (detail: unknown) => ({ type: "SELECT_DETAIL", detail }),
}));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  startOpeningDetail: vi.fn(),
}));
vi.mock("../workspace/WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => ({
    state: { selectedTab: "bots", selectionRevision: 0, tabs: {} },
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
  usePendingTaskListActions: () => ({ openPendingTask: vi.fn() }),
}));
vi.mock("../threads/use-open-thread-pull-requests", () => ({
  useOpenThreadPullRequests: () => vi.fn(),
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
  MobileBotList: () => null,
}));
vi.mock("../../native/AndroidHingeObserver", () => ({
  AndroidHingeObserver: () => null,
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
vi.mock("../workspace/workspace-tabs-state", () => ({
  workspaceTabOf: () => "threads",
}));
vi.mock("./workspace-overlay-routes", () => ({
  workspaceRoutesOf: () => ({ workspace: [], overlays: [] }),
}));
vi.mock("./android-content-styles", () => ({
  useAndroidContentStyles: () => {
    harness.androidContentStyleCalls += 1;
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

  it("preserves child screen state across Android fold/unfold (compact <-> split) and skips inspector pane when null", () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    harness.platform = "android";
    harness.width = 412;
    harness.height = 915;
    harness.sidebarMounts = 0;
    harness.navigationRailMounts = 0;
    harness.inspectorPaneMounts = 0;

    let childInstanceCount = 0;
    const StatefulScreen = memo(function StatefulScreen() {
      const [instanceId] = useState(() => ++childInstanceCount);
      return <span data-testid="screen-instance">{instanceId}</span>;
    });

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() =>
        root.render(
          <NativeWorkspaceModeContext value={false}>
            <AdaptiveWorkspaceLayout pathname="/" workspaceRouteKey="home">
              <StatefulScreen />
            </AdaptiveWorkspaceLayout>
          </NativeWorkspaceModeContext>,
        ),
      );
      expect(container.querySelector('[data-testid="screen-instance"]')?.textContent).toBe("1");
      expect(harness.sidebarMounts).toBe(0);
      expect(harness.navigationRailMounts).toBe(0);
      expect(harness.inspectorPaneMounts).toBe(0);

      // Unfold into tablet/foldable split width
      harness.width = 1100;
      harness.height = 800;
      act(() =>
        root.render(
          <NativeWorkspaceModeContext value={false}>
            <AdaptiveWorkspaceLayout pathname="/" workspaceRouteKey="home">
              <StatefulScreen />
            </AdaptiveWorkspaceLayout>
          </NativeWorkspaceModeContext>,
        ),
      );
      // Child instance MUST survive fold/unfold without remounting!
      expect(container.querySelector('[data-testid="screen-instance"]')?.textContent).toBe("1");
      expect(harness.sidebarMounts).toBeGreaterThan(0);
      expect(harness.navigationRailMounts).toBeGreaterThan(0);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
