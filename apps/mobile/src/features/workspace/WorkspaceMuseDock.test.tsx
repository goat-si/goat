import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { initialWorkspaceTabsState, type NavigationTab } from "./workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  selectTab: vi.fn<(tab: NavigationTab) => void>(),
  navigate: vi.fn(),
  keyboardDismiss: vi.fn(),
  keyboardVisible: false,
  inboxCount: 2,
  summaryAtom: Symbol("summaryAtom"),
  threadShellsAtom: Symbol("threadShellsAtom"),
  inboxRefs: [
    { environmentId: "env-mac", threadId: "t-wait-1" },
  ] as ReadonlyArray<{ readonly environmentId: string; readonly threadId: string }>,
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
  Keyboard: { dismiss: mocks.keyboardDismiss },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="fleet-modal">{props.children}</div> : null,
  ScrollView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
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
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (state: { isVisible: boolean }) => boolean) =>
    selector({ isVisible: mocks.keyboardVisible }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 34, left: 0 }),
}));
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
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("WorkspaceMuseDock", () => {
  beforeEach(() => {
    mocks.selectTab.mockReset();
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
    // All 4 bottom tabs render visible labels
    expect(host.querySelector('[data-testid="muse-tab-bots"]')?.textContent).toContain("Bots");
    expect(host.querySelector('[data-testid="muse-tab-threads"]')?.textContent).toContain(
      "Threads",
    );
    expect(host.querySelector('[data-testid="muse-tab-inbox"]')?.textContent).toContain("Inbox");
    expect(host.querySelector('[data-testid="muse-tab-library"]')?.textContent).toContain(
      "Library",
    );
    // Thumb-zone Machine Pill opens FleetSwitcherSheet
    const dockPill = host.querySelector(
      '[data-testid="dock-machine-pill"]',
    ) as HTMLButtonElement | null;
    expect(dockPill).not.toBeNull();
    expect(dockPill?.textContent).toContain("1/2");
    act(() => {
      dockPill?.click();
    });
    expect(host.querySelector('[data-testid="fleet-switcher-sheet"]')).not.toBeNull();
    // Real waitingCount from decisionInbox.summaryAtom flows into FleetSwitcherSheet
    expect(host.querySelector('[data-testid="fleet-filter-needs_you"]')?.textContent).toContain("1");
    expect(host.querySelector('[data-testid="fleet-machine-env-mac"]')?.textContent).toContain(
      "Needs you",
    );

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
});
