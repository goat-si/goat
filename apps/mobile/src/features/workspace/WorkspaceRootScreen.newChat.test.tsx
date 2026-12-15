// @vitest-environment jsdom
// Owner request 2026-12-12: on the phone, Compose / New chat on Threads opens a new chat at once. Threads has its own
// Terminals filter for terminals, so there is no Chat-or-Terminal picker; that filter's + still opens the launcher.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  startNewTask: vi.fn(),
  newTaskButtons: [] as Array<{ readonly from: string; readonly onNewTask?: () => void }>,
  dock: null as null | { onNewTask: () => void; onNewTerminal?: () => void; composer?: string },
}));

vi.mock("../terminal/NewTerminalSheet", () => ({
  NewTerminalSheet: () => <div data-testid="new-terminal-sheet" />,
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios", Version: "18.0", select: (s: Record<string, unknown>) => s.ios },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  useWindowDimensions: () => ({ width: 393, height: 852, scale: 3, fontScale: 1 }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (state: { height: number; isVisible: boolean }) => unknown) =>
    selector({ height: 0, isVisible: false }),
}));
vi.mock("react-native-safe-area-context", async () => {
  const React = await import("react");
  const insets = { top: 47, bottom: 34, left: 0, right: 0 };
  return { SafeAreaInsetsContext: React.createContext(insets), useSafeAreaInsets: () => insets };
});
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn(), setParams: vi.fn() }),
}));
vi.mock("expo", () => ({ requireOptionalNativeModule: () => null }));
vi.mock("expo-linking", () => ({
  getInitialURL: async () => null,
  addEventListener: () => ({ remove: () => {} }),
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: false, variant: "compact" },
    startNewTask: mocks.startNewTask,
  }),
}));
vi.mock("../../native/v5-workspace-context", async () => {
  const React = await import("react");
  return { NativePrimaryColumnContext: React.createContext(null) };
});
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useDuoBottomBarInset: () => undefined,
  useNativeColumnLayoutMetrics: () => null,
  useNativeLayoutMetrics: () => null,
}));
vi.mock("./navigation-tabs", () => ({
  useEnabledNavigationTabs: () => ["threads", "inbox"],
  useNavigationTabOrder: () => ["threads", "inbox"],
  useHiddenNavigationTabs: () => [],
}));
vi.mock("./useWorkspaceSurface", () => ({ useWorkspaceSurface: () => ({ className: "bg-screen" }) }));
vi.mock("./useSystemWorkspaceTabBar", () => ({
  useCompactWorkspaceTabs: () => false,
  useSidebarWorkspaceTabs: () => false,
  useSystemWorkspaceTabBar: () => false,
}));
vi.mock("./useSelectWorkspaceTab", () => ({ useSelectWorkspaceTab: () => vi.fn() }));
vi.mock("./connection-surface", () => ({ useConnectionSurfaceTab: () => {} }));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => false,
  parseDemoDeepLink: () => null,
  parseDemoSceneSpec: () => null,
  setMobilePreviewDemoState: () => {},
  useMobilePreviewDemoState: () => ({ enabled: false, accountName: "G" }),
}));
vi.mock("../home/deferredHomeRouteScreen", () => ({
  HomeRouteScreen: ({ onNewTerminal }: { onNewTerminal?: () => void }) => (
    <div data-testid={onNewTerminal ? "phone-home" : "native-home"} />
  ),
}));
vi.mock("./ThreadsTabHeader", () => ({ ThreadsTabHeader: () => null }));
vi.mock("./WorkspaceTabHeader", () => ({
  WorkspaceTabHeader: ({ title }: { title: ReactNode }) => title,
  WorkspaceTabHeaderTitle: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./WorkspaceMuseDock", () => ({
  WorkspaceMuseDock: (props: { onNewTask: () => void; onNewTerminal?: () => void; composer?: string }) => {
    mocks.dock = props;
    mocks.newTaskButtons.push({ from: "dock", onNewTask: props.onNewTask });
    return null;
  },
  museDockBottomClearance: () => 112,
}));
vi.mock("./AccountMenuPopover", () => ({ AccountAvatarButton: () => null, AccountMenuPopover: () => null }));
vi.mock("./BotsTabScreen", () => ({ BotsTabScreen: () => null }));
vi.mock("./InboxTabScreen", () => ({ InboxTabScreen: () => null }));
vi.mock("./LibraryTabScreen", () => ({ LibraryTabScreen: () => null }));
vi.mock("../settings/SettingsRouteScreen", () => ({ SettingsRouteScreen: () => null }));
vi.mock("./WorkspaceToolbar", () => ({
  WorkspaceToolbar: (props: { onNewTask?: () => void }) => {
    mocks.newTaskButtons.push({ from: "toolbar", onNewTask: props.onNewTask });
    return null;
  },
}));
vi.mock("./WorkspaceSectionToolbar", () => ({
  WorkspaceSectionToolbar: (props: { onNewTask?: () => void }) => {
    mocks.newTaskButtons.push({ from: "section toolbar", onNewTask: props.onNewTask });
    return null;
  },
}));
vi.mock("./WorkspaceSidebarTabs", () => ({ WorkspaceSidebarTabs: () => null }));
vi.mock("./WorkspaceNoTabs", () => ({ WorkspaceNoTabs: () => null }));
vi.mock("./ThreadsTabDemoView", () => ({ ThreadsTabDemoView: () => null }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../components/CompactBrandTitle", () => ({ CompactBrandTitle: () => null }));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../home/WorkspaceConnectionTitle", () => ({ WorkspaceConnectionTitle: () => null }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({ dispatchHardwareKeyboardCommand: vi.fn() }));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));

import { resetThreadsTabFilterForTests, setThreadsTabFilter } from "./threadsTabFilter";
import { WorkspaceRootScreen } from "./WorkspaceRootScreen";

async function renderRoot() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mocks.startNewTask.mockReset();
  mocks.newTaskButtons = [];
  mocks.dock = null;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<WorkspaceRootScreen route={{ params: { tab: "threads" } }} />));
  return { container, unmount: () => act(() => root.unmount()) };
}

afterEach(() => resetThreadsTabFilterForTests());

describe("iPhone Threads Compose", () => {
  it("starts a new chat at once from every Compose button, with no Chat-or-Terminal picker", async () => {
    const view = await renderRoot();
    try {
    const buttons = mocks.newTaskButtons.filter((button) => button.onNewTask !== undefined);
    expect(buttons.map((button) => button.from)).toContain("dock");
    for (const button of buttons) {
      mocks.startNewTask.mockReset();
      await act(async () => button.onNewTask!());
      expect(mocks.startNewTask, button.from).toHaveBeenCalledTimes(1);
    }
    expect(view.container.querySelector('[data-testid="new-terminal-sheet"]')).toBeNull();
    } finally {
      view.unmount();
    }
  });

  it("keeps the Terminals filter's + on the terminal launcher", async () => {
    const frames: FrameRequestCallback[] = [];
    using _frame = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => frames.push(cb));
    setThreadsTabFilter("terminals");
    const view = await renderRoot();
    try {
      expect(view.container.querySelector('[data-testid="phone-home"]')).toBeNull();
      act(() => frames.splice(0).forEach((cb) => cb(0)));
      act(() => frames.splice(0).forEach((cb) => cb(16)));
      const home = view.container.querySelector('[data-testid="phone-home"]');
      expect(home).not.toBeNull();
      expect(mocks.dock?.composer).toBe("terminal");
      await act(async () => setThreadsTabFilter("all"));
      expect(view.container.querySelector('[data-testid="phone-home"]')).toBe(home);
      expect(mocks.dock?.composer).toBe("thread");
      await act(async () => setThreadsTabFilter("terminals"));
      await act(async () => mocks.dock!.onNewTerminal!());
      expect(view.container.querySelector('[data-testid="new-terminal-sheet"]')).not.toBeNull();
      expect(mocks.startNewTask).not.toHaveBeenCalled();
    } finally {
      view.unmount();
    }
  });
});
