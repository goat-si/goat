import { exportPerfReport, setPerfTracingEnabled } from "../../perf/perfTrace";
import { act, createContext, type ComponentProps, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { NativeStackView } from "@react-navigation/native-stack";
import type {
  Split,
  Tabs,
  TabSelectedEvent,
  TabSelectionRejectedEvent,
} from "react-native-screens";
import { expect, it, vi } from "vite-plus/test";
import type { NavigationTab } from "../workspace/navigation-tab-order";
import { NativeWorkspaceInspectorContext } from "../../native/v5-workspace-context";

type SplitHostProps = ComponentProps<typeof Split.Host>;
type TabsHostProps = ComponentProps<typeof Tabs.Host>;
type ViewProps = ComponentProps<typeof NativeStackView>;

const harness = vi.hoisted(() => {
  vi.stubGlobal("require", () => 1);
  return {
    passthrough: ({ children }: { readonly children?: ReactNode }) => children,
    disabled: [] as NavigationTab[],
    compactTabs: false,
    throwInTab: null as NavigationTab | null,
    tabsHost: null as TabsHostProps | null,
    dismissInspector: vi.fn(),
    selectTab: vi.fn(),
    homeRenders: 0,
    tabsHostRenders: 0,
    cardStackRenders: 0,
    onRootVisibilityChange: null as ((visible: boolean) => void) | null,
    detailRoutes: [] as Array<{ name: string; key: string }>,
    extraDescriptors: {} as Record<string, { route: { name: string; key: string }; navigation: object; options: object; render: () => ReactNode }>,
  };
});

function TestHomeScreen() {
  harness.homeRenders += 1;
  const workspace = useWorkspaceTabs();
  if (harness.throwInTab !== null && workspace?.state.selectedTab === harness.throwInTab) {
    throw new Error(`Simulated crash in ${harness.throwInTab} tab`);
  }
  return <span>Home:{workspace?.state.selectedTab ?? "none"}</span>;
}

const home = { name: "Home", key: "home" };
const state = {
  key: "root",
  routes: [home],
  index: 0,
  routeNames: ["Home"],
  preloadedRoutes: [],
  type: "stack",
  stale: false,
};
const navigation = { getState: () => state, dispatch: vi.fn(), emit: vi.fn() };
const homeDescriptor = {
  route: home,
  navigation,
  options: {},
  render: () => <TestHomeScreen />,
};
const descriptors = { home: homeDescriptor };
const tabs = ["bots", "threads", "inbox", "library"] as const;

vi.mock("@react-navigation/native", () => ({
  createNavigatorFactory: (Navigator: unknown) => () => ({ Navigator }),
  NavigationContext: createContext(undefined),
  NavigationRouteContext: createContext(undefined),
  StackRouter: () => null,
  useNavigationBuilder: () => {
    if (harness.detailRoutes.length === 0) {
      return {
        state,
        navigation,
        descriptors,
        describe: () => homeDescriptor,
        NavigationContent: harness.passthrough,
      };
    }
    const routes = [home, ...harness.detailRoutes];
    const liveState = { ...state, routes, index: routes.length - 1 };
    const liveDescriptors = { ...descriptors, ...harness.extraDescriptors };
    return {
      state: liveState,
      navigation: { ...navigation, getState: () => liveState },
      descriptors: liveDescriptors,
      describe: () => homeDescriptor,
      NavigationContent: harness.passthrough,
    };
  },
}));
vi.mock("@react-navigation/native-stack", () => ({
  NativeStackView: ({ state, descriptors }: ViewProps) =>
    descriptors[state.routes[state.index]!.key]?.render(),
}));
vi.mock("react-native", () => ({
  Keyboard: { dismiss: () => {} },
  StyleSheet: { absoluteFill: {} },
  ScrollView: harness.passthrough,
  View: harness.passthrough,
  useWindowDimensions: () => ({ width: 1200 }),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: ({ label, onPress }: { readonly label: string; readonly onPress?: () => void }) => (
    <button type="button" onClick={onPress}>
      {label}
    </button>
  ),
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({
  copyTextWithHaptic: vi.fn(),
}));
vi.mock("react-native-safe-area-context", () => ({ SafeAreaView: harness.passthrough }));
vi.mock("react-native-gesture-handler", () => ({ GestureHandlerRootView: harness.passthrough }));
vi.mock("react-native-screens", () => ({
  Tabs: {
    Host: (props: TabsHostProps) => {
      harness.tabsHostRenders += 1;
      harness.tabsHost = props;
      return props.children;
    },
    Screen: ({
      children,
      screenKey,
      preventNativeSelection,
    }: ComponentProps<typeof Tabs.Screen>) => (
      <article data-slot={screenKey} data-prevent-selection={preventNativeSelection || undefined}>
        {children}
      </article>
    ),
  },
  Split: {
    Host: ({ children, showInspector, onInspectorHide }: SplitHostProps) => (
      <section data-inspector-visible={showInspector || undefined}>
        {children}
        {onInspectorHide && (
          <button onClick={() => onInspectorHide({ nativeEvent: {} } as never)}>
            Dismiss inspector
          </button>
        )}
      </section>
    ),
    Column: harness.passthrough,
    Stack: harness.passthrough,
    Screen: harness.passthrough,
    Inspector: harness.passthrough,
    HeaderConfig: () => null,
  },
}));
vi.mock("./AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: !harness.compactTabs, listPaneWidth: 300 },
    panes: { primarySidebarVisible: true },
    toggleAuxiliaryPane: harness.dismissInspector,
    openWorkspaceTab: harness.selectTab,
  }),
}));
vi.mock("./adaptive-workspace-context", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: !harness.compactTabs, listPaneWidth: 300 },
    panes: { primarySidebarVisible: true },
    toggleAuxiliaryPane: harness.dismissInspector,
    openWorkspaceTab: harness.selectTab,
  }),
}));
vi.mock("./workspace-pane-divider", () => ({ WorkspacePaneDivider: () => null }));
vi.mock("./WorkspaceEmptyDetail", () => ({ WorkspaceEmptyDetail: () => null }));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  useNativeWorkspaceColumnsReady: () => true,
  useNativeWorkspaceColumnsSupported: () => true,
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => harness.compactTabs ? "phone" : "duo-unfolded",
  useNativeLayoutMetrics: () => null,
}));
vi.mock("../../native/NativeColumnContent.ios", () => ({
  NativeColumnContent: harness.passthrough,
}));
vi.mock("../../native/V5StackHeader.ios", () => ({ V5StackHeader: () => null }));
vi.mock("../../native/createV5StackNavigator.ios", () => ({
  V5CardStackView: ({
    state,
    descriptors,
    onRootVisibilityChange,
  }: ViewProps & { readonly onRootVisibilityChange?: (visible: boolean) => void }) => {
    harness.cardStackRenders += 1;
    harness.onRootVisibilityChange = onRootVisibilityChange ?? null;
    return descriptors[state.routes[state.index]!.key]?.render();
  },
  V5StackView: () => null,
  modalEnvelopeOptions: () => ({}),
}));
vi.mock("../../components/ui/useControlTheme", () => ({
  useControlTheme: () => ({ colors: {} }),
}));
vi.mock("../workspace/WorkspaceSidebarTabs", () => ({ WorkspaceSidebarTabs: () => null }));
vi.mock("../workspace/useSystemWorkspaceTabBar", () => ({
  useCompactWorkspaceTabs: () => harness.compactTabs,
  useSystemWorkspaceTabBar: () => true,
}));
vi.mock("../workspace/navigation-tabs", () => ({
  WORKSPACE_TAB_LABELS: { bots: "Bots", threads: "Threads", inbox: "Inbox", library: "Library" },
  NAVIGATION_TAB_ICONS: {},
  useNavigationTabOrder: () => tabs,
  useHiddenNavigationTabs: () => harness.disabled,
  useEnabledNavigationTabs: () => tabs.filter((tab) => !harness.disabled.includes(tab)),
}));
vi.mock("../workspace/workspace-detail-selection", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../workspace/workspace-detail-selection")>()),
  setNativelyPoppingWorkspaceRoute: () => {},
}));
vi.mock("../workspace/workspace-selection-store", () => ({
  currentWorkspaceSelections: () => ({}),
  workspaceSelectionCheck: { thread: () => true, pullRequest: () => true },
}));
vi.mock("../../state/use-thread-pr", () => ({ withKnownPullRequestSummary: () => ({}) }));

import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { createWorkspaceStackNavigator } from "./createWorkspaceStackNavigator.ios";

function setup() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  harness.disabled = [];
  harness.compactTabs = false;
  harness.throwInTab = null;
  harness.dismissInspector.mockClear();
  harness.selectTab.mockClear();
  harness.tabsHost = null;
  harness.homeRenders = 0;
  harness.tabsHostRenders = 0;
  harness.cardStackRenders = 0;
  harness.onRootVisibilityChange = null;
  harness.detailRoutes = [];
  harness.extraDescriptors = {};
  const frameJobs = new Map<number, FrameRequestCallback>();
  const idleJobs = new Map<number, IdleRequestCallback>();
  let nextJob = 0;
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frameJobs.set(++nextJob, callback);
    return nextJob;
  });
  vi.stubGlobal("cancelAnimationFrame", (job: number) => frameJobs.delete(job));
  vi.stubGlobal("requestIdleCallback", (callback: IdleRequestCallback) => {
    idleJobs.set(++nextJob, callback);
    return nextJob;
  });
  vi.stubGlobal("cancelIdleCallback", (job: number) => idleJobs.delete(job));

  const { Navigator } = createWorkspaceStackNavigator();
  const container = document.createElement("div");
  const root = createRoot(container);
  const inspector = {
    render: () => <span>Active thread inspector</span>,
    visible: true,
    widthFraction: 0.4,
    setWidthFraction: () => {},
  };

  const render = () =>
    act(() =>
      root.render(
        <NativeWorkspaceInspectorContext value={inspector}>
          <Navigator>
            <></>
          </Navigator>
        </NativeWorkspaceInspectorContext>,
      ),
    );
  const tabsHost = () => {
    if (!harness.tabsHost) throw new Error("Workspace tabs are not mounted.");
    return harness.tabsHost;
  };
  return {
    render,
    slot: (key: string) => container.querySelector(`[data-slot="${key}"]`),
    get request() {
      return tabsHost().navStateRequest;
    },
    tapUnreadyTab(screenKey: string) {
      const host = tabsHost();
      act(() =>
        host.onTabSelectionPrevented?.({
          nativeEvent: {
            selectedScreenKey: host.navStateRequest?.selectedScreenKey,
            provenance: host.navStateRequest?.baseProvenance,
            preventedScreenKey: screenKey,
          },
        } as never),
      );
    },
    receiveSelection(
      selectedScreenKey: string,
      provenance: number,
      actionOrigin: TabSelectedEvent["actionOrigin"],
    ) {
      const nativeEvent: TabSelectedEvent = {
        selectedScreenKey,
        provenance,
        actionOrigin,
        isRepeated: false,
        hasTriggeredSpecialEffect: false,
      };
      act(() => tabsHost().onTabSelected?.({ nativeEvent } as never));
    },
    receiveRejection(nativeEvent: TabSelectionRejectedEvent) {
      act(() => tabsHost().onTabSelectionRejected?.({ nativeEvent } as never));
    },
    get pendingFrameCount() {
      return frameJobs.size;
    },
    commitNativeFrame() {
      const pending = [...frameJobs.values()];
      frameJobs.clear();
      act(() => pending.forEach((callback) => callback(0)));
    },
    prewarmDuringIdle() {
      const pending = [...idleJobs.values()];
      idleJobs.clear();
      act(() =>
        pending.forEach((callback) => callback({ didTimeout: false, timeRemaining: () => 5 })),
      );
    },
    [Symbol.dispose]() {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    },
  };
}

it("keeps one live inspector when the other workspace tabs prewarm", () => {
  using screen = setup();
  screen.render();
  screen.commitNativeFrame();
  screen.prewarmDuringIdle();

  expect(screen.slot("first")?.textContent).toContain("Active thread inspector");
  for (const hidden of ["second", "settings"]) {
    const slot = screen.slot(hidden);
    expect(slot?.querySelector("section")).not.toBeNull();
    expect(slot?.textContent).not.toContain("Active thread inspector");
    expect(slot?.querySelector("[data-inspector-visible]")).toBeNull();
    expect(slot?.querySelector("button")).toBeNull();
  }
  act(() => screen.slot("first")?.querySelector("button")?.click());
  expect(harness.dismissInspector).toHaveBeenCalledOnce();
});

it("keeps the last requested tab when two unready tabs are tapped in succession", () => {
  using screen = setup();
  screen.render();
  screen.commitNativeFrame();
  screen.prewarmDuringIdle();

  screen.tapUnreadyTab("second");
  expect(screen.request?.selectedScreenKey).toBe("first");
  screen.tapUnreadyTab("third");
  expect(screen.request?.selectedScreenKey).toBe("first");

  screen.commitNativeFrame();
  expect(screen.request?.selectedScreenKey).toBe("third");
  expect(harness.selectTab.mock.calls).toEqual([["threads"], ["inbox"]]);
});

it("keeps the active destination when disabling and re-enabling a tab reassigns its slot", () => {
  using screen = setup();
  screen.render();
  screen.commitNativeFrame();
  screen.tapUnreadyTab("third");
  screen.commitNativeFrame();
  expect(screen.request?.selectedScreenKey).toBe("third");

  harness.disabled = ["threads"];
  screen.render();
  screen.commitNativeFrame();
  expect(screen.request?.selectedScreenKey).toBe("second");
  expect(screen.slot("fourth")).toBeNull();

  harness.disabled = [];
  screen.render();
  expect(screen.request?.selectedScreenKey).toBe("third");
  expect(screen.slot("second")?.hasAttribute("data-prevent-selection")).toBe(true);
});

it("ignores stale native acknowledgements after a newer tab is selected", () => {
  using screen = setup();
  screen.render();
  screen.commitNativeFrame();
  screen.tapUnreadyTab("third");
  screen.commitNativeFrame();
  screen.receiveSelection("third", 5, "programmatic-js");

  screen.receiveRejection({
    selectedScreenKey: "second",
    provenance: 3,
    rejectionReason: "stale",
    rejectedBaseProvenance: 2,
    rejectedScreenKey: "first",
  });
  screen.receiveSelection("second", 4, "user");

  expect(screen.request).toEqual({ selectedScreenKey: "third", baseProvenance: 5 });
  expect(harness.selectTab.mock.calls).toEqual([["inbox"]]);
});

it("switches Tabs.Host in the same commit without rAF hold on compact iPhone and isolates tab render errors", () => {
  const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
  try {
    using screen = setup();
    harness.compactTabs = true;
    screen.render();

    // Compact iPhone never sets preventNativeSelection on any slot and never schedules a 1-frame hold.
    for (const slotKey of ["first", "second", "third", "fourth", "settings"]) {
      expect(screen.slot(slotKey)?.hasAttribute("data-prevent-selection")).toBe(false);
    }
    expect(screen.pendingFrameCount).toBe(0);
    expect(screen.request?.selectedScreenKey).toBe("first");

    // Switching to another tab updates navStateRequest.selectedScreenKey in the SAME commit
    // without waiting for commitNativeFrame() (requestAnimationFrame).
    screen.receiveSelection("third", 1, "user");
    expect(screen.pendingFrameCount).toBe(0);
    expect(screen.request?.selectedScreenKey).toBe("third");
    expect(harness.selectTab.mock.calls).toEqual([["inbox"]]);
    expect(screen.slot("third")?.textContent).toContain("Home:inbox");

    // A render error inside one tab is caught by RenderErrorBoundary without crashing sibling tabs.
    harness.throwInTab = "threads";
    screen.receiveSelection("second", 2, "user");
    expect(screen.request?.selectedScreenKey).toBe("second");
    expect(screen.slot("second")?.textContent).toContain("This screen couldn't be displayed");
    // Sibling tabs remain mounted and usable.
    expect(screen.slot("first")?.textContent).toContain("Home:bots");
    expect(screen.slot("third")?.textContent).toContain("Home:inbox");

    // Switching back to a healthy tab works cleanly.
    screen.receiveSelection("first", 3, "user");
    expect(screen.request?.selectedScreenKey).toBe("first");
    expect(screen.slot("first")?.textContent).toContain("Home:bots");
  } finally {
    consoleError.mockRestore();
  }
});

it("warms only one compact primary per idle turn and never opens Settings", () => {
  using screen = setup();
  harness.compactTabs = true;
  screen.render();
  const mounted = () => ["first", "second", "third", "fourth", "settings"]
    .filter((key) => screen.slot(key)?.textContent?.includes("Home:"));
  expect(mounted()).toEqual(["first"]);
  screen.prewarmDuringIdle();
  expect(mounted()).toEqual(["first", "second"]);
  screen.tapUnreadyTab("fourth");
  expect(screen.request?.selectedScreenKey).toBe("fourth");
  expect(mounted()).toEqual(["first", "second", "fourth"]);
  screen.prewarmDuringIdle();
  screen.prewarmDuringIdle();
  expect(mounted()).toEqual(["first", "second", "third", "fourth"]);
  expect(screen.request?.selectedScreenKey).toBe("fourth");
});

it("does not let a previous paint close the next NAV-01", () => {
  using screen = setup();
  harness.compactTabs = true;
  setPerfTracingEnabled(true);
  try {
    screen.render();
    screen.tapUnreadyTab("second");
    screen.commitNativeFrame();
    screen.tapUnreadyTab("third");
    screen.commitNativeFrame();
    expect(exportPerfReport().openNavMarks).toContain("NAV-01");
    screen.commitNativeFrame();
    expect(exportPerfReport().metrics["NAV-01"]).toMatchObject({ count: 1, abandoned: 1 });
  } finally {
    setPerfTracingEnabled(false);
  }
});

it("times the final tap even when a burst ends back at the same committed tab", () => {
  using screen = setup();
  harness.compactTabs = true;
  setPerfTracingEnabled(true);
  try {
    screen.render();
    act(() => {
      screen.tapUnreadyTab("second");
      screen.tapUnreadyTab("third");
      screen.tapUnreadyTab("fourth");
      screen.tapUnreadyTab("first");
    });
    expect(screen.request?.selectedScreenKey).toBe("first");
    screen.commitNativeFrame();
    screen.commitNativeFrame();
    expect(exportPerfReport().metrics["NAV-01"]).toMatchObject({ count: 1, abandoned: 3 });
  } finally {
    setPerfTracingEnabled(false);
  }
});

it("avoids re-rendering TabRenderSlot on unrelated WorkspaceStackView updates (primaryVisible flip)", () => {
  using screen = setup();
  harness.compactTabs = true;
  screen.render();
  // Select Inbox ("third"), which uses V5CardStackView and reports onRootVisibilityChange.
  screen.tapUnreadyTab("third");
  expect(harness.cardStackRenders).toBe(1);
  const rendersBefore = harness.homeRenders;

  // Flipping primaryVisible in WorkspaceStackView must not invalidate renderWorkspaceTab or re-render TabRenderSlot.
  act(() => harness.onRootVisibilityChange?.(true));
  expect(harness.cardStackRenders).toBe(1);
  expect(harness.homeRenders).toBe(rendersBefore);
});

it("updates active tab on detail push and preserves inactive tab's retained detail stack across switches", () => {
  using screen = setup();
  harness.compactTabs = true;
  const botDetail = { name: "GoatBot", key: "bot-1" };
  const threadDetail = { name: "Thread", key: "thread-1" };
  harness.extraDescriptors = {
    "bot-1": { route: botDetail, navigation, options: {}, render: () => <span>Detail:bot-1</span> },
    "thread-1": { route: threadDetail, navigation, options: {}, render: () => <span>Detail:thread-1</span> },
  };
  screen.render();
  expect(screen.slot("first")?.textContent).toContain("Home:bots");

  // Push detail on active Tab 1 ("first").
  harness.detailRoutes = [botDetail];
  screen.render();
  expect(screen.slot("first")?.textContent).toContain("Detail:bot-1");

  // Switch to Tab 2 ("second") and push a different detail route.
  harness.detailRoutes = [];
  screen.tapUnreadyTab("second");
  harness.detailRoutes = [threadDetail];
  screen.render();
  expect(screen.slot("second")?.textContent).toContain("Detail:thread-1");
  // Inactive Tab 1 must retain its own frozen detail tree (never mutated to Detail:thread-1).
  expect(screen.slot("first")?.textContent).toContain("Detail:bot-1");
});

it("starts on threads for a cold Thread link, syncs warm GoatBot links before retained snapshots, and keeps bots on openBotThreadAction", () => {
  const threadDetail = { name: "Thread", key: "thread-cold" };
  const botDetail = { name: "GoatBot", key: "bot-warm" };
  const botChildThread = { name: "Thread", key: "thread-from-bot" };
  using screen = setup();
  harness.extraDescriptors = {
    "thread-cold": { route: threadDetail, navigation, options: {}, render: () => <span>Detail:thread-cold</span> },
    "bot-warm": { route: botDetail, navigation, options: {}, render: () => <span>Detail:bot-warm</span> },
    "thread-from-bot": { route: botChildThread, navigation, options: {}, render: () => <span>Detail:thread-from-bot</span> },
  };
  harness.compactTabs = true;
  harness.detailRoutes = [threadDetail];
  screen.render();
  // Cold start on [Home, Thread] starts on Threads ("second"), not Bots ("first").
  expect(screen.request?.selectedScreenKey).toBe("second");

  // Switch to Inbox ("third") with no detail routes, then receive a warm GoatBot link.
  harness.detailRoutes = [];
  screen.tapUnreadyTab("third");
  expect(screen.request?.selectedScreenKey).toBe("third");

  harness.detailRoutes = [botDetail];
  screen.render();
  // Warm GoatBot link switches native tab to Bots ("first") before snapshotting Inbox.
  expect(screen.request?.selectedScreenKey).toBe("first");
  expect(screen.slot("first")?.textContent).toContain("Detail:bot-warm");
  expect(screen.slot("third")?.textContent).not.toContain("Detail:bot-warm");

  // Pushing Thread on top of GoatBot (openBotThreadAction) keeps Bots ("first") active so Back returns to the bot.
  harness.detailRoutes = [botDetail, botChildThread];
  screen.render();
  expect(screen.request?.selectedScreenKey).toBe("first");
});
