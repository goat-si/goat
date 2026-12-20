// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: { OS: "ios" },
  insets: { top: 47, right: 0, bottom: 34, left: 0 },
  demo: { enabled: false, accountName: "Jun", threads: [] as Array<unknown> },
  dispatch: vi.fn(),
  recordScrollOffset: vi.fn(),
  getScrollOffset: vi.fn(() => 120),
  threadsTab: { searchMode: "resting", query: "", searchEntryOffset: 40 } as {
    searchMode: "resting" | "active" | "expanded";
    query: string;
    searchEntryOffset: number;
  },
  keyboardCommands: new Map<string, () => boolean>(),
  openSettings: vi.fn(),
}));

type MockViewProps = {
  readonly children?: ReactNode;
  readonly className?: string;
  readonly testID?: string;
  readonly style?: unknown;
};

vi.mock("react-native", () => ({
  Platform: mocks.platform,
  Text: (props: MockViewProps) => <span>{props.children}</span>,
  Keyboard: { dismiss: vi.fn() },
  // MobileBotActionChip draws its hairline border with StyleSheet.hairlineWidth.
  StyleSheet: { hairlineWidth: 0.5 },
  View: (props: MockViewProps) => (
    <div
      className={props.className}
      data-testid={props.testID}
      data-style={props.style === undefined ? undefined : JSON.stringify(props.style)}
    >
      {props.children}
    </div>
  ),
  ScrollView: (props: MockViewProps) => <div>{props.children}</div>,
  Pressable: (props: {
    children?: ReactNode;
    className?: string;
    testID?: string;
    accessibilityLabel?: string;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      className={props.className}
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false, dismiss: vi.fn() },
}));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: { label: string }) => <span>{props.label}</span>,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => mocks.insets,
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn() }),
  useIsFocused: () => true,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => null,
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode; style?: unknown }) => (
    <div data-testid="glass" data-style={JSON.stringify(props.style)}>
      {props.children}
    </div>
  ),
}));
vi.mock("../../components/CompactBrandTitle", () => ({
  CompactBrandTitle: (props: { accessibilityLabel?: string }) => (
    <span data-testid="brand-title" aria-label={props.accessibilityLabel}>
      GOAT
    </span>
  ),
}));
vi.mock("../home/WorkspaceConnectionTitle", () => ({
  WorkspaceConnectionTitle: (props: { brand: ReactNode; onPress?: () => void }) => (
    <div data-testid="connection-title" data-pressable={String(props.onPress !== undefined)}>
      {props.brand}
    </div>
  ),
}));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({
  useHardwareKeyboardCommand: (command: string, handler: () => boolean) => {
    mocks.keyboardCommands.set(command, handler);
  },
}));
vi.mock("../settings/settings-navigation", () => ({
  openSettings: mocks.openSettings,
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => true,
  useMobilePreviewDemoState: () => mocks.demo,
}));
vi.mock("./AccountMenuPopover", () => ({
  AccountAvatarButton: (props: { label?: string; onPress: () => void }) => (
    <button
      type="button"
      aria-label="Account menu"
      data-label={props.label}
      onClick={props.onPress}
    />
  ),
}));
vi.mock("./WorkspaceMuseDock", () => ({
  museDockBottomClearance: () => 120,
}));
vi.mock("./WorkspaceSearchField", () => ({
  WorkspaceSearchField: (props: {
    tab: string;
    query: string;
    autoFocus?: boolean;
    onChangeQuery: (query: string) => void;
    onFocus: () => void;
    onBlur?: () => void;
    onClear: () => void;
  }) => (
    <input
      aria-label={"search-" + props.tab}
      data-autofocus={String(props.autoFocus === true)}
      value={props.query}
      onChange={(event) => props.onChangeQuery(event.currentTarget.value)}
    />
  ),
}));
vi.mock("./WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => ({
    state: { selectedTab: "threads", tabs: { threads: mocks.threadsTab } },
    dispatch: mocks.dispatch,
    isTabActive: (tab: string) => tab === "threads",
    recordScrollOffset: mocks.recordScrollOffset,
    getScrollOffset: mocks.getScrollOffset,
  }),
}));

import { MachinePill } from "../fleet/MachinePill";
import { MobileBotActionChip } from "../goat-bot/MobileBotSvgChips";
import { ThreadsTabDemoView } from "./ThreadsTabDemoView";
import { ThreadsTabHeader } from "./ThreadsTabHeader";
import {
  WORKSPACE_TAB_HEADER,
  WorkspaceTabHeader,
  WorkspaceTabHeaderButton,
} from "./WorkspaceTabHeader";

let root: Root | null = null;
let container: HTMLDivElement;

function render(element: ReactNode) {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  act(() => root!.render(element));
}

function styleOf(testID: string) {
  const node = container.querySelector('[data-testid="' + testID + '"]');
  expect(node).not.toBeNull();
  return JSON.parse(node!.getAttribute("data-style") ?? "null") as Record<string, unknown>;
}

function headerLayout() {
  return {
    header: styleOf("workspace-tab-header"),
    row: styleOf("workspace-tab-header-row"),
    leading: styleOf("workspace-tab-header-leading"),
    title: styleOf("workspace-tab-header-title"),
    trailing: styleOf("workspace-tab-header-trailing"),
  };
}

const EXPECTED_LAYOUT = {
  header: { paddingTop: 47 },
  row: {
    flexDirection: "row",
    alignItems: "center",
    height: 52,
    paddingHorizontal: 16,
    gap: 8,
  },
  leading: { width: 44, height: 44, alignItems: "flex-start", justifyContent: "center" },
  title: {
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
  },
  trailing: { width: 44, height: 44, alignItems: "flex-end", justifyContent: "center" },
};

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mocks.demo.enabled = false;
  mocks.threadsTab.searchMode = "resting";
  mocks.threadsTab.query = "";
  mocks.dispatch.mockReset();
  mocks.recordScrollOffset.mockReset();
  mocks.keyboardCommands.clear();
});

afterEach(() => {
  mocks.platform.OS = "ios";
  act(() => root?.unmount());
  root = null;
  container.remove();
});

describe("WorkspaceTabHeader", () => {
  it("puts the full-slot action outside the clipping glass, anchored at the outer edge", () => {
    render(<ThreadsTabHeader onOpenAccountMenu={vi.fn()} />);
    const action = container.querySelector('button[aria-label="Search threads"]')!;
    expect(action.querySelector('[data-testid="glass"]')?.querySelector("[data-symbol]")).toBeTruthy();
    expect([...action.classList]).toEqual(
      expect.arrayContaining(["size-full", "items-end", "justify-center"]),
    );
  });

  it("fits 48dp Android targets without moving the edges or reducing the narrow title space", async () => {
    mocks.platform.OS = "android";
    vi.resetModules();
    const { WorkspaceTabHeader: Header } = await import("./WorkspaceTabHeader");
    render(<Header onOpenAccountMenu={vi.fn()} title="Inbox" trailing={null} />);
    expect(headerLayout()).toEqual({
      ...EXPECTED_LAYOUT,
      row: { ...EXPECTED_LAYOUT.row, gap: 4 },
      leading: { ...EXPECTED_LAYOUT.leading, width: 48, height: 48 },
      trailing: { ...EXPECTED_LAYOUT.trailing, width: 48, height: 48 },
    });
  });

  const minimumTarget = [
    "min-h-[44px]",
    "min-w-[44px]",
    "android:min-h-[48px]",
    "android:min-w-[48px]",
  ];

  it("lets the machine selector shrink within the title down to the platform minimum", () => {
    render(
      <WorkspaceTabHeader
        onOpenAccountMenu={vi.fn()}
        title={
          <MachinePill machineName="Long machine name" onlineCount={1} totalCount={2} onPress={vi.fn()} />
        }
        trailing={null}
      />,
    );
    const pill = container.querySelector('[data-testid="workspace-tab-header-title"] button')!;
    expect([...pill.classList]).toEqual(expect.arrayContaining([...minimumTarget, "shrink"]));
  });

  it("keeps compact machine filters at their natural width in horizontal scroll rows", () => {
    render(<MachinePill compact machineName="Mac" onlineCount={1} totalCount={2} onPress={vi.fn()} />);
    const pill = container.querySelector("button")!;
    expect([...pill.classList]).toEqual(expect.arrayContaining(minimumTarget));
    expect(pill.classList.contains("shrink")).toBe(false);
  });

  it("keeps the show-more chip's 36pt pill inside its full 44pt platform target", () => {
    const more = vi.fn();
    render(<MobileBotActionChip testID="more" label="Show more" onPress={more} />);
    const action = container.querySelector<HTMLButtonElement>('button[data-testid="more"]')!;
    expect([...action.classList]).toEqual(expect.arrayContaining(minimumTarget));
    // Since #6181 the visible pill is 36pt with a hairline rim; the Pressable around it keeps the 44pt target.
    expect(action.firstElementChild?.classList.contains("min-h-[36px]")).toBe(true);
    expect(action.firstElementChild?.classList.contains("rounded-full")).toBe(true);
    act(() => action.click());
    expect(more).toHaveBeenCalledOnce();
  });

  it("owns the top safe area, a fixed top row and equal 44pt avatar and trailing slots", () => {
    render(
      <WorkspaceTabHeader
        onOpenAccountMenu={() => {}}
        title={<span>Inbox</span>}
        trailing={
          <WorkspaceTabHeaderButton accessibilityLabel="History" icon="clock" onPress={() => {}} />
        }
      />,
    );

    expect(WORKSPACE_TAB_HEADER).toEqual({
      rowHeight: 52,
      edge: 16,
      gap: 8,
      slot: 44,
      button: 38,
      icon: 18,
    });
    expect(headerLayout()).toEqual(EXPECTED_LAYOUT);
    expect(styleOf("glass")).toEqual({ width: 38, height: 38, borderRadius: 19 });
    expect(
      container
        .querySelector('[data-testid="workspace-tab-header-leading"] button')
        ?.getAttribute("data-label"),
    ).toBe("G");
  });

  it("shows the preview account only while the preview demo is on", () => {
    mocks.demo.enabled = true;
    render(<WorkspaceTabHeader onOpenAccountMenu={() => {}} title={null} trailing={null} />);
    expect(container.querySelector('[aria-label="Account menu"]')?.getAttribute("data-label")).toBe(
      "Jun",
    );
  });
});

describe("Threads tab header", () => {
  it("uses the shared header with GOAT 1's brand title and a search button in the trailing slot", () => {
    const openMenu = vi.fn();
    render(<ThreadsTabHeader onOpenAccountMenu={openMenu} />);

    expect(headerLayout()).toEqual(EXPECTED_LAYOUT);

    const title = container.querySelector('[data-testid="workspace-tab-header-title"]')!;
    expect(title.querySelector('[data-testid="connection-title"]')).not.toBeNull();
    expect(title.querySelector('[data-testid="brand-title"]')?.getAttribute("aria-label")).toBe(
      "GOAT, Threads",
    );
    const leading = container.querySelector('[data-testid="workspace-tab-header-leading"]')!;
    act(() => leading.querySelector("button")!.click());
    expect(openMenu).toHaveBeenCalledTimes(1);

    const search = container.querySelector(
      '[data-testid="workspace-tab-header-trailing"] button[aria-label="Search threads"]',
    ) as HTMLButtonElement | null;
    expect(search).not.toBeNull();
    expect(container.querySelector('[aria-label="search-threads"]')).toBeNull();
    act(() => search!.click());
    expect(mocks.dispatch.mock.calls).toEqual([
      [{ type: "scroll", tab: "threads", offset: 120 }],
      [{ type: "search", tab: "threads" }],
    ]);
  });

  it("keeps the search field under the top row while searching and cancels from the same slot", () => {
    mocks.threadsTab.searchMode = "active";
    mocks.threadsTab.query = "deploy";
    render(<ThreadsTabHeader onOpenAccountMenu={() => {}} />);

    const field = container.querySelector(
      '[data-testid="workspace-tab-header"] input[aria-label="search-threads"]',
    ) as HTMLInputElement | null;
    expect(field?.value).toBe("deploy");
    expect(field?.getAttribute("data-autofocus")).toBe("true");
    expect(mocks.keyboardCommands.has("focusSearch")).toBe(true);

    const cancel = container.querySelector(
      '[data-testid="workspace-tab-header-trailing"] button[aria-label="Cancel search"]',
    ) as HTMLButtonElement | null;
    act(() => cancel!.click());
    expect(mocks.recordScrollOffset).toHaveBeenCalledWith("threads", 40);
    expect(mocks.dispatch).toHaveBeenCalledWith({ type: "cancel", tab: "threads" });
  });

  it("renders the preview Threads list under the same header", () => {
    mocks.demo.enabled = true;
    render(<ThreadsTabDemoView onOpenAccountMenu={() => {}} onNewTask={() => {}} />);
    expect(headerLayout()).toEqual(EXPECTED_LAYOUT);
    expect(
      container.querySelector(
        '[data-testid="workspace-tab-header-title"] [data-testid="brand-title"]',
      ),
    ).not.toBeNull();
    expect(
      container.querySelectorAll('[data-testid="workspace-tab-header-trailing"] button'),
    ).toHaveLength(1);
  });
});

describe("tab screens", () => {
  // Owner report 2026-12-04 (TestFlight 29938912): each tab drew its own top bar, so the avatar's
  // size, ring and position moved between Bots, Threads, Inbox and Library.
  it.each([
    "BotsTabScreen.tsx",
    "InboxTabScreen.tsx",
    "LibraryTabScreen.tsx",
    "ThreadsTabHeader.tsx",
    "ThreadsTabDemoView.tsx",
  ])("%s builds its top bar from WorkspaceTabHeader only", (file) => {
    const source = readFileSync(new URL("./" + file, import.meta.url), "utf8");
    expect(source).toContain("<WorkspaceTabHeader");
    expect(source).not.toContain("AccountAvatarButton");
    expect(source).not.toMatch(/paddingTop:\s*insets\.top/);
  });
});
