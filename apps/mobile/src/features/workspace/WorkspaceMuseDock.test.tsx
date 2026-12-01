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
  workspace: {
    settingsOpen: false,
    state: null as ReturnType<typeof initialWorkspaceTabsState> | null,
  },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Keyboard: { dismiss: mocks.keyboardDismiss },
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
  useAtomValue: () => ({ count: mocks.inboxCount }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../state/threads", () => ({
  decisionInbox: { summaryAtom: Symbol("summaryAtom") },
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
