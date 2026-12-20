// @vitest-environment jsdom
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  workspace: {
    state: { selectedTab: "threads" },
    isTabActive: () => true,
  } as null | { state: { selectedTab: string }; isTabActive: () => boolean },
  navigate: vi.fn(),
  hasConnections: true,
}));

vi.mock("react-native", () => ({
  BackHandler: { addEventListener: () => ({ remove: () => {} }) },
  Keyboard: { dismiss: vi.fn(), isVisible: () => false },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false, dismiss: vi.fn() },
}));

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: mocks.navigate, getState: () => null }),
  useNavigationState: () => true,
}));

vi.mock("../workspace/WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => mocks.workspace,
}));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string) => `gt:${text}`,
}));

vi.mock("../../components/ui/AndroidScreenHeader", () => ({
  AndroidHeaderIconButton: ({
    accessibilityLabel,
    onPress,
  }: {
    accessibilityLabel: string;
    onPress?: () => void;
  }) => (
    <button aria-label={accessibilityLabel} onClick={onPress}>
      {accessibilityLabel}
    </button>
  ),
}));

vi.mock("../../components/ui/AndroidAnchoredMenu", () => ({
  AndroidAnchoredMenu: ({
    actions,
    children,
  }: {
    actions: Array<{ title: string }>;
    children: (open: () => void) => ReactNode;
  }) => (
    <div data-testid="anchored-menu" data-titles={JSON.stringify(actions.map((a) => a.title))}>
      {children(() => {})}
    </div>
  ),
}));

vi.mock("../../components/ui/SearchField", () => ({
  SearchField: () => <input data-testid="search-field" />,
}));

vi.mock("../keyboard/hardwareKeyboardCommands", () => ({
  useHardwareKeyboardCommand: () => {},
}));

vi.mock("../goat-bot/MobileBotList", () => ({
  MobileHomeModeSegments: () => <div data-testid="home-mode-segments" />,
}));

vi.mock("../workspace/WorkspaceListToolbarRow", () => ({
  WorkspaceListToolbarRow: ({ filter }: { filter?: ReactNode }) => (
    <div data-testid="toolbar-row">{filter}</div>
  ),
}));

vi.mock("../../state/workspace", () => ({
  useWorkspaceConnectionState: () => ({ hasConnections: mocks.hasConnections }),
}));

vi.mock("../../components/ui/useToolbarLayout", () => ({
  useToolbarLayout: () => ({ paddingTop: 0, paddingBottom: 0 }),
}));

vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: () => null,
}));

import { HomeHeader } from "./HomeHeader.android";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("HomeHeader.android & ThreadListToolbar", () => {
  let host: HTMLDivElement | null = null;
  let root: ReturnType<typeof createRoot> | null = null;

  afterEach(() => {
    if (root) {
      act(() => root?.unmount());
      root = null;
    }
    host?.remove();
    host = null;
  });

  const baseProps = {
    environments: [],
    projects: [],
    searchQuery: "",
    selectedEnvironmentId: null,
    selectedProjectKey: null,
    onSearchQueryChange: () => {},
    onEnvironmentChange: () => {},
    onProjectChange: () => {},
    onOpenEnvironments: () => {},
    onOpenSettings: () => {},
    onStartNewTask: () => {},
  };

  it("omits dropped v1 Open notes button inside the 4-tab workspace and localizes menu titles", () => {
    mocks.workspace = { state: { selectedTab: "threads" }, isTabActive: () => true };
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);

    act(() => {
      root?.render(<HomeHeader {...baseProps} usesWorkspaceToolbar />);
    });

    expect(host.querySelector('button[aria-label="gt:Open notes"]')).toBeNull();
    const menu = host.querySelector('[data-testid="anchored-menu"]');
    expect(menu?.getAttribute("data-titles")).toContain("gt:Environment");
  });

  it("keeps Open notes button for standalone legacy non-workspace callers", () => {
    mocks.workspace = null;
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);

    act(() => {
      root?.render(<HomeHeader {...baseProps} usesWorkspaceToolbar={false} />);
    });

    expect(host.querySelector('button[aria-label="gt:Open notes"]')).not.toBeNull();
  });
});
