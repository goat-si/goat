// @vitest-environment jsdom
import { act, createContext, useEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const keyboardStateSpy = vi.fn(() => 0);

// MUX-4 children render nothing here.
vi.mock("./ThreadsTerminalsView", () => ({ ThreadsTerminalsView: () => null }));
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
    SafeAreaProvider: ({ children }: { children: ReactNode }) => children,
    SafeAreaView: ({ children }: { children: ReactNode }) => children,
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
  return { NativeWorkspaceTabActivityContext: React.createContext(null), NativePrimaryColumnContext: React.createContext(null) };
});
vi.mock("../../native/native-layout-metrics", () => ({
  NativeColumnLayoutMetricsContext: createContext(null),
  useDeviceType: () => "phone",
  useDuoBottomBarInset: () => undefined,
  useNativeColumnLayoutMetrics: () => null,
  useNativeLayoutMetrics: () => null,
}));
vi.mock("./navigation-tabs", () => ({
  useEnabledNavigationTabs: () => ["threads", "inbox"],
  useNavigationTabOrder: () => ["threads", "inbox"],
  useHiddenNavigationTabs: () => ["bots", "library"],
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
const body = vi.hoisted(() => ({ live: 0, mounts: 0 }));
vi.mock("../home/HomeRouteScreen", () => ({
  HomeRouteScreen() {
    const [id] = useState(() => ++body.mounts);
    useEffect(() => {
      body.live++;
      return () => { body.live--; };
    }, []);
    return <div>HOME-{id}</div>;
  },
}));
vi.mock("./ThreadsTabHeader", () => ({ ThreadsTabHeader: () => <header>Threads</header> }));
vi.mock("./WorkspaceTabHeader", () => ({
  WorkspaceTabHeader: ({ title }: { title: ReactNode }) => title,
  WorkspaceTabHeaderTitle: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./WorkspaceMuseDock", () => ({
  WorkspaceMuseDock: () => <footer>Dock</footer>,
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

vi.mock("@react-navigation/elements", () => ({ HeaderHeightContext: createContext(undefined) }));
vi.mock("../../native/NativeLayoutObserver", () => ({ NativeLayoutObserver: () => null }));

import { NativeColumnContent } from "../../native/NativeColumnContent.ios";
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

import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";

it("prewarms a passive iPhone root, commits header and dock before Home, and reconnects the same body", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const frames = new Map<number, FrameRequestCallback>();
  let sequence = 0;
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    frames.set(++sequence, cb);
    return sequence;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  const flush = () => act(() => {
    const jobs = [...frames.values()];
    frames.clear();
    jobs.forEach((cb) => cb(0));
  });
  body.mounts = 0;
  const host = document.createElement("div");
  const root = createRoot(host);
  const render = (active: boolean, prewarming = false) => act(() => root.render(
    <NativeWorkspaceTabActivityContext value={{ active, prewarming, isActive: () => active }}>
      <NativeColumnContent><WorkspaceRootScreen /></NativeColumnContent>
    </NativeWorkspaceTabActivityContext>,
  ));
  try {
    render(false, true);
    flush();
    expect(body.mounts).toBe(0);
    expect(host.querySelector("footer")).toBeNull();
    render(true);
    expect(host.textContent).toContain("Threads");
    expect(host.textContent).toContain("Dock");
    expect(body.mounts).toBe(0);
    render(false);
    flush();
    expect(body.live).toBe(0);
    render(true);
    flush();
    flush();
    expect(host.textContent).toContain("HOME-1");
    expect(body.live).toBe(1);
    render(false);
    expect(body.live).toBe(0);
    render(true);
    expect(host.textContent).toContain("HOME-1");
    expect(body.live).toBe(1);
    expect(frames.size).toBe(0);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
  expect(body.live).toBe(0);
});

it("disconnects a retained detail without mounting its queries during native prewarm", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  let listeners = 0;
  function Detail() {
    useEffect(() => {
      listeners++;
      return () => { listeners--; };
    }, []);
    return <div>Detail</div>;
  }
  const render = (active: boolean, prewarming = false) => act(() => root.render(
    <NativeWorkspaceTabActivityContext value={{ active, prewarming, isActive: () => active }}>
      <NativeColumnContent><Detail /></NativeColumnContent>
    </NativeWorkspaceTabActivityContext>,
  ));
  try {
    render(false, true);
    expect(listeners).toBe(0);
    render(true);
    expect(listeners).toBe(1);
    render(false);
    expect(listeners).toBe(0);
    render(true);
    expect(listeners).toBe(1);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
  expect(listeners).toBe(0);
});
