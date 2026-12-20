// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { Activity, Profiler, act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  fleetSnapshots: [] as Array<unknown>,
  navigate: vi.fn(),
  openSettings: vi.fn(),
  summaryAtom: Symbol("summaryAtom"),
  threadShellsAtom: Symbol("threadShellsAtom"),
  projectsAtom: Symbol("projectsAtom"),
  hotShellSnapshotAtom: Symbol("hotShellSnapshotAtom"),
  routeVisible: true,
  gateReads: [] as Array<{ readonly atom: symbol; readonly visible: boolean }>,
  cachedMachines: [] as Array<{
    id: string;
    lastActivityMs: number;
    waiting: number;
    running: number;
  }>,
  workspace: {
    environments: [] as Array<{
      readonly environmentId: string;
      readonly environmentLabel: string;
      readonly connectionState: string;
    }>,
  },
  presentationById: new Map<
    string,
    {
      readonly serverConfig?: {
        readonly environment: {
          readonly capabilities?: {
            readonly goatBotLibrary?: boolean;
            readonly goatBotNotes?: boolean;
          };
        };
      };
    }
  >(),
  projects: [] as Array<{
    readonly environmentId: string;
    readonly id: string;
    readonly title: string;
    readonly workspaceRoot: string;
  }>,
  threads: [] as Array<{
    readonly environmentId: string;
    readonly id: string;
    readonly projectId: string;
    readonly archivedAt: string | null;
    readonly deletedAt: string | null;
    readonly updatedAt?: string;
  }>,
  demo: {
    enabled: false,
    empty: false,
    accountMenuOpen: false,
    librarySegment: "memory" as const,
    nowCards: [],
    bots: [],
    inbox: [],
    threads: [],
    openPrCount: 0,
    machineCount: 0,
    onlineMachineCount: 0,
    accountName: "",
    accountEmail: "",
  },
  botLibraryMounts: [] as Array<{
    environmentId: string | null;
    connected: boolean;
    supported: boolean;
  }>,
  botMemoryMounts: [] as Array<{
    environmentId: string | null;
    connected: boolean;
    supported: boolean;
  }>,
  hostMemoryMounts: [] as Array<{
    environmentId: string;
    machineLabel: string;
    connected: boolean;
    supported?: boolean;
    searchQuery: string;
  }>,
  phoneCapabilitiesById: new Map<string, ReadonlyArray<string>>(),
}));

vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: {
    label: string;
    leadingContent?: ReactNode;
    selected?: boolean;
    glass?: boolean;
    trailingIcon?: string;
    maxFontSizeMultiplier?: number;
  }) => (
    <span
      data-chip-glass={String(props.glass)}
      data-chip-selected={String(props.selected)}
      data-font-scale={props.maxFontSizeMultiplier}
    >
      {props.leadingContent}
      {props.label}
      <span data-symbol={props.trailingIcon} />
    </span>
  ),
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false, dismiss: vi.fn() },
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="fleet-modal">{props.children}</div> : null,
  View: (props: {
    children?: ReactNode;
    testID?: string;
    className?: string;
    accessibilityRole?: string;
  }) => (
    <div data-testid={props.testID} className={props.className} role={props.accessibilityRole}>
      {props.children}
    </div>
  ),
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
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
vi.mock("../../i18n/I18nProvider", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ navigate: mocks.navigate, addListener: () => () => undefined }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  AppTextInput: (props: {
    accessibilityLabel?: string;
    value?: string;
    placeholder?: string;
    onChangeText?: (value: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      placeholder={props.placeholder}
      value={props.value ?? ""}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../lib/uuid", () => ({
  uuidv4: () => "draft-req-1",
}));
vi.mock("../../state/entities", () => ({
  useProjects: () => mocks.projects,
  useThreadShells: () => mocks.threads,
}));
vi.mock("../../state/projects", () => ({
  environmentProjects: { projectsAtom: mocks.projectsAtom },
}));
vi.mock("../home/home-route-visibility", () => ({
  useHomeRouteVisibility: () => ({ visible: mocks.routeVisible, runWhenCovered: () => {} }),
  useAtomValueWhileVisible: (atom: symbol, visible: boolean) => {
    mocks.gateReads.push({ atom, visible });
    if (atom === mocks.projectsAtom) return mocks.projects;
    if (atom === mocks.threadShellsAtom) return mocks.threads;
    if (atom === mocks.hotShellSnapshotAtom) return { machines: mocks.cachedMachines };
    throw new Error("unexpected atom");
  },
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    presentationById: mocks.presentationById,
  }),
}));
vi.mock("../../state/goat2PhoneCapabilities", () => ({
  GOAT2_PHONE_CAPABILITY_HOST_MEMORY: "host_memory",
  hasGoat2PhoneCapability: (caps: ReadonlyArray<string>, cap: string) => caps.includes(cap),
  useGoat2PhoneCapabilities: (envId: string | null) => ({
    loaded: true,
    capabilities: envId ? (mocks.phoneCapabilitiesById.get(envId) ?? []) : [],
  }),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: symbol) => {
    if (atom === mocks.threadShellsAtom) return mocks.threads;
    if (atom === mocks.hotShellSnapshotAtom) return { machines: mocks.cachedMachines };
    return { count: 0, refs: [] };
  },
}));
vi.mock("../../state/threads", () => ({
  hotShellSnapshotAtom: mocks.hotShellSnapshotAtom,
  decisionInbox: { summaryAtom: mocks.summaryAtom },
  environmentThreadShells: { quietThreadShellsAtom: mocks.threadShellsAtom },
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => mocks.workspace,
}));
vi.mock("@goat2/client/fleet-interest", () => ({
  getMobileFleetSnapshots: () => mocks.fleetSnapshots,
  subscribeMobileFleetSnapshots: () => () => {},
  selectMobileFleetMachine: () => {},
}));
vi.mock("../goat-bot/MobileBotLibrary", () => ({
  MobileBotLibrary: (props: {
    environmentId: string | null;
    connected: boolean;
    supported: boolean;
  }) => {
    mocks.botLibraryMounts.push(props);
    return <div data-testid="mobile-bot-library">{String(props.environmentId)}</div>;
  },
}));
vi.mock("../goat-bot/MobileBotMemory", () => ({
  MobileBotMemory: (props: {
    environmentId: string | null;
    connected: boolean;
    supported: boolean;
  }) => {
    mocks.botMemoryMounts.push(props);
    return <div data-testid="mobile-bot-memory">{String(props.environmentId)}</div>;
  },
}));
vi.mock("../library/HostMemoryBrowser", () => ({
  HostMemoryBrowser: (props: {
    environmentId: string;
    machineLabel: string;
    connected: boolean;
    searchQuery: string;
    footer?: ReactNode;
  }) => {
    mocks.hostMemoryMounts.push(props);
    return (
      <>
        <div data-testid="host-memory-browser">{String(props.environmentId)}</div>
        {props.footer}
      </>
    );
  },
}));
vi.mock("../artifacts/ArtifactsBrowser", () => ({
  ArtifactsBrowser: (props: {
    environmentId: string;
    connected: boolean;
    onSelectThread: (thread: { environmentId: string; id: string }) => void;
  }) => (
    <button
      type="button"
      data-testid="artifacts-browser"
      onClick={() => props.onSelectThread({ environmentId: props.environmentId, id: "t-9" })}
    >
      {String(props.environmentId) + (props.connected ? ":connected" : ":offline")}
    </button>
  ),
}));
vi.mock("../goat-bot/useMobileBotRoster", () => ({
  useMobileBotRoster: () => ({
    environmentId: "stale-roster-env",
    connected: true,
    bots: [],
  }),
}));
vi.mock("../settings/settings-navigation", () => ({
  openSettings: (...args: unknown[]) => mocks.openSettings(...args),
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => false,
  useMobilePreviewDemoState: () => mocks.demo,
}));
vi.mock("./AccountMenuPopover", () => ({
  AccountAvatarButton: (props: { label: string; onPress: () => void }) => (
    <button type="button" aria-label="Account" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("./WorkspaceMuseDock", () => ({
  museDockBottomClearance: () => 96,
}));

import { getFleetUiState, resetFleetUiState, selectFleetMachine } from "../fleet/fleetModel";
import { remoteMachineKey } from "../fleet/threadMachine";
import { defaultHotShellKvStore } from "../../persistence/hot-shell-store";
import { NativePrimaryColumnContext } from "../../native/v5-workspace-context";

const { LibraryTabScreen } = await import("./LibraryTabScreen");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function renderLibrary(onCommit?: (host: HTMLDivElement) => void) {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => {
    root.render(
      <Profiler id="library" onRender={() => onCommit?.(host)}>
        <LibraryTabScreen onOpenAccountMenu={() => {}} />
      </Profiler>,
    );
  });
  return {
    host,
    unmount: () => {
      act(() => root.unmount());
    },
  };
}

describe("LibraryTabScreen live production data", () => {
  beforeEach(() => {
    resetFleetUiState();
    mocks.routeVisible = true;
    mocks.gateReads = [];
    mocks.fleetSnapshots = [];
    defaultHotShellKvStore.deleteKeySync("goat.library.machine.v1");
    mocks.navigate.mockReset();
    mocks.openSettings.mockReset();
    mocks.workspace.environments = [];
    mocks.presentationById.clear();
    mocks.projects = [];
    mocks.threads = [];
    mocks.cachedMachines = [];
    mocks.botLibraryMounts = [];
    mocks.botMemoryMounts = [];
    mocks.hostMemoryMounts = [];
    mocks.phoneCapabilitiesById.clear();
  });

  it("renders real projects with thread counts, filters via inline search, and opens ProjectFiles for all projects including 0-thread projects", () => {
    mocks.workspace.environments = [
      { environmentId: "env-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
      { environmentId: "env-linux", environmentLabel: "Linux Box", connectionState: "connected" },
    ];
    mocks.presentationById.set("env-mac", {
      serverConfig: { environment: { capabilities: {} } },
    });
    mocks.presentationById.set("env-linux", {
      serverConfig: { environment: { capabilities: { goatBotLibrary: true } } },
    });
    mocks.projects = [
      {
        environmentId: "env-mac",
        id: "proj-goat",
        title: "goat2",
        workspaceRoot: "/Users/jun/Developer/goat2",
      },
      {
        environmentId: "env-mac",
        id: "proj-notes",
        title: "handbook",
        workspaceRoot: "/Users/jun/Documents/handbook",
      },
      {
        environmentId: "env-linux",
        id: "proj-pen",
        title: "pen-relay",
        workspaceRoot: "/srv/pen-relay",
      },
    ];
    mocks.threads = [
      {
        environmentId: "env-mac",
        id: "t-1",
        projectId: "proj-goat",
        archivedAt: null,
        deletedAt: null,
        updatedAt: "2026-12-03T00:00:00Z",
      },
      {
        environmentId: "env-mac",
        id: "t-2",
        projectId: "proj-goat",
        archivedAt: null,
        deletedAt: null,
      },
    ];

    const { host, unmount } = renderLibrary();

    // Switch to Files segment
    const filesTab = host.querySelector(
      '[data-testid="library-segment-files"]',
    ) as HTMLButtonElement;
    expect(filesTab.getAttribute("role")).toBe("tab");
    expect(filesTab.getAttribute("aria-label")).toBe("Files");
    act(() => {
      filesTab.click();
    });

    // Real projects for Mac Studio, thread counts shown, no demo fixtures, no v1 MobileBotLibrary when unsupported
    const text = host.textContent ?? "";
    expect(text).toContain("goat2");
    expect(text).toContain("/Users/jun/Developer/goat2");
    expect(text).toContain("2 threads");
    expect(text).toContain("handbook");
    expect(text).toContain("0 threads");
    expect(text).not.toContain("AGENTS.md");
    expect(text).not.toContain("episodic");
    expect(host.querySelector('[data-testid="mobile-bot-library"]')).toBeNull();

    // Clicking project with existing threads navigates to ProjectFiles (project-scoped)
    const goatRow = host.querySelector('button[aria-label="Browse goat2"]') as HTMLButtonElement;
    act(() => {
      goatRow.click();
    });
    expect(mocks.navigate).toHaveBeenCalledWith("ProjectFiles", {
      environmentId: "env-mac",
      projectId: "proj-goat",
      cwd: "/Users/jun/Developer/goat2",
      projectName: "goat2",
    });

    // Clicking project with 0 threads ALSO opens ProjectFiles (NEVER redirects to a Thread draft!)
    mocks.navigate.mockReset();
    const handbookRow = host.querySelector(
      'button[aria-label="Browse handbook"]',
    ) as HTMLButtonElement;
    act(() => {
      handbookRow.click();
    });
    expect(mocks.openSettings).not.toHaveBeenCalled();
    expect(mocks.navigate).toHaveBeenCalledWith("ProjectFiles", {
      environmentId: "env-mac",
      projectId: "proj-notes",
      cwd: "/Users/jun/Documents/handbook",
      projectName: "handbook",
    });
    expect(mocks.navigate).not.toHaveBeenCalledWith("Thread", expect.anything());

    // Top-right button toggles inline filter search (does NOT open SettingsEnvironments)
    const filterButton = host.querySelector(
      'button[aria-label="Filter library"]',
    ) as HTMLButtonElement | null;
    expect(filterButton).not.toBeNull();
    act(() => {
      filterButton?.click();
    });
    expect(mocks.openSettings).not.toHaveBeenCalled();

    const searchInput = host.querySelector("input") as HTMLInputElement | null;
    expect(searchInput).not.toBeNull();
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(searchInput, "handbook");
      searchInput?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(host.querySelector('button[aria-label="Browse handbook"]')).not.toBeNull();
    expect(host.querySelector('button[aria-label="Browse goat2"]')).toBeNull();

    // Collapse search, then switch machine via Machine Pill -> Fleet Switcher Sheet (not modulo cycling)
    act(() => {
      filterButton?.click();
    });
    const machinePill = host.querySelector(
      '[data-testid="library-machine-pill"]',
    ) as HTMLButtonElement;
    expect(machinePill.textContent).toContain("Mac Studio");
    expect(machinePill.textContent).not.toContain("All machines");
    act(() => {
      machinePill.click();
    });
    const linuxOption = host.querySelector(
      '[data-testid="fleet-machine-env-linux"]',
    ) as HTMLButtonElement;
    expect(linuxOption).not.toBeNull();
    act(() => {
      linuxOption.click();
    });
    expect(host.textContent).toContain("pen-relay");
    expect(host.textContent).toContain("Linux Box");
    expect(host.textContent).not.toContain("goat2");
    expect(getFleetUiState().selectedEnvironmentId).toBeNull();
    // Linux Box supports goatBotLibrary -> MobileBotLibrary mounts with Linux Box environmentId
    expect(host.querySelector('[data-testid="mobile-bot-library"]')?.textContent).toBe("env-linux");

    unmount();
  });

  it("holds thread shells, projects and machine activity while a route covers Library", () => {
    mocks.routeVisible = false;
    const covered = renderLibrary();
    const gated = new Set([mocks.projectsAtom, mocks.threadShellsAtom, mocks.hotShellSnapshotAtom]);
    expect(new Set(mocks.gateReads.map((read) => read.atom))).toEqual(gated);
    expect(mocks.gateReads.every((read) => !read.visible)).toBe(true);
    covered.unmount();

    mocks.routeVisible = true;
    mocks.gateReads = [];
    const shown = renderLibrary();
    expect(new Set(mocks.gateReads.map((read) => read.atom))).toEqual(gated);
    expect(mocks.gateReads.every((read) => read.visible)).toBe(true);
    shown.unmount();
  });

  it("stays live in a presented iPad primary column while the detail route has the focus", () => {
    mocks.routeVisible = false;
    const host = document.createElement("div");
    const root = createRoot(host);
    const column = (presented: boolean) => (
      <NativePrimaryColumnContext
        value={{ presented, selectedThreadKey: null, selectedPullRequestKey: null }}
      >
        <LibraryTabScreen onOpenAccountMenu={() => {}} />
      </NativePrimaryColumnContext>
    );
    act(() => root.render(column(true)));
    expect(mocks.gateReads.length).toBeGreaterThan(0);
    expect(mocks.gateReads.every((read) => read.visible)).toBe(true);

    mocks.gateReads = [];
    act(() => root.render(column(false)));
    expect(mocks.gateReads.every((read) => !read.visible)).toBe(true);
    act(() => root.unmount());
  });

  it("adds an Artifacts segment after Files and Memory that opens the machine's artifacts and their thread links", () => {
    mocks.workspace.environments = [
      { environmentId: "env-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.phoneCapabilitiesById.set("env-mac", []);
    const commits: boolean[] = [];
    const { host, unmount } = renderLibrary((view) => {
      if (view.querySelector('[data-testid="library-segment-artifacts"][aria-selected="true"]')) {
        commits.push(Boolean(view.querySelector('[data-testid="artifacts-browser"]')));
      }
    });
    const segments = [...host.querySelectorAll('[data-testid^="library-segment-"]')].map((el) =>
      el.getAttribute("data-testid"),
    );
    expect(segments).toEqual(["library-segment-files", "library-segment-memory", "library-segment-artifacts"]);
    expect(host.querySelector('[data-testid="artifacts-browser"]')).toBeNull();
    act(() => {
      (host.querySelector('[data-testid="library-segment-artifacts"]') as HTMLButtonElement).click();
    });
    expect(commits[0]).toBe(false);
    expect(commits.at(-1)).toBe(true);
    const browser = host.querySelector('[data-testid="artifacts-browser"]') as HTMLButtonElement;
    expect(browser.textContent).toBe("env-mac:connected");
    act(() => {
      browser.click();
    });
    expect(mocks.navigate).toHaveBeenCalledWith("Thread", {
      draft: undefined,
      environmentId: "env-mac",
      threadId: "t-9",
    });
    unmount();
  });

  it("shows honest unavailable card with Browse files when host does not advertise host_memory", () => {
    mocks.workspace.environments = [
      {
        environmentId: "env-restricted",
        environmentLabel: "Mac Studio",
        connectionState: "connected",
      },
    ];
    mocks.presentationById.set("env-restricted", {
      serverConfig: { environment: { capabilities: { goatBotNotes: false } } },
    });
    mocks.phoneCapabilitiesById.set("env-restricted", []);
    mocks.projects = [
      {
        environmentId: "env-restricted",
        id: "proj-goat",
        title: "goat2",
        workspaceRoot: "/Users/jun/Developer/goat2",
      },
    ];

    const { host, unmount } = renderLibrary();

    expect(host.querySelector('[data-testid="host-memory-browser"]')).toBeNull();
    expect(host.querySelector('[data-testid="host-memory-unavailable"]')).not.toBeNull();
    expect(host.textContent).toContain("Memory is managed on Mac Studio");
    expect(host.textContent).toContain(
      "Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.",
    );

    const browseFilesBtn = host.querySelector(
      'button[aria-label="Browse files"]',
    ) as HTMLButtonElement | null;
    expect(browseFilesBtn).not.toBeNull();
    act(() => {
      browseFilesBtn?.click();
    });
    expect(host.textContent).toContain("goat2");
    expect(host.textContent).toContain("/Users/jun/Developer/goat2");

    unmount();
  });

  it("mounts HostMemoryBrowser when host advertises host_memory and switches machines via FleetSwitcherSheet", () => {
    mocks.workspace.environments = [
      { environmentId: "env-goat2", environmentLabel: "Mac Studio", connectionState: "connected" },
      {
        environmentId: "env-notes",
        environmentLabel: "Secondary Host",
        connectionState: "connected",
      },
    ];
    mocks.presentationById.set("env-goat2", {
      serverConfig: { environment: { capabilities: { goatBotNotes: false } } },
    });
    mocks.presentationById.set("env-notes", {
      serverConfig: { environment: { capabilities: { goatBotNotes: true } } },
    });
    mocks.phoneCapabilitiesById.set("env-goat2", ["host_memory"]);
    mocks.phoneCapabilitiesById.set("env-notes", ["host_memory"]);

    const { host, unmount } = renderLibrary();

    const text = host.textContent ?? "";
    expect(host.querySelector('[data-testid="host-memory-browser"]')?.textContent).toBe(
      "env-goat2",
    );
    expect(host.querySelector('[data-testid="mobile-bot-memory"]')).toBeNull();
    expect(text).toContain("~/.goat2/memory");
    expect(text.toLowerCase()).not.toContain("coming soon");
    expect(text).not.toContain("Remote memory browsing is not enabled");

    // Switch machine to env-notes via Machine Pill -> Fleet Switcher Sheet -> mounts both host memory & MobileBotMemory
    const machinePill = host.querySelector(
      '[data-testid="library-machine-pill"]',
    ) as HTMLButtonElement;
    act(() => {
      machinePill.click();
    });
    const secondaryOption = host.querySelector(
      '[data-testid="fleet-machine-env-notes"]',
    ) as HTMLButtonElement;
    expect(secondaryOption).not.toBeNull();
    act(() => {
      secondaryOption.click();
    });
    expect(host.querySelector('[data-testid="host-memory-browser"]')?.textContent).toBe(
      "env-notes",
    );
    expect(host.querySelector('[data-testid="mobile-bot-memory"]')?.textContent).toBe("env-notes");
    // GMOB-04: Memory subtitle always shows ~/.goat2/memory, never legacy ~/.goat/memory, even when goatBotNotes is enabled.
    expect(host.textContent).toContain("~/.goat2/memory");
    expect(host.textContent).not.toContain("~/.goat/memory");
    expect(getFleetUiState().selectedEnvironmentId).toBeNull();
    act(() => selectFleetMachine(EnvironmentId.make("env-goat2")));
    expect(machinePill.textContent).toContain("Mac Studio");
    expect(host.querySelector('[data-testid="host-memory-browser"]')?.textContent).toBe(
      "env-goat2",
    );
    expect(mocks.botMemoryMounts.at(-1)).toMatchObject({
      environmentId: "env-notes",
      connected: true,
      supported: true,
    });

    unmount();
  });

  it("shows calm pair-a-machine card with Scan QR code button when no machine is paired", () => {
    mocks.workspace.environments = [];
    const { host, unmount } = renderLibrary();

    // Owner report 2026-12-04: one shared tab header on Bots, Threads, Inbox and Library,
    // with the title inline in the top row (GOAT 1 has no large tab titles).
    const header = host.querySelector('[data-testid="workspace-tab-header"]');
    expect(
      header?.querySelector('[data-testid="workspace-tab-header-leading"] button[aria-label="Account"]'),
    ).not.toBeNull();
    expect(header?.querySelector('[data-testid="workspace-tab-header-title"]')?.textContent).toBe(
      "Library",
    );
    expect(
      header?.querySelector(
        '[data-testid="workspace-tab-header-trailing"] button[aria-label="Filter library"]',
      ),
    ).not.toBeNull();

    const scanButton = host.querySelector(
      'button[aria-label="Scan pairing QR code"]',
    ) as HTMLButtonElement | null;
    expect(scanButton).not.toBeNull();
    act(() => {
      scanButton?.click();
    });
    expect(mocks.openSettings).toHaveBeenCalledWith(expect.anything(), "SettingsEnvironmentNew");

    unmount();
  });

  it("chooses the most recently active online machine, remembers a Library choice, and leaves the fleet filter alone", () => {
    mocks.workspace.environments = [
      { environmentId: "offline", environmentLabel: "A offline", connectionState: "disconnected" },
      { environmentId: "older", environmentLabel: "B older", connectionState: "connected" },
      { environmentId: "newer", environmentLabel: "C newer", connectionState: "connected" },
    ];
    mocks.threads = [
      {
        environmentId: "offline",
        id: "1",
        projectId: "p",
        archivedAt: null,
        deletedAt: null,
        updatedAt: "2026-12-03T00:00:00Z",
      },
      {
        environmentId: "older",
        id: "2",
        projectId: "p",
        archivedAt: null,
        deletedAt: null,
        updatedAt: "2026-12-01T00:00:00Z",
      },
      {
        environmentId: "newer",
        id: "3",
        projectId: "p",
        archivedAt: null,
        deletedAt: null,
        updatedAt: "2026-12-02T00:00:00Z",
      },
    ];
    for (const id of ["offline", "older", "newer"])
      mocks.phoneCapabilitiesById.set(id, ["host_memory"]);
    const first = renderLibrary();
    const pill = first.host.querySelector(
      '[data-testid="library-machine-pill"]',
    ) as HTMLButtonElement;
    expect(pill.textContent).toContain("C newer");
    expect(pill.getAttribute("aria-label")).toBe("Library machine, C newer. Double tap to change.");
    expect(first.host.querySelector('[data-testid="host-memory-browser"]')?.textContent).toBe(
      "newer",
    );
    act(() => pill.click());
    // The same Fleet Switcher Sheet as the other tabs, without its All machines row.
    const sheet = first.host.querySelector('[data-testid="fleet-switcher-sheet"]')!;
    expect(sheet.textContent).toContain("Machines");
    expect(sheet.querySelector('[data-testid="fleet-option-all"]')).toBeNull();
    expect(sheet.querySelector('[data-testid="fleet-filter-needs_you"]')).not.toBeNull();
    const rows = Array.from(sheet.querySelectorAll('[data-testid^="fleet-machine-"]'));
    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual([
      "C newer, Online",
      "B older, Online",
      "A offline, Offline",
    ]);
    act(() => (rows[1] as HTMLButtonElement).click());
    expect(getFleetUiState().selectedEnvironmentId).toBeNull();
    expect(first.host.querySelector('[data-testid="host-memory-browser"]')?.textContent).toBe(
      "older",
    );
    act(() => selectFleetMachine(EnvironmentId.make("newer")));
    act(() => selectFleetMachine(null));
    expect(first.host.querySelector('[data-testid="host-memory-browser"]')?.textContent).toBe(
      "older",
    );
    act(() =>
      (
        first.host.querySelector('[data-testid="library-machine-pill"]') as HTMLButtonElement
      ).click(),
    );
    act(() =>
      (
        first.host.querySelector('[data-testid="fleet-machine-older"]') as HTMLButtonElement
      ).click(),
    );
    first.unmount();
    const second = renderLibrary();
    expect(
      second.host.querySelector('[data-testid="library-machine-pill"]')?.textContent,
    ).toContain("B older");
    act(() => selectFleetMachine(EnvironmentId.make("newer")));
    expect(
      second.host.querySelector('[data-testid="library-machine-pill"]')?.textContent,
    ).toContain("C newer");
    act(() => selectFleetMachine(null));
    expect(
      second.host.querySelector('[data-testid="library-machine-pill"]')?.textContent,
    ).toContain("B older");
    second.unmount();
  });

  it("orders connecting machines before offline machines and shows their status", () => {
    mocks.workspace.environments = [
      { environmentId: "offline", environmentLabel: "A offline", connectionState: "disconnected" },
      {
        environmentId: "connecting",
        environmentLabel: "B connecting",
        connectionState: "connecting",
      },
      { environmentId: "online", environmentLabel: "C online", connectionState: "connected" },
      { environmentId: "sleeping", environmentLabel: "D sleeping", connectionState: "available" },
      { environmentId: "error", environmentLabel: "E error", connectionState: "error" },
    ];
    mocks.cachedMachines = [{ id: "offline", lastActivityMs: 10, waiting: 0, running: 0 }];
    const { host, unmount } = renderLibrary();
    try {
      act(() =>
        (host.querySelector('[data-testid="library-machine-pill"]') as HTMLButtonElement).click(),
      );
      const rows = Array.from(host.querySelectorAll('[data-testid^="fleet-machine-"]'));
      expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual([
        "C online, Online",
        "B connecting, Connecting",
        "A offline, Offline",
        "D sleeping, Sleeping",
        "E error, Error",
      ]);
      expect(rows[1]?.querySelector(".bg-attention")).not.toBeNull();
      expect(rows[2]?.querySelector(".bg-icon-muted")).not.toBeNull();
      expect(rows[3]?.querySelector(".bg-icon-muted")).not.toBeNull();
      expect(rows[4]?.querySelector(".bg-danger-foreground")).not.toBeNull();
    } finally {
      unmount();
    }
  });

  it("shows a noninteractive machine name when only one machine exists", () => {
    mocks.workspace.environments = [
      { environmentId: "only", environmentLabel: "Only machine", connectionState: "connected" },
    ];
    const { host, unmount } = renderLibrary();
    const pill = host.querySelector('[data-testid="library-machine-pill"]')!;
    expect(pill.textContent).toContain("Only machine");
    expect(pill.tagName).not.toBe("BUTTON");
    expect(pill.querySelector('[data-symbol="chevron.down"]')).toBeNull();
    unmount();
  });

  it("names a selected remote machine and says its files and memory are not browsable", () => {
    mocks.workspace.environments = [
      { environmentId: "paired", environmentLabel: "Paired Mac", connectionState: "connected" },
    ];
    mocks.fleetSnapshots = [{ environmentId: "paired", localNodeId: "paired-node", machines: [
      { status: { machine: { nodeId: "peer", name: "Peer Mac" }, state: "online" } },
    ] }];
    selectFleetMachine(remoteMachineKey(EnvironmentId.make("paired"), "peer"));
    const { host, unmount } = renderLibrary();
    expect(host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toContain("Peer Mac");
    expect(host.textContent).not.toContain("Paired Mac");
    expect(host.textContent).toContain("Memory is not available for this machine.");
    expect(mocks.hostMemoryMounts).toHaveLength(0);
    expect(getFleetUiState().selectedEnvironmentId).toBe(remoteMachineKey(EnvironmentId.make("paired"), "peer"));
    unmount();
  });

  it("keeps the last browsable Library machine when a remote machine is picked", () => {
    mocks.workspace.environments = [
      { environmentId: "mac-a", environmentLabel: "Mac A", connectionState: "connected" },
      { environmentId: "mac-b", environmentLabel: "Mac B", connectionState: "connected" },
    ];
    mocks.fleetSnapshots = [{ environmentId: "mac-a", localNodeId: "a-node", machines: [
      { status: { machine: { nodeId: "peer", name: "Peer Mac" }, state: "online" } },
    ] }];
    const first = renderLibrary();
    const openSheet = () =>
      act(() => (first.host.querySelector('[data-testid="library-machine-pill"]') as HTMLButtonElement).click());
    const row = (label: string) =>
      Array.from(first.host.querySelectorAll('[data-testid^="fleet-machine-"]')).find((el) =>
        el.getAttribute("aria-label")?.startsWith(label),
      ) as HTMLButtonElement;
    openSheet();
    act(() => row("Mac B").click());
    openSheet();
    act(() => row("Peer Mac").click());
    expect(first.host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toContain("Peer Mac");
    first.unmount();
    const second = renderLibrary();
    expect(second.host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toContain("Mac B");
    second.unmount();
  });

  it("falls back to the paired machine when a remote machine sorts first", () => {
    mocks.workspace.environments = [
      { environmentId: "paired", environmentLabel: "Paired Mac", connectionState: "disconnected" },
    ];
    mocks.fleetSnapshots = [{ environmentId: "paired", localNodeId: "paired-node", machines: [
      { status: { machine: { nodeId: "peer", name: "Peer Mac" }, state: "online" } },
    ] }];
    const { host, unmount } = renderLibrary();
    expect(host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toContain("Paired Mac");
    expect(host.textContent).not.toContain("Pair a machine");
    unmount();
  });

  it("ignores a remote machine saved as Library's last-used machine", () => {
    mocks.workspace.environments = [
      { environmentId: "paired", environmentLabel: "Paired Mac", connectionState: "connected" },
    ];
    mocks.fleetSnapshots = [{ environmentId: "paired", localNodeId: "paired-node", machines: [
      { status: { machine: { nodeId: "peer", name: "Peer Mac" }, state: "online" } },
    ] }];
    defaultHotShellKvStore.setStringSync("goat.library.machine.v1", remoteMachineKey(EnvironmentId.make("paired"), "peer"));
    const { host, unmount } = renderLibrary();
    expect(host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toContain("Paired Mac");
    unmount();
  });

  it("uses cached activity for online machines without live thread shells", () => {
    mocks.workspace.environments = [
      { environmentId: "a", environmentLabel: "A", connectionState: "connected" },
      { environmentId: "b", environmentLabel: "B", connectionState: "connected" },
    ];
    mocks.cachedMachines = [
      { id: "a", lastActivityMs: 10, waiting: 0, running: 0 },
      { id: "b", lastActivityMs: 20, waiting: 0, running: 0 },
    ];
    const { host, unmount } = renderLibrary();
    expect(host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toBe("B");
    unmount();
  });

  it("keeps a local pick on reveal but never revives it after the shared machine changes", () => {
    mocks.workspace.environments = ["A", "B", "C"].map((id) => ({
      environmentId: id, environmentLabel: "Mac " + id, connectionState: "connected",
    }));
    selectFleetMachine(EnvironmentId.make("A"));
    const host = document.createElement("div");
    const root = createRoot(host);
    const render = (mode: "visible" | "hidden") => act(() => root.render(
      <Activity mode={mode}><LibraryTabScreen onOpenAccountMenu={() => {}} /></Activity>,
    ));
    const pill = () => host.querySelector<HTMLButtonElement>('[data-testid="library-machine-pill"]')!;
    try {
      render("visible");
      act(() => pill().click());
      act(() => host.querySelector<HTMLButtonElement>('[data-testid="fleet-machine-B"]')!.click());
      expect(pill().textContent).toContain("Mac B");
      render("hidden");
      render("visible");
      expect(pill().textContent).toContain("Mac B");
      render("hidden");
      act(() => {
        selectFleetMachine(EnvironmentId.make("C"));
        selectFleetMachine(EnvironmentId.make("A"));
      });
      render("visible");
      expect(pill().textContent).toContain("Mac A");
      act(() => pill().click());
      act(() => host.querySelector<HTMLButtonElement>('[data-testid="fleet-machine-B"]')!.click());
      act(() => selectFleetMachine(EnvironmentId.make("C")));
      expect(pill().textContent).toContain("Mac C");
      act(() => selectFleetMachine(EnvironmentId.make("A")));
      expect(pill().textContent).toContain("Mac A");
    } finally {
      act(() => root.unmount());
    }
  });

  it("searches fleets larger than eight and keeps a single-machine shared filter unchanged", () => {
    mocks.workspace.environments = Array.from({ length: 9 }, (_, i) => ({
      environmentId: `machine-${i}`,
      environmentLabel: `Machine ${i}`,
      connectionState: "connected",
    }));
    selectFleetMachine(EnvironmentId.make("machine-0"));
    const { host, unmount } = renderLibrary();
    act(() =>
      (host.querySelector('[data-testid="library-machine-pill"]') as HTMLButtonElement).click(),
    );
    const input = host.querySelector('input[aria-label="Search machines"]') as HTMLInputElement;
    expect(input).not.toBeNull();
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(
        input,
        "Machine 8",
      );
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(host.querySelector('[data-testid="fleet-machine-machine-0"]')).toBeNull();
    act(() =>
      (host.querySelector('[data-testid="fleet-machine-machine-8"]') as HTMLButtonElement).click(),
    );
    expect(host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toContain(
      "Machine 8",
    );
    expect(getFleetUiState().selectedEnvironmentId).toBe("machine-0");
    unmount();
  });

  it("switches Library to any machine in two taps from the health filters", () => {
    mocks.workspace.environments = [
      { environmentId: "studio", environmentLabel: "Mac Studio", connectionState: "connected" },
      { environmentId: "mini", environmentLabel: "Mac mini", connectionState: "connected" },
      { environmentId: "air", environmentLabel: "MacBook Air", connectionState: "disconnected" },
    ];
    mocks.cachedMachines = [
      { id: "studio", lastActivityMs: 30, waiting: 0, running: 0 },
      { id: "mini", lastActivityMs: 10, waiting: 2, running: 0 },
    ];
    for (const id of ["studio", "mini", "air"]) mocks.phoneCapabilitiesById.set(id, ["host_memory"]);
    const { host, unmount } = renderLibrary();
    try {
      act(() =>
        (host.querySelector('[data-testid="library-machine-pill"]') as HTMLButtonElement).click(),
      );
      const sheet = host.querySelector('[data-testid="fleet-switcher-sheet"]')!;
      expect(sheet.querySelector('[data-testid="fleet-filter-needs_you"]')?.textContent).toBe(
        "Needs you1",
      );
      expect(sheet.querySelector('[data-testid="fleet-filter-offline"]')?.textContent).toBe(
        "Offline1",
      );
      act(() =>
        (sheet.querySelector('[data-testid="fleet-filter-needs_you"]') as HTMLButtonElement).click(),
      );
      const rows = Array.from(host.querySelectorAll('[data-testid^="fleet-machine-"]'));
      expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual([
        "Mac mini, Needs you · 2",
      ]);
      act(() => (rows[0] as HTMLButtonElement).click());
      expect(host.querySelector('[data-testid="fleet-switcher-sheet"]')).toBeNull();
      expect(host.querySelector('[data-testid="library-machine-pill"]')?.textContent).toContain(
        "Mac mini",
      );
      expect(host.querySelector('[data-testid="host-memory-browser"]')?.textContent).toBe("mini");
      // A Library pick stays Library's own: the other tabs keep their machine filter.
      expect(getFleetUiState().selectedEnvironmentId).toBeNull();
      // ...and it is a recent machine in every tab's sheet.
      expect(getFleetUiState().recentIds[0]).toBe("mini");
      act(() =>
        (host.querySelector('[data-testid="library-machine-pill"]') as HTMLButtonElement).click(),
      );
      expect(
        host.querySelector('[data-testid="fleet-section-recent"]')?.textContent,
      ).toContain("Recent");
    } finally {
      unmount();
    }
  });
});
