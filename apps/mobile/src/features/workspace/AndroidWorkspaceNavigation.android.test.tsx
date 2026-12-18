import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { initialWorkspaceTabsState } from "./workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  nativeProps: [] as Array<Record<string, unknown>>,
  summaryCount: 0,
  demoEnabled: false,
  demoInboxLength: 0,
  keyboardHookCalls: 0,
}));

vi.mock("expo", () => ({
  requireNativeView: () => (props: Record<string, unknown>) => {
    mocks.nativeProps.push(props);
    return createElement("div", { "data-testid": "native-navigation" });
  },
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ count: mocks.summaryCount }),
}));
vi.mock("@react-navigation/native", () => ({
  CommonActions: { reset: (state: unknown) => ({ type: "RESET", payload: state }) },
  useNavigation: () => ({ dispatch: () => {} }),
}));
vi.mock("react-native", () => ({
  Keyboard: { dismiss: () => {} },
  processColor: (value: string) => {
    const match = /^#([0-9a-f]{6})$/i.exec(value);
    return match ? Number.parseInt(`ff${match[1]}`, 16) : 0;
  },
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: () => {
    mocks.keyboardHookCalls += 1;
    return false;
  },
}));
vi.mock("../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ scale: 1 }),
}));
vi.mock("../../components/ui/useToolbarLayout", () => ({
  useToolbarLayout: () => ({ paddingTop: 0, height: 56 }),
}));
vi.mock("../../state/threads", () => ({
  decisionInbox: { summaryAtom: "summaryAtom" },
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceConnectionState: () => ({ hasConnections: true }),
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  useMobilePreviewDemoState: () => ({
    enabled: mocks.demoEnabled,
    inbox: Array.from({ length: mocks.demoInboxLength }),
  }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: "light",
    themeVariables: {
      "--color-primary": "#15171b",
      "--color-primary-foreground": "#ffffff",
      "--color-attention": "#9a4708",
      "--color-screen": "#fbfcfd",
      "--color-header": "#f1f2f4",
      "--color-header-foreground": "#15171b",
      "--color-secondary": "#eff1f5",
      "--color-secondary-foreground": "#15171b",
    },
  }),
}));
vi.mock("./AndroidWorkspaceTabsProvider", () => ({
  useAndroidWorkspaceRoot: () => null,
}));
vi.mock("./navigation-tabs", () => ({
  useNavigationTabOrder: () => ["bots", "threads", "inbox", "library"],
  useHiddenNavigationTabs: () => [],
}));
vi.mock("./WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => ({ state: initialWorkspaceTabsState(), dispatch: () => undefined }),
}));

import { AndroidWorkspaceNavigation } from "./AndroidWorkspaceNavigation.android";
import { unlessTabSelectedSince } from "./workspace-tab-switch";

describe("AndroidWorkspaceNavigation.android", () => {
  it("invalidates deferred workspace selections when a rail or bottom-bar tab is selected", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);
    mocks.nativeProps = [];
    await act(async () => {
      root.render(createElement(AndroidWorkspaceNavigation, { onNewThread: () => {} }));
    });
    const deferred = vi.fn();
    const guarded = unlessTabSelectedSince(deferred);
    const onTabSelected = mocks.nativeProps.at(-1)?.onTabSelected as
      | ((event: { nativeEvent: { tab: string } }) => void)
      | undefined;
    expect(onTabSelected).toBeTypeOf("function");
    act(() => {
      onTabSelected?.({ nativeEvent: { tab: "threads" } });
    });
    guarded();
    expect(deferred).not.toHaveBeenCalled();
    act(() => root.unmount());
  });
  it("passes live inboxBadgeCount from decisionInbox summary and demo state to NativeNavigation", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    const root = createRoot(container);

    mocks.nativeProps = [];
    mocks.summaryCount = 4;
    mocks.demoEnabled = false;
    mocks.demoInboxLength = 9;
    await act(async () => {
      root.render(createElement(AndroidWorkspaceNavigation, { onNewThread: () => {} }));
    });
    expect(mocks.nativeProps.at(-1)).toMatchObject({
      rail: false,
      inboxBadgeCount: 4,
      attentionColor: 0xff9a4708,
      attentionContentColor: 0xffffffff,
      newThreadLabel: "New thread",
      navigationLabel: "Navigation",
      closeNavigationLabel: "Close",
      pendingBadgeLabel: "4 pending",
      tabLabels: {
        bots: "Bots",
        threads: "Threads",
        inbox: "Inbox",
        library: "Library",
        settings: "Settings",
      },
    });
    expect(mocks.nativeProps.at(-1)?.attentionColor).not.toBe(0xff0169cc);
    expect(mocks.nativeProps.at(-1)?.attentionColor).not.toBe(0xff3b9eff);

    mocks.demoEnabled = true;
    mocks.demoInboxLength = 7;
    mocks.keyboardHookCalls = 0;
    await act(async () => {
      root.render(
        createElement(AndroidWorkspaceNavigation, {
          onNewThread: () => {},
          rail: true,
          compactRail: true,
        }),
      );
    });
    expect(mocks.nativeProps.at(-1)).toMatchObject({
      rail: true,
      compactRail: true,
      inboxBadgeCount: 7,
      pendingBadgeLabel: "7 pending",
    });
    // Unfolded split-view rail must not subscribe to useKeyboardState.
    expect(mocks.keyboardHookCalls).toBe(0);

    act(() => root.unmount());
  });
});
