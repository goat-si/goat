import { Suspense, act, use, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { initialWorkspaceTabsState, type NavigationTab } from "./workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  selectTab: vi.fn<(tab: NavigationTab) => void>(),
  selectDetail: vi.fn(),
  reduceMotion: false,
  navigate: vi.fn(),
  keyboardDismiss: vi.fn(),
  keyboardVisible: false,
  keyboardListeners: new Map<string, Set<() => void>>(),
  appStateListeners: new Set<(state: string) => void>(),
  inboxCount: 2,
  summaryAtom: Symbol("summaryAtom"),
  threadShellsAtom: Symbol("threadShellsAtom"),
  inboxRefs: [{ environmentId: "env-mac", threadId: "t-wait-1" }] as ReadonlyArray<{
    readonly environmentId: string;
    readonly threadId: string;
  }>,
  threadShells: [
    {
      environmentId: "env-mac",
      id: "t-run-1",
      archivedAt: null,
      deletedAt: null,
      hasActionableProposedPlan: false,
      hasPendingApprovals: false,
      hasPendingUserInput: false,
      pendingSubagentRequest: null,
      interactionMode: "default",
      latestRun: null,
      runtime: {
        status: "running",
        activeRunId: null,
        activityStartedAt: null,
        providerInstanceId: null,
        providerName: null,
        lastError: null,
        updatedAt: "2026-12-01T15:00:00.000Z",
      },
    },
  ] as ReadonlyArray<Record<string, unknown>>,
  environments: [
    {
      environmentId: "env-mac",
      environmentLabel: "Mac Studio",
      connectionState: "connected",
      isEnabled: true,
    },
    {
      environmentId: "env-linux",
      environmentLabel: "Linux Box",
      connectionState: "offline",
      isEnabled: true,
    },
  ],
  workspace: {
    settingsOpen: false,
    state: null as ReturnType<typeof initialWorkspaceTabsState> | null,
  },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  I18nManager: { isRTL: false },
  Keyboard: { dismiss: mocks.keyboardDismiss },
  AppState: {
    currentState: "active",
    addEventListener: (_event: string, listener: (state: string) => void) => {
      mocks.appStateListeners.add(listener);
      return { remove: () => mocks.appStateListeners.delete(listener) };
    },
  },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="fleet-modal">{props.children}</div> : null,
  ScrollView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  View: (props: { children?: ReactNode; testID?: string; accessibilityRole?: string }) => (
    <div data-testid={props.testID} role={props.accessibilityRole}>
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    accessibilityRole?: string;
    accessibilityState?: { selected?: boolean };
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      role={props.accessibilityRole}
      aria-selected={props.accessibilityState?.selected}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: <T,>(props: {
    data: ReadonlyArray<T>;
    keyExtractor: (item: T) => string;
    renderItem: (info: { item: T; index: number }) => ReactNode;
  }) => (
    <div data-testid="legend-list">
      {props.data.map((item, index) => (
        <div key={props.keyExtractor(item)}>{props.renderItem({ item, index })}</div>
      ))}
    </div>
  ),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: mocks.navigate }),
}));
vi.mock("expo-haptics", () => ({ selectionAsync: async () => {} }));
vi.mock("react-native-keyboard-controller", async () => {
  const { useEffect, useState } = await vi.importActual<typeof import("react")>("react");
  // Like the library: its visible flag is read again on each keyboard event, and only keyboardDidHide clears it.
  const KeyboardEvents = {
    addListener: (event: string, listener: () => void) => {
      const listeners = mocks.keyboardListeners.get(event) ?? new Set<() => void>();
      mocks.keyboardListeners.set(event, listeners);
      listeners.add(listener);
      return { remove: () => listeners.delete(listener) };
    },
  };
  return {
    KeyboardController: { isVisible: () => mocks.keyboardVisible },
    KeyboardEvents,
    useKeyboardState: (selector: (state: { isVisible: boolean }) => boolean) => {
      const [, rerender] = useState(0);
      useEffect(() => {
        const subscriptions = ["keyboardWillShow", "keyboardDidShow", "keyboardDidHide"].map((event) =>
          KeyboardEvents.addListener(event, () => rerender((count) => count + 1)),
        );
        return () => subscriptions.forEach((subscription) => subscription.remove());
      }, []);
      return selector({ isVisible: mocks.keyboardVisible });
    },
  };
});
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: { children?: ReactNode; testID?: string }) => (
      <div data-testid={props.testID}>{props.children}</div>
    ),
  },
  makeMutable: (value: unknown) => ({ value }),
  withSpring: (toValue: number) => ({ spring: toValue }),
  useAnimatedStyle: () => ({}),
  useReducedMotion: () => mocks.reduceMotion,
}));
vi.mock("react-native-worklets", () => ({
  scheduleOnUI: (worklet: (...args: unknown[]) => void, ...args: unknown[]) => worklet(...args),
}));
vi.mock("react-native-gesture-handler", () => {
  const gesture = {
    enabled: () => gesture,
    onTouchesDown: () => gesture,
    onTouchesUp: () => gesture,
    onTouchesCancelled: () => gesture,
  };
  return {
    Gesture: { Manual: () => gesture },
    GestureDetector: (props: { children?: ReactNode }) => <>{props.children}</>,
  };
});
vi.mock("react-native-svg", () => ({
  default: (props: { children?: ReactNode }) => <svg>{props.children}</svg>,
  Path: () => <path />,
}));
vi.mock("uniwind", () => ({
  withUniwind: <T,>(Component: T) => Component,
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: symbol) => {
    if (atom === mocks.threadShellsAtom) return mocks.threadShells;
    return { count: mocks.inboxCount, refs: mocks.inboxRefs };
  },
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; tabular?: boolean }) => (
    <span data-tabular={props.tabular ? "true" : undefined}>{props.children}</span>
  ),
  AppTextInput: (props: { value?: string; onChangeText?: (value: string) => void }) => (
    <input
      value={props.value ?? ""}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../i18n/I18nProvider", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("../../state/threads", () => ({
  decisionInbox: { summaryAtom: mocks.summaryAtom },
  environmentThreadShells: { threadShellsAtom: mocks.threadShellsAtom },
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: mocks.environments }),
}));
vi.mock("../settings/settings-navigation", () => ({
  openSettings: vi.fn(),
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  useMobilePreviewDemoState: () => ({ enabled: false, inbox: [] }),
}));
vi.mock("./navigation-tabs", () => ({
  WORKSPACE_TAB_LABELS: {
    bots: "Bots",
    threads: "Threads",
    inbox: "Inbox",
    library: "Library",
  },
}));
vi.mock("./useSelectWorkspaceTab", () => ({
  useSelectWorkspaceTab: () => mocks.selectTab,
}));
vi.mock("./useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => mocks.selectDetail,
}));
vi.mock("./WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () =>
    mocks.workspace.state
      ? {
          settingsOpen: mocks.workspace.settingsOpen,
          state: mocks.workspace.state,
        }
      : null,
}));

const { WorkspaceMuseDock } = await import("./WorkspaceMuseDock");
const { dockIndicator } = await import("./workspace-dock-indicator");
const { NativeWorkspaceTabActivityContext } = await import("../../native/v5-workspace-context");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

/** A tab whose first render after a switch is still loading, so the switch stays pending. */
const pendingForever = new Promise<never>(() => {});
function renderDockBesideSlowTab(host: HTMLElement) {
  let switchTab: (tab: NavigationTab) => void = () => {};
  function SlowTabContent({ tab }: { tab: NavigationTab }) {
    if (tab !== "bots") use(pendingForever);
    return <div data-testid="tab-content">{tab}</div>;
  }
  function Workspace() {
    const [selected, setSelected] = useState<NavigationTab>("bots");
    switchTab = setSelected;
    mocks.workspace.state = initialWorkspaceTabsState(selected);
    return (
      <>
        <header>{selected}</header>
        <Suspense fallback={<div data-testid="tab-fallback">{selected}</div>}>
          <SlowTabContent tab={selected} />
        </Suspense>
        <WorkspaceMuseDock onNewTask={() => {}} />
      </>
    );
  }
  mocks.selectTab.mockImplementation((tab) => switchTab(tab));
  const root = createRoot(host);
  act(() => root.render(<Workspace />));
  const tab = (name: NavigationTab) =>
    host.querySelector(`[data-testid="muse-tab-${name}"]`) as HTMLButtonElement;
  return { root, tab };
}

describe("WorkspaceMuseDock", () => {
  beforeEach(() => {
    mocks.selectTab.mockReset();
    mocks.selectDetail.mockReset();
    mocks.reduceMotion = false;
    mocks.navigate.mockReset();
    mocks.keyboardDismiss.mockReset();
    mocks.keyboardVisible = false;
    mocks.inboxCount = 2;
    mocks.workspace.settingsOpen = false;
    mocks.workspace.state = initialWorkspaceTabsState("bots");
  });

  it("stays visible as a tabs-only dock while Settings is open so tapping any tab exits Settings", () => {
    mocks.workspace.settingsOpen = true;
    mocks.workspace.state = initialWorkspaceTabsState("bots");

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<WorkspaceMuseDock onNewTask={() => {}} />);
    });

    // Composer row is hidden on Settings.
    expect(host.querySelector('[aria-label="Message GOAT"]')).toBeNull();
    expect(host.querySelector('[aria-label="New thread"]')).toBeNull();

    // All four tabs render and none is marked selected while Settings is open.
    const botsTab = host.querySelector('[data-testid="muse-tab-bots"]') as HTMLButtonElement | null;
    const inboxTab = host.querySelector(
      '[data-testid="muse-tab-inbox"]',
    ) as HTMLButtonElement | null;
    expect(botsTab).not.toBeNull();
    expect(inboxTab).not.toBeNull();
    expect(botsTab?.getAttribute("aria-selected")).toBe("false");
    expect(inboxTab?.getAttribute("aria-selected")).toBe("false");

    // Tapping even the previously selected tab ("bots") invokes selectTab("bots") to leave Settings.
    act(() => {
      botsTab?.click();
    });
    expect(mocks.selectTab).toHaveBeenCalledWith("bots");

    act(() => {
      root.unmount();
    });
  });

  it("shows the composer row on Bots, shows the blue dot only on Inbox, and skips no-op re-taps", () => {
    mocks.workspace.settingsOpen = false;
    mocks.workspace.state = initialWorkspaceTabsState("bots");

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<WorkspaceMuseDock onNewTask={() => {}} />);
    });

    expect(host.querySelector('[aria-label="Message GOAT"]')).not.toBeNull();
    expect(host.querySelectorAll('[data-testid="inbox-needs-you-dot"]').length).toBe(1);
    // No sparkles slop icon anywhere in the dock
    expect(host.querySelector('[data-symbol="sparkles"]')).toBeNull();
    // All 4 bottom tabs render visible labels and consistent tablist/tab AX roles across platforms
    expect(host.querySelector('[role="tablist"]')).not.toBeNull();
    expect(host.querySelector('[role="tabbar"]')).toBeNull();
    for (const [tab, label] of [
      ["bots", "Bots"],
      ["threads", "Threads"],
      ["inbox", "Inbox"],
      ["library", "Library"],
    ] as const) {
      const el = host.querySelector(`[data-testid="muse-tab-${tab}"]`);
      expect(el?.textContent).toContain(label);
      expect(el?.getAttribute("role")).toBe("tab");
    }
    expect(host.querySelector('[data-testid="dock-machine-pill"]')).toBeNull();
    expect(host.querySelector('[data-testid="fleet-switcher-sheet"]')).toBeNull();

    const botsTab = host.querySelector('[data-testid="muse-tab-bots"]') as HTMLButtonElement;
    const inboxTab = host.querySelector('[data-testid="muse-tab-inbox"]') as HTMLButtonElement;
    expect(botsTab.getAttribute("aria-selected")).toBe("true");

    act(() => {
      botsTab.click();
    });
    expect(mocks.selectTab).not.toHaveBeenCalled();

    act(() => {
      inboxTab.click();
    });
    expect(mocks.selectTab).toHaveBeenCalledWith("inbox");

    act(() => {
      root.unmount();
    });
  });

  it("selects the tapped tab and starts the pill on the press, while the tab itself is still rendering", async () => {
    const host = document.createElement("div");
    const { root, tab } = renderDockBesideSlowTab(host);
    expect(tab("bots").getAttribute("aria-selected")).toBe("true");

    await act(async () => {
      tab("inbox").click();
    });

    // The dock answers the tap before the Inbox content is ready...
    expect(tab("inbox").getAttribute("aria-selected")).toBe("true");
    expect(tab("bots").getAttribute("aria-selected")).toBe("false");
    expect(dockIndicator().position.value).toEqual({ spring: 2 });
    expect(host.querySelector("header")?.textContent).toBe("inbox");
    expect(host.querySelector('[data-testid="tab-fallback"]')?.textContent).toBe("inbox");

    await act(async () => {
      root.unmount();
    });
  });

  it("keeps the shell, accessibility selection and pill together across interrupted taps", async () => {
    const host = document.createElement("div");
    const { root, tab } = renderDockBesideSlowTab(host);
    try {
      for (const [index, name] of ["bots", "threads", "inbox", "library", "bots"].entries()) {
        await act(async () => tab(name as NavigationTab).click());
        expect(host.querySelector("header")?.textContent).toBe(name);
        expect(host.querySelector('[aria-selected="true"]')).toBe(tab(name as NavigationTab));
        expect(dockIndicator().target.value).toBe(index % 4);
      }
      await act(async () => {
        tab("threads").click();
        tab("inbox").click();
        tab("library").click();
        tab("bots").click();
      });
      expect(host.querySelector("header")?.textContent).toBe("bots");
      expect(dockIndicator().target.value).toBe(0);
      expect(mocks.selectTab.mock.calls.map(([name]) => name)).toEqual([
        "threads", "inbox", "library", "bots", "threads", "inbox", "library", "bots",
      ]);
    } finally {
      act(() => root.unmount());
    }
  });

  it("jumps the pill without a spring under Reduce Motion", async () => {
    mocks.reduceMotion = true;
    const host = document.createElement("div");
    const { root, tab } = renderDockBesideSlowTab(host);
    await act(async () => {
      tab("threads").click();
    });
    expect(dockIndicator().position.value).toBe(1);
    await act(async () => {
      root.unmount();
    });
  });
  it("leaves the pill alone from a dock in a hidden iOS tab slot showing its own older tab", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    // The visible slot is on Bots and has placed the pill there.
    mocks.workspace.state = initialWorkspaceTabsState("bots");
    await act(async () => {
      root.render(<WorkspaceMuseDock onNewTask={() => {}} />);
    });
    const placed = dockIndicator().position.value;
    expect(dockIndicator().target.value).toBe(0);
    // A retained slot behind it still renders its own tab, Library.
    mocks.workspace.state = initialWorkspaceTabsState("library");
    const hidden = { active: false, isActive: () => false };
    await act(async () => {
      root.render(
        <NativeWorkspaceTabActivityContext value={hidden}>
          <WorkspaceMuseDock onNewTask={() => {}} />
        </NativeWorkspaceTabActivityContext>,
      );
    });
    expect(dockIndicator().position.value).toBe(placed);
    expect(dockIndicator().target.value).toBe(0);
    await act(async () => {
      root.unmount();
    });
  });

  it("leaves Settings in the same render as the tab it opens", async () => {
    mocks.workspace.settingsOpen = true;
    const host = document.createElement("div");
    const { root, tab } = renderDockBesideSlowTab(host);
    await act(async () => {
      tab("inbox").click();
    });
    // Not deferred: the switch renders now (the slow tab shows its loading state) instead of after the old screen.
    expect(mocks.selectTab).toHaveBeenCalledWith("inbox");
    expect(host.querySelector('[data-testid="tab-fallback"]')).not.toBeNull();
    await act(async () => {
      root.unmount();
    });
  });

  it("routes Message GOAT through selectDetail instead of raw navigation.navigate", () => {
    mocks.workspace.settingsOpen = false;
    mocks.workspace.state = initialWorkspaceTabsState("bots");
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => {
        root.render(<WorkspaceMuseDock onNewTask={() => {}} />);
      });
      const composer = host.querySelector('[data-testid="muse-composer"]') as HTMLButtonElement | null;
      expect(composer).not.toBeNull();
      act(() => {
        composer?.click();
      });
      expect(mocks.selectDetail).toHaveBeenCalledWith({ name: "GoatBot", params: {} });
      expect(mocks.navigate).not.toHaveBeenCalled();
    } finally {
      act(() => root.unmount());
    }
  });

  it("comes back when the app returns from the background without a keyboard hide event", () => {
    const emitKeyboard = (event: string) => {
      for (const listener of mocks.keyboardListeners.get(event) ?? []) listener();
    };
    const emitAppState = (state: string) => {
      for (const listener of mocks.appStateListeners) listener(state);
    };
    const host = document.createElement("div");
    const root = createRoot(host);
    const dockShown = () => host.querySelector('[data-testid="muse-tab-bots"]') !== null;
    try {
      act(() => {
        root.render(<WorkspaceMuseDock onNewTask={() => {}} />);
      });
      expect(dockShown()).toBe(true);
      // A chat composer above Home raises the keyboard: the dock steps aside.
      mocks.keyboardVisible = true;
      act(() => emitKeyboard("keyboardWillShow"));
      expect(dockShown()).toBe(false);
      // iOS sends no keyboardWillHide on the way to the background, and the chat is reset away before the
      // keyboard returns, so keyboard-controller keeps reporting it visible.
      act(() => emitAppState("inactive"));
      expect(dockShown()).toBe(false);
      act(() => {
        emitAppState("background");
        emitAppState("active");
      });
      expect(dockShown()).toBe(true);
      // A keyboard that really comes back on return still hides it, and its hide brings it back.
      act(() => emitKeyboard("keyboardWillShow"));
      expect(dockShown()).toBe(false);
      mocks.keyboardVisible = false;
      act(() => emitKeyboard("keyboardDidHide"));
      expect(dockShown()).toBe(true);
    } finally {
      act(() => root.unmount());
    }
  });
});
