// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const insetsState = vi.hoisted(() => ({ top: 0, right: 28, bottom: 0, left: 44 }));
const splitState = vi.hoisted(() => ({ usesSplitView: false }));
const captured = vi.hoisted(() => ({
  screenHeaderProps: null as null | Record<string, unknown>,
  inlineInputProps: null as null | Record<string, unknown>,
  inlineContainerStyle: null as null | Record<string, unknown>,
}));

vi.mock("react-native", () => ({
  Keyboard: { dismiss: () => {} },
  Pressable: (props: { readonly children?: ReactNode }) => <button type="button">{props.children}</button>,
  TextInput: (props: Record<string, unknown>) => {
    captured.inlineInputProps = props;
    return <input />;
  },
  useWindowDimensions: () => ({ width: 840, height: 390, fontScale: 1 }),
  View: (props: { readonly children?: ReactNode; readonly style?: Record<string, unknown> }) => {
    if (props.style && "paddingLeft" in props.style && "paddingRight" in props.style) {
      captured.inlineContainerStyle = props.style;
    }
    return <div>{props.children}</div>;
  },
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => insetsState,
}));
vi.mock("../../lib/backHandler", () => ({
  useHardwareBack: () => {},
}));
vi.mock("./useToolbarLayout", () => ({
  useToolbarLayout: () => ({ height: 56, paddingTop: 12, paddingBottom: 7 }),
}));
vi.mock("./useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ scale: 1, buttonSize: 48, iconSize: 24, smallIconSize: 16 }),
}));
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: () => null,
}));
vi.mock("../../features/layout/adaptive-workspace-context", () => ({
  useAdaptiveWorkspaceLayout: () => ({ layout: { usesSplitView: splitState.usesSplitView } }),
}));
vi.mock("../../features/layout/workspace-sidebar-toolbar", () => ({
  AndroidWorkspaceSidebarButton: () => <button type="button">Sidebar</button>,
}));
vi.mock("../../features/settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeVariables: { "--color-header": "#f1f2f4" },
  }),
}));
vi.mock("./AndroidScreenHeader", () => ({
  AndroidScreenHeader: (props: Record<string, unknown>) => {
    captured.screenHeaderProps = props;
    return <div data-testid="android-screen-header" />;
  },
}));
vi.mock("./AndroidAnchoredMenu", () => ({
  AndroidAnchoredMenu: (props: { readonly children: (open: () => void) => ReactNode }) => (
    <div>{props.children(() => {})}</div>
  ),
}));
vi.mock("./ScreenHeaderButton.android", () => ({
  ScreenHeaderButton: () => <button type="button" />,
}));
vi.mock("./AppSymbol", () => ({
  SymbolView: () => <span />,
}));
vi.mock("./Menu", () => ({
  Menu: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("./SearchField", () => ({
  SearchField: () => <input />,
}));

import { AppBar } from "./AppBar.android";

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  splitState.usesSplitView = false;
  insetsState.left = 44;
  insetsState.right = 28;
  captured.screenHeaderProps = null;
  captured.inlineInputProps = null;
  captured.inlineContainerStyle = null;
});

describe("AppBar.android unified overflow, cutout insets, and focus tint", () => {
  it("merges TerminalHeader's trailing terminal menu as overflowMenu and omits leading sidebar slot on phones", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <AppBar
          title="Terminal"
          onBack={() => {}}
          actions={[
            { accessibilityLabel: "Browse mode", icon: "eye", onPress: () => {} },
            { accessibilityLabel: "Close terminal", icon: "trash", onPress: () => {} },
          ]}
          menus={[
            {
              title: "Terminal options",
              icon: "terminal",
              items: [{ id: "new", title: "Open new terminal", onPress: () => {} }],
            },
          ]}
        />,
      );
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.screenHeaderProps?.overflowMenu).toMatchObject({
      title: "Terminal options",
      icon: "terminal",
    });
    expect(captured.screenHeaderProps?.leadingMenus).toBeUndefined();
    expect(captured.screenHeaderProps?.trailingSlotCount).toBe(0);
    expect(captured.screenHeaderProps?.leadingIsSplitSidebar).toBe(true);
  });

  it("keeps non-ellipsis filter menus as leadingMenus without hijacking overflowMenu", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <AppBar
          title="Archived"
          menus={[
            {
              title: "Filter",
              icon: "line.3.horizontal.decrease.circle",
              items: [{ id: "all", title: "All", onPress: () => {} }],
            },
          ]}
        />,
      );
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.screenHeaderProps?.overflowMenu).toBeUndefined();
    expect(captured.screenHeaderProps?.leadingMenus).toBeDefined();
    expect(captured.screenHeaderProps?.trailingSlotCount).toBe(1);
  });

  it("applies landscape horizontal cutout padding and explicit Recessed Precision focus tint to inline search", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => {
      root.render(
        <AppBar
          title="Search"
          search={{
            mode: "inline",
            value: "",
            placeholder: "Search threads",
            onChangeText: () => {},
          }}
        />,
      );
    });
    cleanup = () => act(async () => root.unmount());

    expect(captured.inlineContainerStyle).toMatchObject({
      paddingLeft: 12 + 44,
      paddingRight: 12 + 28,
    });
    expect(captured.inlineInputProps).toMatchObject({
      selectionColorClassName: "accent-focus/32",
      cursorColorClassName: "accent-focus",
      selectionHandleColorClassName: "accent-focus",
      underlineColorAndroid: "transparent",
    });
  });
});
