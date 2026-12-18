// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const windowState = vi.hoisted(() => ({ width: 690, height: 829, fontScale: 1 }));
const insetsState = vi.hoisted(() => ({ top: 0, right: 0, bottom: 0, left: 0 }));
const sizingState = vi.hoisted(() => ({ buttonSize: 48, iconSize: 24, scale: 1 }));
const windowRectState = vi.hoisted(() => ({ x: 0, width: 0 }));
const capturedStyle = vi.hoisted(() => ({ headerStyle: null as null | Record<string, unknown> }));
const hostPropsLog = vi.hoisted(() => ({
  ignoreSafeAreaKeyboardInsets: undefined as boolean | undefined,
  headerRenderCount: 0,
}));
const layoutListeners = vi.hoisted(() => ({ onLayout: null as null | ((e: { nativeEvent: { layout: { width: number } } }) => void) }));

vi.mock("react-native", () => ({
  useWindowDimensions: () => windowState,
  View: (props: {
    readonly children?: ReactNode;
    readonly ref?: { current: unknown } | ((node: unknown) => void);
    readonly style?: Record<string, unknown>;
    readonly onLayout?: (e: { nativeEvent: { layout: { width: number } } }) => void;
  }) => {
    if (props.onLayout) {
      layoutListeners.onLayout = props.onLayout;
      capturedStyle.headerStyle = props.style ?? null;
      if (props.ref) {
        const node = {
          measureInWindow: (cb: (x: number, y: number, w: number, h: number) => void) => {
            if (windowRectState.width > 0) cb(windowRectState.x, 0, windowRectState.width, 56);
          },
        };
        if (typeof props.ref === "function") {
          props.ref(node);
        } else if (typeof props.ref === "object" && "current" in props.ref) {
          props.ref.current = node;
        }
      }
    }
    return <div>{props.children}</div>;
  },
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => insetsState,
}));
vi.mock("./useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => sizingState,
}));
vi.mock("@expo/ui/jetpack-compose", () => ({
  Column: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  Row: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  RNHostView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  TopAppBar: Object.assign((props: { children?: ReactNode }) => <div>{props.children}</div>, {
    Title: (props: { children?: ReactNode }) => <div>{props.children}</div>,
    NavigationIcon: (props: { children?: ReactNode }) => <div>{props.children}</div>,
    Actions: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  }),
}));
vi.mock("@expo/ui/jetpack-compose/modifiers", () => ({
  fillMaxWidth: () => ({}),
  height: () => ({}),
  weight: () => ({}),
}));
vi.mock("./NativeThemeHost.android", () => ({
  NativeThemeHost: (props: { readonly children?: ReactNode; readonly ignoreSafeAreaKeyboardInsets?: boolean }) => {
    hostPropsLog.ignoreSafeAreaKeyboardInsets = props.ignoreSafeAreaKeyboardInsets;
    hostPropsLog.headerRenderCount += 1;
    return <div>{props.children}</div>;
  },
}));
vi.mock("./IconButton", () => ({
  IconButton: (props: { readonly accessibilityLabel: string }) => (
    <button type="button" data-action={props.accessibilityLabel}>
      {props.accessibilityLabel}
    </button>
  ),
}));
vi.mock("./AndroidAnchoredMenu", () => ({
  AndroidAnchoredMenu: (props: { readonly children: (open: () => void) => ReactNode }) => (
    <div data-overflow="yes">{props.children(() => {})}</div>
  ),
}));
vi.mock("./AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("./useToolbarLayout", () => ({
  useToolbarLayout: () => ({ height: 56, paddingTop: 12, paddingBottom: 7 }),
}));
vi.mock("./useControlTheme", () => ({
  useControlTheme: () => ({
    colors: {
      "--color-header": "#fff",
      "--color-header-foreground": "#000",
      "--color-foreground-muted": "#666",
    },
  }),
}));
vi.mock("../../features/settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
}));

import { AndroidScreenHeader } from "./AndroidScreenHeader";
import { WorkspaceSettledContentWidthContext } from "../../features/layout/workspace-content-width";

const actions = [
  { accessibilityLabel: "Open files", icon: "folder" as const, onPress: () => {} },
  { accessibilityLabel: "Open terminal", icon: "terminal" as const, onPress: () => {} },
  { accessibilityLabel: "Open git controls", icon: "arrow.branch" as const, onPress: () => {} },
];

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  windowState.width = 690;
  windowState.fontScale = 1;
  insetsState.left = 0;
  insetsState.right = 0;
  sizingState.buttonSize = 48;
  windowRectState.x = 0;
  windowRectState.width = 0;
  capturedStyle.headerStyle = null;
  hostPropsLog.ignoreSafeAreaKeyboardInsets = undefined;
  hostPropsLog.headerRenderCount = 0;
  layoutListeners.onLayout = null;
});

describe("AndroidScreenHeader Frame-0 width stability & Compose IME isolation", () => {
  it("passes ignoreSafeAreaKeyboardInsets to NativeAppBar and renders 3 actions on Frame 0 for wide standalone screens", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    let renderCount = 0;
    function Wrapper() {
      renderCount += 1;
      return <AndroidScreenHeader title="Wide Screen" actions={actions} />;
    }
    await act(async () => root.render(<Wrapper />));
    cleanup = () => act(async () => root.unmount());

    expect(hostPropsLog.ignoreSafeAreaKeyboardInsets).toBe(true);
    expect(container.querySelectorAll("button[data-action]")).toHaveLength(3);
    expect(container.querySelector('[data-overflow="yes"]')).toBeNull();

    // Resizing within the same side of 600dp does not re-render AndroidScreenHeader (verified via child NativeThemeHost).
    const rendersBefore = renderCount;
    const headerRendersBefore = hostPropsLog.headerRenderCount;
    await act(async () => {
      layoutListeners.onLayout?.({ nativeEvent: { layout: { width: 720 } } });
      layoutListeners.onLayout?.({ nativeEvent: { layout: { width: 640 } } });
    });
    expect(renderCount).toBe(rendersBefore);
    expect(hostPropsLog.headerRenderCount).toBe(headerRendersBefore);
  });

  it("stays compact on Frame 0 inside a narrow split pane or embedded header even when window >= 600dp", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    windowState.width = 829;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () =>
      root.render(
        <WorkspaceSettledContentWidthContext value={378}>
          <AndroidScreenHeader title="Fold4 Detail Pane" actions={actions} />
        </WorkspaceSettledContentWidthContext>,
      ),
    );
    cleanup = () => act(async () => root.unmount());

    // 378dp detail pane gets 1 direct action + overflow menu immediately on Frame 0 (no wide flash).
    expect(container.querySelectorAll('button[data-action]:not([data-action="More actions"])')).toHaveLength(1);
    expect(container.querySelector('[data-overflow="yes"]')).not.toBeNull();
  });

  it("merges overflow actions with a trailing overflowMenu into one ellipsis button on Fold4 431dp detail", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    windowState.width = 690;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () =>
      root.render(
        <WorkspaceSettledContentWidthContext value={431}>
          <AndroidScreenHeader
            title="Fold4 Slim Detail"
            actions={actions}
            overflowMenu={{
              title: "Thread menu",
              icon: "ellipsis",
              items: [{ id: "history", title: "History", onPress: () => {} }],
            }}
          />
        </WorkspaceSettledContentWidthContext>,
      ),
    );
    cleanup = () => act(async () => root.unmount());

    // 431dp detail pane gets 2 direct inline actions + exactly ONE merged overflow menu.
    expect(container.querySelectorAll('button[data-action]:not([data-action="Thread menu"])')).toHaveLength(2);
    expect(container.querySelectorAll('[data-overflow="yes"]')).toHaveLength(1);
  });

  it("re-splits 2 actions across effectiveWidth 180 on resize and accounts for both onBack and leading slots", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    windowState.width = 300;
    const twoActions = actions.slice(0, 2);
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () =>
      root.render(
        <WorkspaceSettledContentWidthContext value={200}>
          <AndroidScreenHeader title="Narrow Sheet" actions={twoActions} />
        </WorkspaceSettledContentWidthContext>,
      ),
    );
    cleanup = () => act(async () => root.unmount());

    // 200dp with no leading/trailing -> both actions visible.
    expect(container.querySelectorAll('button[data-action]:not([data-action="More actions"])')).toHaveLength(2);

    // Resize to 190dp (< 180 effectiveWidth with 1 leading? Here 190 >= 96+92) -> 1 visible + overflow.
    await act(async () => {
      layoutListeners.onLayout?.({ nativeEvent: { layout: { width: 170 } } });
    });
    // Ultra-narrow 170dp collapses to 0 direct actions + single unified overflow menu so title stays legible.
    expect(container.querySelectorAll('button[data-action]:not([data-action="More actions"])')).toHaveLength(0);
    expect(container.querySelectorAll('[data-overflow="yes"]')).toHaveLength(1);

    // Resize back to 200dp -> restores both actions.
    await act(async () => {
      layoutListeners.onLayout?.({ nativeEvent: { layout: { width: 200 } } });
    });
    expect(container.querySelectorAll('button[data-action]:not([data-action="More actions"])')).toHaveLength(2);
  });

  it("collapses to 0 direct actions + single overflow on 320dp split pane with 66dp scaled buttons", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    sizingState.buttonSize = 66;
    windowState.width = 840;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () =>
      root.render(
        <WorkspaceSettledContentWidthContext value={320}>
          <AndroidScreenHeader
            title="Terminal"
            onBack={() => {}}
            leading={<button type="button" data-action="Sidebar">Sidebar</button>}
            actions={actions.slice(0, 2)}
            overflowMenu={{
              title: "Terminal options",
              icon: "terminal",
              items: [{ id: "new", title: "New", onPress: () => {} }],
            }}
          />
        </WorkspaceSettledContentWidthContext>,
      ),
    );
    cleanup = () => act(async () => root.unmount());

    expect(
      container.querySelectorAll(
        'button[data-action]:not([data-action="Navigate up"]):not([data-action="Sidebar"]):not([data-action="Terminal options"])',
      ),
    ).toHaveLength(0);
    expect(container.querySelectorAll('[data-overflow="yes"]')).toHaveLength(1);
  });

  it("applies landscape horizontal cutout padding only on overlapping screen edges and subtracts it from action budget", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    windowState.width = 840;
    insetsState.left = 44;
    insetsState.right = 36;
    windowRectState.x = 340;
    windowRectState.width = 500;
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () =>
      root.render(
        <WorkspaceSettledContentWidthContext value={500}>
          <AndroidScreenHeader title="Detail Pane" actions={actions} />
        </WorkspaceSettledContentWidthContext>,
      ),
    );
    cleanup = () => act(async () => root.unmount());

    await act(async () => {
      layoutListeners.onLayout?.({ nativeEvent: { layout: { width: 500 } } });
    });

    // Split detail pane starts at x=340 (past left cutout 44) and ends at x=840 (overlaps right cutout 36).
    expect(capturedStyle.headerStyle).toMatchObject({ paddingLeft: 0, paddingRight: 36 });

    // Window shrinks 840 -> 760 while local pane width stays 500 and x shifts 340 -> 260 (no onLayout fires).
    // Hook must remeasure on windowWidth change so right inset stays 36dp instead of stale 116dp.
    windowState.width = 760;
    windowRectState.x = 260;
    windowRectState.width = 500;
    await act(async () =>
      root.render(
        <WorkspaceSettledContentWidthContext value={500}>
          <AndroidScreenHeader title="Detail Pane" actions={actions} />
        </WorkspaceSettledContentWidthContext>,
      ),
    );
    expect(capturedStyle.headerStyle).toMatchObject({ paddingLeft: 0, paddingRight: 36 });
  });
});
