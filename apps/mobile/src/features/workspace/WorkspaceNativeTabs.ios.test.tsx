// @vitest-environment jsdom
import * as NodeFS from "node:fs";
import Module from "node:module";
import * as NodePath from "node:path";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { NativeWorkspaceModeContext } from "../../native/v5-workspace-context";
import { WorkspaceTabsContext } from "./WorkspaceTabsContext";
import {
  initialWorkspaceTabsState,
  museDockBottomClearance,
  resolveWorkspaceTabBottomClearance,
} from "./workspace-tabs-state";
import { createSidebarHeaderItems } from "../threads/sidebar-native-header-items";
import { createNativeComposerTheme } from "../../lib/nativeComposerTheme";
import { getMobileThemeVariables } from "../../lib/mobileTheme";

const state = vi.hoisted(() => ({
  deviceType: "pad" as "pad" | "phone",
  usesSplitView: true,
  listPaneWidth: 320 as number | null,
  sidebarTabProps: null as Record<string, unknown> | null,
  containerStyle: null as Record<string, unknown> | null,
}));

function MockWorkspaceSidebarTabs(props: Record<string, unknown>) {
  state.sidebarTabProps = props;
  return <div data-testid="workspace-sidebar-tabs" />;
}

vi.mock("react-native", () => ({
  Platform: { OS: "ios", isPad: true },
  View: ({
    children,
    style,
  }: {
    readonly children?: ReactNode;
    readonly style?: Record<string, unknown>;
  }) => {
    if (style && style.height === 128) {
      state.containerStyle = style;
    }
    return <div data-height={style?.height as number | undefined}>{children}</div>;
  },
  useWindowDimensions: () => ({ width: 1194, height: 834 }),
}));

vi.mock("react-native-screens", () => ({
  Tabs: {
    Host: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
    Screen: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  },
}));

vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (value: string) => value }));
vi.mock("./navigation-tabs", () => ({
  NAVIGATION_TAB_ICONS: {
    bots: "bubble.left.and.bubble.right",
    threads: "text.alignleft",
    inbox: "tray",
    library: "square.grid.2x2",
  },
  useEnabledNavigationTabs: () => ["bots", "threads", "inbox", "library"] as const,
}));
vi.mock("./useSystemWorkspaceTabBar", () => ({
  useCompactWorkspaceTabs: () => false,
  useSystemWorkspaceTabBar: () => false,
}));
vi.mock("../../components/RenderErrorBoundary", () => ({
  RenderErrorBoundary: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  RenderFailureView: () => null,
}));
vi.mock("../../components/ui/useControlTheme", () => ({
  useControlTheme: () => ({ colors: { "--color-primary": "#f1f2f5" } }),
}));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => state.deviceType,
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: {
      usesSplitView: state.usesSplitView,
      listPaneWidth: state.listPaneWidth,
      primarySidebarOverlaysContent: false,
    },
    startNewTask: vi.fn(),
  }),
}));
vi.mock("./useSelectWorkspaceTab", () => ({
  useSelectWorkspaceTab: () => vi.fn(),
}));
vi.mock("./WorkspaceSidebarTabs", () => ({
  WorkspaceSidebarTabs: (props: Record<string, unknown>) => {
    state.sidebarTabProps = props;
    return <div data-testid="workspace-sidebar-tabs" />;
  },
}));

import { WorkspaceNativeTabs } from "./WorkspaceNativeTabs.ios";

function renderTabs(nativeWorkspace: boolean, hidden = false) {
  state.sidebarTabProps = null;
  state.containerStyle = null;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const originalLoad = (Module as unknown as { _load: (id: string, ...args: unknown[]) => unknown })._load;
  const loadSpy = vi
    .spyOn(Module as unknown as { _load: (id: string, ...args: unknown[]) => unknown }, "_load")
    .mockImplementation((id: string, ...args: unknown[]) => {
      if (id === "./WorkspaceSidebarTabs") {
        return { WorkspaceSidebarTabs: MockWorkspaceSidebarTabs };
      }
      return originalLoad.call(Module, id, ...args);
    });
  const host = document.createElement("div");
  const root = createRoot(host);
  const workspace = {
    state: initialWorkspaceTabsState("bots"),
    dispatch: vi.fn(),
    isTabActive: () => true,
    bottomClearance: 96,
    settingsOpen: false,
    getScrollOffset: () => 0,
    recordScrollOffset: vi.fn(),
  };
  try {
    act(() => {
      root.render(
        <NativeWorkspaceModeContext value={nativeWorkspace}>
          <WorkspaceTabsContext value={workspace}>
            <WorkspaceNativeTabs hidden={hidden}>{() => <div>TabContent</div>}</WorkspaceNativeTabs>
          </WorkspaceTabsContext>
        </NativeWorkspaceModeContext>,
      );
    });
    return { containerStyle: state.containerStyle, sidebarTabProps: state.sidebarTabProps };
  } finally {
    loadSpy.mockRestore();
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
}

describe("WorkspaceNativeTabs iPad JS-split vs native-columns placement", () => {
  it("spans full right-pane width and centers the tab bar on pre-iOS 26 JS-split iPad (never half-width listPaneWidth)", () => {
    state.deviceType = "pad";
    state.usesSplitView = true;
    state.listPaneWidth = 320;
    const { containerStyle, sidebarTabProps } = renderTabs(false);
    expect(containerStyle).toEqual({
      position: "absolute",
      left: 0,
      right: 0,
      bottom: 0,
      height: 128,
    });
    expect(sidebarTabProps).toMatchObject({
      centered: true,
      compact: false,
      reserveComposeSpace: false,
    });
  });

  it("preserves listPaneWidth primary-column alignment on native iOS 26+ iPad split columns", () => {
    state.deviceType = "pad";
    state.usesSplitView = true;
    state.listPaneWidth = 320;
    const { containerStyle, sidebarTabProps } = renderTabs(true);
    expect(containerStyle).toEqual({
      position: "absolute",
      left: 0,
      bottom: 0,
      width: 320,
      height: 128,
    });
    expect(sidebarTabProps).toMatchObject({
      centered: false,
      compact: false,
      reserveComposeSpace: false,
    });
  });
  it("hides the JS-split iPad floating tab bar when a detail route is pushed (hidden=true)", () => {
    state.deviceType = "pad";
    state.usesSplitView = true;
    state.listPaneWidth = 320;
    const { containerStyle, sidebarTabProps } = renderTabs(false, true);
    expect(containerStyle).toBeNull();
    expect(sidebarTabProps).toBeNull();
  });

  it("keeps ThreadNavigationSidebar on automatic scroll insets across all iOS versions to prevent Search clipping", () => {
    const sidebarSource = NodeFS.readFileSync(
      NodePath.resolve(import.meta.dirname, "../threads/ThreadNavigationSidebar.tsx"),
      "utf8",
    );
    expect(sidebarSource).toContain('contentInsetAdjustmentBehavior="automatic"');
    expect(sidebarSource).not.toContain('NATIVE_LIQUID_GLASS_SUPPORTED ? "automatic" : "never"');
  });
});

describe("Wave 4A pre-iOS 26 Recessed Precision helpers", () => {
  it("uses workspace bottomClearance on iPad instead of over-padding with phone MuseDock clearance", () => {
    const ipadClearance = resolveWorkspaceTabBottomClearance({
      platform: "ios",
      bottomInset: 20,
      showsComposer: true,
      usesFloatingDock: false,
      workspaceBottomClearance: 100,
    });
    expect(ipadClearance).toBe(100);

    const phoneWithContext = resolveWorkspaceTabBottomClearance({
      platform: "ios",
      bottomInset: 34,
      showsComposer: true,
      usesFloatingDock: true,
      workspaceBottomClearance: 16,
    });
    expect(phoneWithContext).toBe(
      museDockBottomClearance({ bottomInset: 34, showsComposer: true }),
    );

    const phoneFallback = resolveWorkspaceTabBottomClearance({
      platform: "ios",
      bottomInset: 34,
      showsComposer: true,
      workspaceBottomClearance: 16,
    });
    expect(phoneFallback).toBe(museDockBottomClearance({ bottomInset: 34, showsComposer: true }));
  });

  it("threads explicit neutral tint onto sidebar Filter and Settings header items", () => {
    const items = createSidebarHeaderItems({
      filterIcon: "line.3.horizontal.decrease.circle",
      filterMenu: { title: "Filter", items: [] },
      onOpenSettings: vi.fn(),
      tintColor: "#f1f2f5",
    });
    expect(items).toHaveLength(2);
    for (const item of items) {
      expect("tintColor" in item ? item.tintColor : undefined).toBe("#f1f2f5");
    }
  });

  it("provides neutral primary tint in native composer theme instead of Apple systemBlue", () => {
    const darkVars = getMobileThemeVariables("goat-code", "dark");
    const theme = createNativeComposerTheme(darkVars);
    expect(theme.tint).toBe(darkVars["--color-primary"]);
    expect(theme.tint.toLowerCase()).not.toBe("#007aff");
  });
});
