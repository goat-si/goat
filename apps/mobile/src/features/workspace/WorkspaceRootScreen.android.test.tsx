import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import {
  initialWorkspaceTabsState,
  workspaceTabsReducer,
  type WorkspaceTab,
  type WorkspaceTabsState,
} from "./workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  split: false,
  state: undefined as WorkspaceTabsState | undefined,
  enabledTabs: ["bots", "threads", "inbox", "library"] as WorkspaceTab[],
  selected: [] as string[],
  dispatched: [] as Array<{ readonly type: string; readonly tab?: string }>,
  setParams: vi.fn(),
  backListeners: new Set<() => boolean>(),
  startNewTask: vi.fn(),
  dock: null as null | { onNewTask: () => void; onNewTerminal?: () => void; composer?: string },
}));

vi.mock("../terminal/NewTerminalSheet", () => ({ NewTerminalSheet: () => null }));
vi.mock("react-native", () => ({
  BackHandler: {
    addEventListener: (_event: string, listener: () => boolean) => {
      mocks.backListeners.add(listener);
      return { remove: () => mocks.backListeners.delete(listener) };
    },
  },
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ setParams: mocks.setParams }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (s: { isVisible: boolean }) => unknown) =>
    selector({ isVisible: false }),
}));
vi.mock("react-native-safe-area-context", async () => {
  const { createContext } = await import("react");
  return {
    SafeAreaInsetsContext: createContext({ top: 0, right: 0, bottom: 0, left: 0 }),
    useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
  };
});
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ layout: { usesSplitView: mocks.split }, startNewTask: mocks.startNewTask }),
}));
vi.mock("./useSelectWorkspaceTab", () => ({
  useSelectWorkspaceTab: () => (tab: string) => mocks.selected.push(tab),
}));
vi.mock("./WorkspaceTabsContext", async () => {
  const { createContext } = await import("react");
  return {
    WorkspaceTabsContext: createContext(null),
    useWorkspaceTabs: () => ({
      state: mocks.state,
      dispatch: (action: { readonly type: string; readonly tab?: string }) => {
        mocks.dispatched.push(action);
      },
    }),
  };
});
vi.mock("./navigation-tabs", () => ({
  useEnabledNavigationTabs: () => mocks.enabledTabs,
}));
vi.mock("./AccountMenuPopover", () => ({ AccountMenuPopover: () => null }));
vi.mock("./loadBotsTab.android", () => ({
  DeferredBotsTabScreen: () => <div data-testid="bot-list" />,
  loadBotsTabScreen: vi.fn(),
}));
vi.mock("./WorkspaceNoTabs", () => ({ WorkspaceNoTabs: () => null }));
vi.mock("./WorkspaceExtraTab", () => ({ WorkspaceExtraTab: () => null }));
vi.mock("./WorkspaceTabPanes", () => ({
  WorkspaceTabPanes: (props: { selected: WorkspaceTab; renderTab: (tab: WorkspaceTab) => ReactNode }) =>
    props.renderTab(props.selected),
}));
vi.mock("./ThreadsTabHeader", () => ({ ThreadsTabHeader: () => null }));
vi.mock("./WorkspaceTabHeader", () => ({
  WorkspaceTabHeader: ({ title }: { title: ReactNode }) => title,
  WorkspaceTabHeaderTitle: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./WorkspaceMuseDock", () => ({
  WorkspaceMuseDock: (props: { onNewTask: () => void; onNewTerminal?: () => void; composer?: string }) => {
    mocks.dock = props;
    return null;
  },
  museDockBottomClearance: () => 148,
}));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ fabClearance: 64 }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: "light",
    themeId: "default",
    systemColorsActive: false,
  }),
}));
vi.mock("../home/deferredHomeRouteScreen", () => ({
  HomeRouteScreen: ({ onNewTerminal }: { onNewTerminal?: () => void }) => (
    <div data-testid={onNewTerminal ? "phone-home" : "native-home"} />
  ),
}));

vi.mock("../layout/WorkspaceEmptyDetail", () => ({
  WorkspaceEmptyDetail: ({ tab }: { tab?: string }) => (
    <div data-testid="workspace-empty-detail" data-tab={tab ?? ""} />
  ),
}));
vi.mock("./deferred-workspace-parts.android", () => ({
  DeferredWorkspaceExtraTab: () => null,
  DeferredNewTerminalSheet: () => createElement("div", { "data-testid": "new-terminal-sheet" }),
}));

import { resetThreadsTabFilterForTests, setThreadsTabFilter } from "./threadsTabFilter";
import { WorkspaceRootScreen } from "./WorkspaceRootScreen.android";

function selected(tab: WorkspaceTab, search = false) {
  const state = workspaceTabsReducer(initialWorkspaceTabsState(), { type: "select", tab });
  return search ? workspaceTabsReducer(state, { type: "search", tab }) : state;
}

/** Android calls the newest listener first and stops at the first that handles Back. */
function pressBack() {
  return [...mocks.backListeners].reverse().some((listener) => listener());
}

async function renderRoot(
  state: WorkspaceTabsState,
  tabParam?: WorkspaceTab,
  enabledTabs: WorkspaceTab[] = ["bots", "threads", "inbox", "library"],
) {
  mocks.state = state;
  mocks.enabledTabs = enabledTabs;
  mocks.selected = [];
  mocks.dispatched = [];
  mocks.setParams.mockReset();
  mocks.backListeners.clear();
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mocks.startNewTask.mockReset();
  mocks.dock = null;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      createElement(
        WorkspaceRootScreen,
        tabParam ? { route: { params: { tab: tabParam } } } : undefined,
      ),
    ),
  );
  return { container, [Symbol.dispose]: () => act(() => root.unmount()) };
}

it.each(["threads", "inbox", "library"] as const)(
  "Back from the %s tab returns to Bots instead of leaving the app",
  async (tab) => {
    using _root = await renderRoot(selected(tab));
    expect(pressBack()).toBe(true);
    expect(mocks.selected).toEqual(["bots"]);
  },
);

it("leaves Back to Bots itself and to an open search", async () => {
  {
    using _root = await renderRoot(selected("bots"));
    expect(_root.container.querySelector('[data-testid="bot-list"]')).not.toBeNull();
    expect(pressBack()).toBe(false);
  }
  using _root = await renderRoot(selected("threads", true));
  expect(pressBack()).toBe(false);
  expect(mocks.selected).toEqual([]);
});

it("selects a deep-linked workspace tab and clears the route param", async () => {
  using _root = await renderRoot(selected("bots"), "inbox");
  expect(mocks.dispatched).toContainEqual({ type: "select", tab: "inbox" });
  expect(mocks.setParams).toHaveBeenCalledWith({ tab: undefined });
});

it("falls back to the first enabled tab on Back when Bots is hidden", async () => {
  {
    using _root = await renderRoot(selected("inbox"), undefined, ["threads", "inbox", "library"]);
    expect(pressBack()).toBe(true);
    expect(mocks.selected).toEqual(["threads"]);
  }
  using _root = await renderRoot(selected("threads"), undefined, ["threads", "inbox", "library"]);
  expect(pressBack()).toBe(false);
  expect(mocks.selected).toEqual([]);
});

// Owner request 2026-12-12: the Threads composer row starts a new chat at once (no Chat-or-Terminal picker); the
// Terminals filter's composer row still opens the terminal launcher.
it("starts a new chat at once from the Threads composer row", async () => {
  using root = await renderRoot(selected("threads"));
  await act(async () => mocks.dock!.onNewTask());
  expect(mocks.startNewTask).toHaveBeenCalledTimes(1);
});

it("keeps the Terminals filter's composer row on the terminal launcher", async () => {
  const frames: FrameRequestCallback[] = [];
  using _frame = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => frames.push(cb));
  setThreadsTabFilter("terminals");
  try {
    using root = await renderRoot(selected("threads"));
    expect(root.container.querySelector('[data-testid="phone-home"]')).toBeNull();
    act(() => frames.splice(0).forEach((cb) => cb(0)));
    act(() => frames.splice(0).forEach((cb) => cb(16)));
    const home = root.container.querySelector('[data-testid="phone-home"]');
    expect(home).not.toBeNull();
    expect(mocks.dock?.composer).toBe("terminal");
    await act(async () => setThreadsTabFilter("all"));
    expect(root.container.querySelector('[data-testid="phone-home"]')).toBe(home);
    expect(mocks.dock?.composer).toBe("thread");
    await act(async () => setThreadsTabFilter("terminals"));
    await act(async () => mocks.dock!.onNewTerminal!());
    expect(root.container.querySelector('[data-testid="new-terminal-sheet"]')).not.toBeNull();
    expect(mocks.startNewTask).not.toHaveBeenCalled();
  } finally {
    resetThreadsTabFilterForTests();
  }
});

it("keeps the native split list free of the phone toggle even after Terminals", async () => {
  mocks.split = true;
  setThreadsTabFilter("terminals");
  try {
    using root = await renderRoot(selected("threads"));
    expect(root.container.querySelector('[data-testid="native-home"]')).not.toBeNull();
    expect(mocks.dock).toBeNull();
  } finally {
    mocks.split = false;
    resetThreadsTabFilterForTests();
  }
});

it("renders WorkspaceEmptyDetail for the bots tab in split view instead of a duplicate BotsTabScreen", async () => {
  mocks.split = true;
  try {
    using root = await renderRoot(selected("bots"));
    expect(root.container.querySelector('[data-testid="bot-list"]')).toBeNull();
    const empty = root.container.querySelector('[data-testid="workspace-empty-detail"]');
    expect(empty).not.toBeNull();
    expect(empty?.getAttribute("data-tab")).toBe("bots");
  } finally {
    mocks.split = false;
  }
});
