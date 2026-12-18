// @vitest-environment jsdom
import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { SafeGTContext, type SafeGTFn } from "../../i18n/safeGT";
import ko from "../../i18n/translations/ko.json";

const state = vi.hoisted(() => ({
  device: "pad",
  settingsOpen: false,
  selectedTab: "threads" as "bots" | "threads" | "inbox" | "library",
  enabledTabs: ["bots", "threads", "inbox", "library"] as string[],
  nativeOptions: null as {
    readonly title?: string;
    readonly headerTitle?: () => ReactNode;
    readonly headerLeft?: unknown;
    readonly unstable_headerLeftItems?: () => ReadonlyArray<Record<string, unknown>>;
    readonly optionsVersion?: readonly unknown[];
  } | null,
  demoAllowed: false,
  sceneReads: 0,
  appState: "active",
  appStateListeners: new Set<() => void>(),
}));

vi.mock("../terminal/NewTerminalSheet", () => ({ NewTerminalSheet: () => null }));
vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) =>
    name === "GoatNativeControls"
      ? {
          getShowcaseScene: () => {
            state.sceneReads += 1;
            return null;
          },
        }
      : null,
}));
vi.mock("expo-linking", () => ({
  getInitialURL: async () => null,
  addEventListener: () => ({ remove: () => {} }),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn() }),
}));
vi.mock("react-native", () => ({
  AppState: {
    get currentState() {
      return state.appState;
    },
    addEventListener: (_type: string, listener: () => void) => {
      state.appStateListeners.add(listener);
      return { remove: () => state.appStateListeners.delete(listener) };
    },
  },
  Platform: { OS: "ios" },
  View: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
  useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: () => 0,
}));
vi.mock("react-native-safe-area-context", async () => {
  const React = await import("react");
  return {
    SafeAreaInsetsContext: React.createContext({ top: 0, right: 0, bottom: 0, left: 0 }),
    useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
  };
});
vi.mock("../../components/CompactBrandTitle", () => ({
  CompactBrandTitle: (props: { readonly accessibilityLabel?: string }) =>
    createElement("span", { "data-testid": "brand", "aria-label": props.accessibilityLabel }, "GOAT"),
}));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: (props: {
    readonly optionsVersion?: readonly unknown[];
    readonly options: {
      readonly title?: string;
      readonly headerTitle?: () => ReactNode;
      readonly headerLeft?: unknown;
      readonly unstable_headerLeftItems?: () => ReadonlyArray<Record<string, unknown>>;
    };
  }) => {
    state.nativeOptions = {
      title: props.options.title,
      headerTitle: props.options.headerTitle,
      headerLeft: props.options.headerLeft,
      unstable_headerLeftItems: props.options.unstable_headerLeftItems,
      optionsVersion: props.optionsVersion,
    };
    return createElement(
      "header",
      { "data-testid": "native-header" },
      createElement("h1", null, props.options.title),
      props.options.headerTitle ? props.options.headerTitle() : null,
    );
  },
}));
vi.mock("../../native/v5-workspace-context", async () => {
  const React = await import("react");
  return { NativePrimaryColumnContext: React.createContext(null) };
});
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("./useWorkspaceSurface", () => ({ useWorkspaceSurface: () => ({ className: "" }) }));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => state.device,
  useDuoBottomBarInset: () => 0,
  useNativeColumnLayoutMetrics: () => null,
  useNativeLayoutMetrics: () => null,
}));
vi.mock("../home/deferredHomeRouteScreen", () => ({
  HomeRouteScreen: ({ onNewTerminal }: { onNewTerminal?: () => void }) =>
    createElement("div", { "data-testid": onNewTerminal ? "phone-home" : "native-home" }),
}));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({
  dispatchHardwareKeyboardCommand: vi.fn(),
}));
vi.mock("../home/WorkspaceConnectionTitle", () => ({
  WorkspaceConnectionTitle: (props: { readonly brand: ReactNode }) =>
    createElement("div", { "data-testid": "connection-title" }, props.brand),
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: false },
    startNewTask: vi.fn(),
  }),
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => state.demoAllowed,
  parseDemoDeepLink: () => null,
  parseDemoSceneSpec: () => null,
  setMobilePreviewDemoState: vi.fn(),
  useMobilePreviewDemoState: () => ({ enabled: false, accountName: "G" }),
}));
vi.mock("./AccountMenuPopover", () => ({
  AccountAvatarButton: () => null,
  AccountMenuPopover: () => null,
}));
vi.mock("./BotsTabScreen", () => ({ BotsTabScreen: () => null }));
vi.mock("./InboxTabScreen", () => ({ InboxTabScreen: () => null }));
vi.mock("./LibraryTabScreen", () => ({ LibraryTabScreen: () => null }));
vi.mock("./ThreadsTabDemoView", () => ({ ThreadsTabDemoView: () => null }));
vi.mock("./ThreadsTabHeader", () => ({ ThreadsTabHeader: () => null }));
vi.mock("./WorkspaceTabHeader", () => ({
  WorkspaceTabHeader: ({ title }: { title: ReactNode }) => title,
  WorkspaceTabHeaderTitle: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./WorkspaceMuseDock", () => ({
  WorkspaceMuseDock: () => null,
  museDockBottomClearance: () => 0,
}));
vi.mock("./WorkspaceNoTabs", () => ({ WorkspaceNoTabs: () => null }));
vi.mock("./WorkspaceSectionToolbar", () => ({ WorkspaceSectionToolbar: () => null }));
vi.mock("./WorkspaceSidebarTabs", () => ({ WorkspaceSidebarTabs: () => null }));
vi.mock("./WorkspaceToolbar", () => ({ WorkspaceToolbar: () => null }));
vi.mock("../settings/SettingsRouteScreen", () => ({ SettingsRouteScreen: () => null }));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("./navigation-tabs", () => ({
  useEnabledNavigationTabs: () => state.enabledTabs,
}));
vi.mock("./useSystemWorkspaceTabBar", () => ({
  useCompactWorkspaceTabs: () => false,
  useSidebarWorkspaceTabs: () => false,
  useSystemWorkspaceTabBar: () => false,
}));
vi.mock("./useSelectWorkspaceTab", () => ({ useSelectWorkspaceTab: () => vi.fn() }));
vi.mock("./connection-surface", () => ({ useConnectionSurfaceTab: () => {} }));
vi.mock("./WorkspaceTabsContext", async () => {
  const React = await import("react");
  const context = React.createContext<unknown>(null);
  return {
    WorkspaceTabsContext: context,
    WorkspaceTabsProvider: ({ children }: { readonly children?: ReactNode }) => children,
    useWorkspaceTabs: () => ({
      settingsOpen: state.settingsOpen,
      dispatch: vi.fn(),
      state: {
        selectedTab: state.selectedTab,
        selectionRevision: 1,
        tabs: {
          bots: { searchMode: "resting" },
          threads: { searchMode: "resting" },
          inbox: { searchMode: "resting" },
          library: { searchMode: "resting" },
          settings: { searchMode: "resting" },
        },
      },
    }),
  };
});

import { WorkspaceRootScreen } from "./WorkspaceRootScreen";

const koGT: SafeGTFn = (source, vars) => {
  const translated = (ko as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })];
  if (!translated) return `[missing: ${source}]`;
  return vars
    ? formatMessage(translated, { locales: "ko", variables: vars as Record<string, string | number> })
    : translated;
};

describe("WorkspaceRootScreen V-22 iOS native title localization", () => {
  let container: HTMLDivElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    state.settingsOpen = false;
    state.selectedTab = "threads";
    state.enabledTabs = ["bots", "threads", "inbox", "library"];
    state.nativeOptions = null;
    container = document.createElement("div");
    document.body.append(container);
  });

  afterEach(() => {
    container.remove();
  });

  it.each(["pad", "duo-unfolded", "duo-folded"])("keeps a single native home on %s", async (device) => {
    state.device = device;
    const root = createRoot(container);
    try {
      await act(async () =>
        root.render(createElement(SafeGTContext, { value: koGT }, createElement(WorkspaceRootScreen))),
      );
      expect(container.querySelectorAll('[data-testid="native-home"]')).toHaveLength(1);
      expect(container.querySelector('[data-testid="phone-home"]')).toBeNull();
    } finally {
      await act(async () => root.unmount());
      state.device = "pad";
    }
  });

  it("localizes iOS native title, optionsVersion, and brand accessibilityLabel for tabs, Settings, and Navigation", async () => {
    const root = createRoot(container);

    await act(async () =>
      root.render(createElement(SafeGTContext, { value: koGT }, createElement(WorkspaceRootScreen))),
    );
    expect(state.nativeOptions?.title).toBe("스레드");
    expect(state.nativeOptions?.optionsVersion).toContain("스레드");
    expect(container.querySelector('[data-testid="brand"]')?.getAttribute("aria-label")).toBe(
      "GOAT, 스레드",
    );

    state.settingsOpen = true;
    await act(async () =>
      root.render(createElement(SafeGTContext, { value: koGT }, createElement(WorkspaceRootScreen))),
    );
    expect(state.nativeOptions?.title).toBe("설정");
    expect(state.nativeOptions?.optionsVersion).toContain("설정");

    state.settingsOpen = false;
    state.enabledTabs = [];
    await act(async () =>
      root.render(createElement(SafeGTContext, { value: koGT }, createElement(WorkspaceRootScreen))),
    );
    expect(state.nativeOptions?.title).toBe("탐색");
    expect(state.nativeOptions?.optionsVersion).toContain("탐색");
    expect(container.querySelector('[data-testid="brand"]')?.getAttribute("aria-label")).toBe(
      "GOAT, 탐색",
    );

    await act(async () => root.unmount());
  });
});

// Owner report IMG_1048: on iPadOS 26 the account avatar went through the legacy headerLeft path,
// which V5StackHeader turns into a custom bar item that keeps UIKit's shared glass background. The
// glass drew a lopsided white capsule around the left-aligned dark circle and clipped it flat.
describe("WorkspaceRootScreen iOS native header account avatar", () => {
  let container: HTMLDivElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    state.device = "pad";
    state.settingsOpen = false;
    state.selectedTab = "threads";
    state.enabledTabs = ["bots", "threads", "inbox", "library"];
    state.nativeOptions = null;
    container = document.createElement("div");
    document.body.append(container);
  });

  afterEach(() => {
    container.remove();
  });

  async function renderRoot(root: ReturnType<typeof createRoot>) {
    await act(async () =>
      root.render(createElement(SafeGTContext, { value: koGT }, createElement(WorkspaceRootScreen))),
    );
  }

  it("draws the avatar as its own leading item without the shared glass background", async () => {
    const root = createRoot(container);
    try {
      await renderRoot(root);
      expect(state.nativeOptions?.headerLeft).toBeUndefined();
      const items = state.nativeOptions?.unstable_headerLeftItems?.() ?? [];
      expect(items).toHaveLength(1);
      const [item] = items;
      expect(item).toMatchObject({
        type: "custom",
        identifier: "workspace-account",
        hidesSharedBackground: true,
      });
      const element = item!.element as { readonly props: Record<string, unknown> };
      expect(element.props.variant).toBe("nativeHeader");
      expect(element.props.label).toBe("G");
      expect(typeof element.props.onPress).toBe("function");
      // The initial is part of optionsVersion, so a renamed demo account refreshes the item.
      expect(state.nativeOptions?.optionsVersion).toContain("G");
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("leaves the leading side empty while Settings is open", async () => {
    state.settingsOpen = true;
    const root = createRoot(container);
    try {
      await renderRoot(root);
      expect(state.nativeOptions?.headerLeft).toBeUndefined();
      expect(state.nativeOptions?.unstable_headerLeftItems?.()).toEqual([]);
    } finally {
      await act(async () => root.unmount());
    }
  });
});

describe("WorkspaceRootScreen showcase scene poll", () => {
  const setAppState = (next: string) => {
    state.appState = next;
    for (const listener of state.appStateListeners) listener();
  };

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.useFakeTimers();
    state.settingsOpen = false;
    state.selectedTab = "threads";
    state.enabledTabs = ["bots", "threads", "inbox", "library"];
    state.demoAllowed = true;
    state.sceneReads = 0;
    state.appState = "active";
  });

  afterEach(() => {
    state.demoAllowed = false;
    vi.useRealTimers();
  });

  it("stops polling the scene file while the app is not active and resumes on return", async () => {
    const root = createRoot(document.createElement("div"));
    await act(async () =>
      root.render(createElement(SafeGTContext, { value: koGT }, createElement(WorkspaceRootScreen))),
    );
    act(() => vi.advanceTimersByTime(900));
    expect(state.sceneReads).toBe(4);

    act(() => setAppState("background"));
    act(() => vi.advanceTimersByTime(30_000));
    expect(state.sceneReads, "scene reads in the background").toBe(4);

    act(() => setAppState("active"));
    act(() => vi.advanceTimersByTime(300));
    expect(state.sceneReads).toBe(6);
    await act(async () => root.unmount());
  });
});
