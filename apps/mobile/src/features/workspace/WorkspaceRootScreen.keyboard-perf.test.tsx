// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const keyboardStateSpy = vi.fn(() => 0);

// MUX-4 children render nothing here.
vi.mock("./ThreadsTerminalsView", () => ({ ThreadsTerminalsView: () => null }));
vi.mock("./NewChatOrTerminalSheet", () => ({ NewChatOrTerminalSheet: () => null }));
vi.mock("../terminal/NewTerminalSheet", () => ({ NewTerminalSheet: () => null }));
vi.mock("./ThreadsTabFilterChips", () => ({ ThreadsTabFilterChips: () => null }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios", Version: "18.0", select: (s: Record<string, unknown>) => s.ios },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  useWindowDimensions: () => ({ width: 393, height: 852, scale: 3, fontScale: 1 }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (state: { height: number; isVisible: boolean }) => unknown) => {
    keyboardStateSpy();
    return selector({ height: 0, isVisible: false });
  },
}));
vi.mock("react-native-safe-area-context", async () => {
  const React = await import("react");
  const insets = { top: 47, bottom: 34, left: 0, right: 0 };
  return {
    SafeAreaInsetsContext: React.createContext(insets),
    useSafeAreaInsets: () => insets,
  };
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
    startNewTask: vi.fn(),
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
vi.mock("./useWorkspaceSurface", () => ({
  useWorkspaceSurface: () => ({ className: "bg-screen" }),
}));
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
vi.mock("../home/HomeRouteScreen", () => ({ HomeRouteScreen: () => <div>HOME</div> }));
vi.mock("./ThreadsTabHeader", () => ({ ThreadsTabHeader: () => null }));
vi.mock("./WorkspaceMuseDock", () => ({
  WorkspaceMuseDock: () => null,
  museDockBottomClearance: () => 112,
}));
vi.mock("./AccountMenuPopover", () => ({
  AccountAvatarButton: () => null,
  AccountMenuPopover: () => null,
}));
vi.mock("./BotsTabScreen", () => ({ BotsTabScreen: () => null }));
vi.mock("./InboxTabScreen", () => ({ InboxTabScreen: () => null }));
vi.mock("./LibraryTabScreen", () => ({ LibraryTabScreen: () => null }));
vi.mock("../settings/SettingsRouteScreen", () => ({ SettingsRouteScreen: () => null }));
vi.mock("./WorkspaceToolbar", () => ({ WorkspaceToolbar: () => null }));
vi.mock("./WorkspaceSectionToolbar", () => ({ WorkspaceSectionToolbar: () => null }));
vi.mock("./WorkspaceSidebarTabs", () => ({ WorkspaceSidebarTabs: () => null }));
vi.mock("./WorkspaceNoTabs", () => ({ WorkspaceNoTabs: () => null }));
vi.mock("./ThreadsTabDemoView", () => ({ ThreadsTabDemoView: () => null }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../components/CompactBrandTitle", () => ({ CompactBrandTitle: () => null }));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../home/WorkspaceConnectionTitle", () => ({ WorkspaceConnectionTitle: () => null }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({
  dispatchHardwareKeyboardCommand: vi.fn(),
}));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));

import { WorkspaceRootScreen } from "./WorkspaceRootScreen";

describe("WorkspaceRootScreen iPhone keyboard isolation", () => {
  it("does not subscribe to useKeyboardState on iPhone Muse Dock", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    keyboardStateSpy.mockClear();

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<WorkspaceRootScreen />));
      expect(keyboardStateSpy).toHaveBeenCalledTimes(0);
    } finally {
      await act(async () => root.unmount());
    }
  });
});
