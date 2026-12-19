// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { Atom, AtomRegistry } from "effect/reactivity";
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { NativeWorkspaceModeContext } from "../../native/v5-workspace-context";
import { useAtomValueWhileVisible } from "../../state/use-visible-atom-value";
import { WorkspaceTabsContext } from "./WorkspaceTabsContext";
import { initialWorkspaceTabsState, type WorkspaceTab } from "./workspace-tabs-state";

vi.mock("react-native", () => ({
  Platform: { OS: "ios", isPad: false },
  View: ({ children }: { readonly children?: ReactNode }) => <div>{children}</div>,
  useWindowDimensions: () => ({ width: 430, height: 932 }),
}));
vi.mock("react-native-screens", () => ({
  Tabs: {
    Host: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
    Screen: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  },
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (value: string) => value }));
vi.mock("./navigation-tabs", () => ({
  NAVIGATION_TAB_ICONS: { bots: "b", threads: "t", inbox: "i", library: "l" },
  useEnabledNavigationTabs: () => ["bots", "threads", "inbox", "library"] as const,
}));
// iPhone: compact tabs, every visited or prewarmed slot stays mounted.
vi.mock("./useSystemWorkspaceTabBar", () => ({
  useCompactWorkspaceTabs: () => true,
  useSystemWorkspaceTabBar: () => false,
}));
vi.mock("../../components/RenderErrorBoundary", () => ({
  RenderErrorBoundary: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  RenderFailureView: () => null,
}));
vi.mock("../../components/ui/useControlTheme", () => ({
  useControlTheme: () => ({ colors: { "--color-primary": "#f1f2f5" } }),
}));
vi.mock("../../native/native-layout-metrics", () => ({ useDeviceType: () => "phone" }));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: false, listPaneWidth: null, primarySidebarOverlaysContent: false },
    startNewTask: vi.fn(),
  }),
}));
vi.mock("./useSelectWorkspaceTab", () => ({ useSelectWorkspaceTab: () => vi.fn() }));
vi.mock("./WorkspaceSidebarTabs", () => ({ WorkspaceSidebarTabs: () => null }));

import { WorkspaceNativeTabs } from "./WorkspaceNativeTabs.ios";

const idle: Array<() => void> = [];
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  idle.length = 0;
  vi.stubGlobal("requestIdleCallback", (callback: () => void) => idle.push(callback));
  vi.stubGlobal("cancelIdleCallback", () => undefined);
});
afterEach(() => {
  vi.unstubAllGlobals();
});

describe("iPhone workspace tabs keep hidden tabs mounted and still", () => {
  it("renders nothing in hidden or prewarmed tabs during a live stream, keeps their state, and catches up on return", () => {
    const registry = AtomRegistry.make();
    const stream = Atom.make(0).pipe(Atom.keepAlive);
    const renders = new Map<WorkspaceTab, number>();
    const shown = new Map<WorkspaceTab, number>();
    const instances = new Map<WorkspaceTab, number>();
    let nextInstance = 1;
    function TabBody(props: { readonly tab: WorkspaceTab }) {
      const [instance] = useState(() => nextInstance++);
      // Like a thread row: the caller asks for a visible read, the tab container decides.
      const value = useAtomValueWhileVisible(stream, true);
      instances.set(props.tab, instance);
      shown.set(props.tab, value);
      renders.set(props.tab, (renders.get(props.tab) ?? 0) + 1);
      return null;
    }
    const renderTab = (slot: { readonly state: { readonly selectedTab: WorkspaceTab } }) => (
      <TabBody tab={slot.state.selectedTab} />
    );
    const root = createRoot(document.createElement("div"));
    const show = (tab: WorkspaceTab) =>
      act(() =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <NativeWorkspaceModeContext value>
              <WorkspaceTabsContext
                value={{
                  state: initialWorkspaceTabsState(tab),
                  dispatch: vi.fn(),
                  isTabActive: () => true,
                  bottomClearance: 96,
                  settingsOpen: false,
                  getScrollOffset: () => 0,
                  recordScrollOffset: vi.fn(),
                }}
              >
                <WorkspaceNativeTabs hidden={false}>{renderTab}</WorkspaceNativeTabs>
              </WorkspaceTabsContext>
            </NativeWorkspaceModeContext>
          </RegistryContext.Provider>,
        ),
      );
    const rendersOf = (tab: WorkspaceTab) => renders.get(tab) ?? 0;

    show("bots");
    // Each reader's first update after mount also settles its pause state; measure from settled readers.
    act(() => registry.set(stream, 0.25));
    // One idle period mounts the next tab hidden (prewarm).
    act(() => idle.shift()?.());
    expect(instances.has("threads"), "Threads prewarmed hidden").toBe(true);

    show("inbox");
    act(() => registry.set(stream, 0.5));
    const botsInstance = instances.get("bots");
    const botsRenders = rendersOf("bots");
    const threadsRenders = rendersOf("threads");
    const inboxRenders = rendersOf("inbox");

    for (let tick = 1; tick <= 40; tick += 1) act(() => registry.set(stream, tick));

    expect(rendersOf("bots"), "hidden Bots during 40 updates").toBe(botsRenders);
    expect(rendersOf("threads"), "prewarmed Threads during 40 updates").toBe(threadsRenders);
    expect(rendersOf("inbox"), "the visible Inbox follows every update").toBe(inboxRenders + 40);
    expect(shown.get("inbox")).toBe(40);
    expect(shown.get("bots"), "Bots still shows what it had when hidden").toBe(0.25);

    show("bots");
    expect(instances.get("bots"), "Bots kept its React state").toBe(botsInstance);
    expect(shown.get("bots"), "Bots shows the latest value at once").toBe(40);
    expect(rendersOf("bots") - botsRenders, "one render for the switch and the catch-up").toBe(1);
    const inboxAfter = rendersOf("inbox");
    act(() => registry.set(stream, 41));
    expect(shown.get("bots")).toBe(41);
    expect(rendersOf("inbox"), "Inbox is now hidden").toBe(inboxAfter);
    act(() => root.unmount());
  });
});
