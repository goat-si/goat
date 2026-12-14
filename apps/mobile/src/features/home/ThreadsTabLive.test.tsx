// @vitest-environment jsdom
import { act, createContext, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { initialWorkspaceTabsState } from "../workspace/workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  demoAllowed: false,
  demoEnabled: false,
  selectedTab: "threads" as "bots" | "threads" | "inbox" | "library",
}));

// MUX-4 children render nothing here.
vi.mock("../workspace/ThreadsTerminalsView", () => ({ ThreadsTerminalsView: () => null }));
vi.mock("../terminal/NewTerminalSheet", () => ({ NewTerminalSheet: () => null }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios", Version: "18.0" },
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  useWindowDimensions: () => ({ width: 390, height: 844 }),
}));
vi.mock("expo", () => ({
  requireOptionalNativeModule: () => null,
}));
vi.mock("expo-linking", () => ({
  getInitialURL: async () => null,
  addEventListener: () => ({ remove: () => {} }),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: mocks.navigate }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (state: { height: number }) => number) => selector({ height: 0 }),
}));
vi.mock("react-native-safe-area-context", () => ({
  SafeAreaInsetsContext: createContext({ top: 0, right: 0, bottom: 34, left: 0 }),
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("../../components/CompactBrandTitle", () => ({
  CompactBrandTitle: () => <span>GOAT</span>,
}));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({
  AndroidScreenHeader: () => null,
}));
vi.mock("../../components/ui/Toolbar", () => {
  const Toolbar = (props: { children?: ReactNode }) => (
    <div data-testid="toolbar">{props.children}</div>
  );
  Toolbar.Button = (props: { accessibilityLabel: string; onPress: () => void }) => (
    <button type="button" aria-label={props.accessibilityLabel} onClick={props.onPress} />
  );
  return { Toolbar };
});
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: () => null,
}));
vi.mock("../../native/v5-workspace-context", () => ({
  NativePrimaryColumnContext: createContext(null),
}));
vi.mock("../../lib/device-type", () => ({
  isDuoDevice: () => false,
}));
vi.mock("../../native/native-glass", () => ({
  NATIVE_LIQUID_GLASS_SUPPORTED: false,
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useDuoBottomBarInset: () => 0,
  useNativeColumnLayoutMetrics: () => null,
  useNativeLayoutMetrics: () => null,
}));
vi.mock("./HomeRouteScreen", () => ({
  HomeRouteScreen: () => <div data-testid="home-route-screen">Live Threads</div>,
}));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({
  dispatchHardwareKeyboardCommand: () => {},
}));
vi.mock("./WorkspaceConnectionTitle", () => ({
  WorkspaceConnectionTitle: () => null,
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: false },
    startNewTask: () => {},
  }),
}));
vi.mock("../settings/SettingsRouteScreen", () => ({
  SettingsRouteScreen: () => null,
}));
vi.mock("../settings/settings-navigation", () => ({
  openSettings: () => {},
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => mocks.demoAllowed,
  parseDemoDeepLink: () => null,
  parseDemoSceneSpec: () => null,
  setMobilePreviewDemoState: () => {},
  useMobilePreviewDemoState: () => ({
    enabled: mocks.demoEnabled,
    empty: false,
    accountMenuOpen: false,
    librarySegment: "memory",
    nowCards: [],
    bots: [],
    inbox: [],
    threads: [],
    openPrCount: 0,
    machineCount: 0,
    onlineMachineCount: 0,
    accountName: "Demo",
    accountEmail: "",
  }),
}));
vi.mock("../workspace/AccountMenuPopover", () => ({
  AccountAvatarButton: () => null,
  AccountMenuPopover: () => null,
}));
vi.mock("../workspace/BotsTabScreen", () => ({
  BotsTabScreen: () => <div data-testid="bots-tab-screen" />,
}));
vi.mock("../workspace/InboxTabScreen", () => ({
  InboxTabScreen: () => <div data-testid="inbox-tab-screen" />,
}));
vi.mock("../workspace/LibraryTabScreen", () => ({
  LibraryTabScreen: () => <div data-testid="library-tab-screen" />,
}));
vi.mock("../workspace/ThreadsTabDemoView", () => ({
  ThreadsTabDemoView: () => <div data-testid="threads-tab-demo-view">Demo Threads</div>,
}));
vi.mock("../workspace/WorkspaceTabHeader", () => ({
  WorkspaceTabHeader: ({ title }: { title: ReactNode }) => title,
  WorkspaceTabHeaderTitle: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("../workspace/ThreadsTabHeader", () => ({
  ThreadsTabHeader: () => <div data-testid="threads-tab-header" />,
}));
vi.mock("../workspace/WorkspaceMuseDock", () => ({
  WorkspaceMuseDock: () => null,
  museDockBottomClearance: () => 120,
}));
vi.mock("../workspace/WorkspaceNoTabs", () => ({
  WorkspaceNoTabs: () => null,
}));
vi.mock("../workspace/WorkspaceSectionToolbar", () => ({
  WorkspaceSectionToolbar: () => null,
}));
vi.mock("../workspace/WorkspaceSidebarTabs", () => ({
  WorkspaceSidebarTabs: () => null,
}));
vi.mock("../workspace/WorkspaceToolbar", () => ({
  WorkspaceToolbar: () => null,
}));
vi.mock("../workspace/navigation-tabs", () => ({
  WORKSPACE_TAB_LABELS: {
    bots: "Bots",
    threads: "Threads",
    inbox: "Inbox",
    library: "Library",
  },
  useEnabledNavigationTabs: () => ["bots", "threads", "inbox", "library"],
}));
vi.mock("../workspace/useSelectWorkspaceTab", () => ({
  useSelectWorkspaceTab: () => () => {},
}));
vi.mock("../workspace/useSystemWorkspaceTabBar", () => ({
  useCompactWorkspaceTabs: () => false,
  useSidebarWorkspaceTabs: () => false,
  useSystemWorkspaceTabBar: () => false,
}));
vi.mock("../workspace/useWorkspaceSurface", () => ({
  useWorkspaceSurface: () => ({ className: "bg-screen" }),
}));
vi.mock("../workspace/WorkspaceTabsContext", () => ({
  WorkspaceTabsContext: createContext(null),
  WorkspaceTabsProvider: (props: { children?: ReactNode }) => <>{props.children}</>,
  useWorkspaceTabs: () => ({
    settingsOpen: false,
    state: initialWorkspaceTabsState(mocks.selectedTab),
    dispatch: () => {},
    getScrollOffset: () => 0,
    recordScrollOffset: () => {},
  }),
}));

const { HomeHeader } = await import("./HomeHeader");
const { WorkspaceRootScreen } = await import("../workspace/WorkspaceRootScreen");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("ThreadsTabLive", () => {
  beforeEach(() => {
    mocks.navigate.mockReset();
    mocks.demoAllowed = false;
    mocks.demoEnabled = false;
    mocks.selectedTab = "threads";
  });

  it("mounts HomeRouteScreen and never ThreadsTabDemoView on Threads tab when demo is disallowed", () => {
    // Even if demo.enabled somehow reported true, production gate must block ThreadsTabDemoView
    mocks.demoAllowed = false;
    mocks.demoEnabled = true;

    const host = document.createElement("div");
    const root = createRoot(host);
    const frames: FrameRequestCallback[] = [];
    using _frame = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => frames.push(cb));
    act(() => root.render(<WorkspaceRootScreen />));
    expect(host.querySelector('[data-testid="threads-tab-header"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="transition-rows"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="home-route-screen"]')).toBeNull();
    act(() => frames.splice(0).forEach((cb) => cb(0)));
    act(() => frames.splice(0).forEach((cb) => cb(16)));

    expect(host.querySelector('[data-testid="home-route-screen"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="threads-tab-demo-view"]')).toBeNull();
    // Phones draw the shared tab header above the live list (owner report 2026-12-04).
    const header = host.querySelector('[data-testid="threads-tab-header"]');
    expect(header).not.toBeNull();
    expect(
      header!.compareDocumentPosition(host.querySelector('[data-testid="home-route-screen"]')!) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();

    act(() => {
      root.unmount();
    });
  });

  it("omits the dropped v1 Open notes toolbar button when HomeHeader runs inside the 4-tab workspace", () => {
    const baseProps = {
      environments: [],
      projects: [],
      searchQuery: "",
      selectedEnvironmentId: null,
      selectedProjectKey: null,
      onSearchQueryChange: () => {},
      onEnvironmentChange: () => {},
      onProjectChange: () => {},
      onOpenEnvironments: () => {},
      onOpenSettings: () => {},
      onStartNewTask: () => {},
    };

    const host = document.createElement("div");
    const root = createRoot(host);

    // Inside workspace: usesWorkspaceToolbar=true -> must render nothing (no Open notes button)
    act(() => {
      root.render(<HomeHeader {...baseProps} usesWorkspaceToolbar={true} />);
    });
    expect(host.querySelector('button[aria-label="Open notes"]')).toBeNull();
    expect(host.innerHTML).toBe("");

    // Standalone legacy caller: usesWorkspaceToolbar=false -> keeps Open notes button
    act(() => {
      root.render(<HomeHeader {...baseProps} usesWorkspaceToolbar={false} />);
    });
    expect(host.querySelector('button[aria-label="Open notes"]')).not.toBeNull();

    act(() => {
      root.unmount();
    });
  });
});
