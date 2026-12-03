// @vitest-environment jsdom
import { act, createContext, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  openSettings: vi.fn(),
  selectTab: vi.fn(),
  selectDetail: vi.fn(),
  nowMs: Date.parse("2026-12-01T15:00:00.000Z"),
  fleetSnapshots: [] as Array<unknown>,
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
  workspace: {
    environments: [] as Array<{
      readonly environmentId: string;
      readonly environmentLabel: string;
      readonly connectionState: string;
    }>,
  },
  roster: {
    bots: [{ kind: "main" as const, profile: null }] as Array<
      | {
          readonly kind: "main";
          readonly profile: {
            readonly name: string;
            readonly environmentId?: string;
            readonly sessionThreadId?: string;
          } | null;
        }
      | {
          readonly kind: "member";
          readonly profile: {
            readonly botId: string;
            readonly name: string;
            readonly purpose: string;
            readonly environmentId: string;
            readonly sessionThreadId: string;
          };
        }
    >,
  },
  inboxItems: [] as Array<Record<string, unknown>>,
  threads: [] as Array<Record<string, unknown>>,
  inboxAtom: Symbol("inboxAtom"),
  inboxSummaryAtom: Symbol("inboxSummaryAtom"),
  threadsAtom: Symbol("threadsAtom"),
  allThreadShellsAtom: Symbol("allThreadShellsAtom"),
}));

vi.mock("@goat/client-runtime/goat2/fleet-interest", () => ({
  getMobileFleetSnapshots: () => mocks.fleetSnapshots,
  subscribeMobileFleetSnapshots: () => () => {},
  selectMobileFleetMachine: () => {},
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

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="fleet-modal">{props.children}</div> : null,
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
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
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("@effect/atom-react", () => {
  const resolveMockAtom = (atom: symbol) => {
    if (atom === mocks.inboxAtom) return { items: mocks.inboxItems };
    if (atom === mocks.inboxSummaryAtom) return { count: mocks.inboxItems.length, refs: [] };
    if (atom === mocks.threadsAtom || atom === mocks.allThreadShellsAtom) return mocks.threads;
    return [];
  };
  return {
    useAtomValue: resolveMockAtom,
    RegistryContext: createContext({
      get: resolveMockAtom,
      subscribe: () => () => undefined,
    }),
  };
});
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  AppTextInput: (props: { value?: string; onChangeText?: (value: string) => void }) => (
    <input
      value={props.value ?? ""}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("../../i18n/I18nProvider", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../lib/clock", () => ({
  useNowMinuteMs: () => mocks.nowMs,
}));
vi.mock("../../state/threads", () => ({
  decisionInbox: { itemsAtom: mocks.inboxAtom, summaryAtom: mocks.inboxSummaryAtom },
  environmentThreadShells: {
    threadShellsAtom: mocks.allThreadShellsAtom,
    quietThreadShellsAtom: mocks.allThreadShellsAtom,
  },
  steadyNavigationThreadShellsAtom: mocks.threadsAtom,
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => mocks.workspace,
}));
vi.mock("../goat-bot/GoatBotFace", () => ({
  GoatBotFace: () => <span data-testid="goat-bot-face" />,
}));
vi.mock("../goat-bot/useMobileBotRoster", () => ({
  useMobileBotRoster: () => mocks.roster,
}));
vi.mock("../goat-bot/useMobileGoatBotFace", () => ({
  useMobileGoatBotFace: () => ({ state: "idle" }),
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
vi.mock("./useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => mocks.selectDetail,
}));
vi.mock("./useSelectWorkspaceTab", () => ({
  useSelectWorkspaceTab: () => mocks.selectTab,
}));
vi.mock("./WorkspaceBotGlyph", () => ({
  WorkspaceBotGlyph: (props: { shape: string; needsYou?: boolean }) => (
    <span data-glyph={props.shape} data-needs-you={String(Boolean(props.needsYou))} />
  ),
}));
vi.mock("./WorkspaceMuseDock", () => ({
  museDockBottomClearance: () => 120,
}));

const { BotsTabScreen } = await import("./BotsTabScreen");
const { resetFleetUiState, selectFleetMachine } = await import("../fleet/fleetModel");
const { remoteMachineKey } = await import("../fleet/threadMachine");
const { EnvironmentId } = await import("@goat/contracts");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function makeShell(overrides: Record<string, unknown> = {}) {
  const id = (overrides.id as string) ?? "thread-1";
  const environmentId = (overrides.environmentId as string) ?? "env-uuid-mac";
  const status = (overrides.status as string) ?? "idle";
  const pendingRuntimeRequest = overrides.pendingRuntimeRequest ?? null;
  const activityStartedAt = overrides.activityStartedAt as string | null | undefined;
  const createdBy = (overrides.createdBy as string) ?? "user";
  const creationSource = (overrides.creationSource as string) ?? "mobile";
  const relationshipToParent = overrides.relationshipToParent as string | undefined;
  const latestAnswerExcerpt = overrides.latestAnswerExcerpt as string | undefined;

  return {
    environmentId,
    id,
    projectId: "proj-1",
    title: (overrides.title as string) ?? "Untitled thread",
    interactionMode: "default",
    hasActionableProposedPlan: false,
    hasPendingApprovals: Boolean(overrides.hasPendingApprovals),
    hasPendingUserInput: Boolean(overrides.hasPendingUserInput),
    pendingSubagentRequest: null,
    archivedAt: (overrides.archivedAt as string | null) ?? null,
    deletedAt: (overrides.deletedAt as string | null) ?? null,
    updatedAt: (overrides.updatedAt as string) ?? "2026-12-01T14:58:00.000Z",
    lineage: relationshipToParent
      ? { relationshipToParent, parentThreadId: "parent-1" }
      : { relationshipToParent: null, parentThreadId: null },
    latestRun: overrides.latestRun ?? null,
    runtime:
      overrides.runtime !== undefined
        ? overrides.runtime
        : status === "running" || status === "waiting"
          ? {
              status,
              activeRunId: "run-1",
              activityStartedAt: activityStartedAt ?? null,
              providerInstanceId: "prov-1",
              providerName: null,
              lastError: null,
              updatedAt: "2026-12-01T14:58:00.000Z",
            }
          : null,
    source: {
      status,
      pendingRuntimeRequest,
      createdBy,
      creationSource,
      activityRunStartedAt: activityStartedAt ?? null,
      latestAnswerExcerpt: latestAnswerExcerpt ?? null,
    },
  };
}

function renderBots() {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => {
    root.render(<BotsTabScreen onOpenAccountMenu={() => {}} onNewTask={() => {}} />);
  });
  return {
    host,
    unmount: () => {
      act(() => root.unmount());
    },
  };
}

describe("BotsTabScreen live production data", () => {
  beforeEach(() => {
    resetFleetUiState();
    mocks.fleetSnapshots = [];
    mocks.navigate.mockReset();
    mocks.openSettings.mockReset();
    mocks.selectTab.mockReset();
    mocks.selectDetail.mockReset();
    mocks.workspace.environments = [];
    mocks.roster.bots = [{ kind: "main", profile: null }];
    mocks.inboxItems = [];
    mocks.threads = [];
  });

  it("shows a selected remote machine from fleet presence even before it has cards", () => {
    const environmentId = EnvironmentId.make("env-uuid-mac");
    mocks.workspace.environments = [{ environmentId, environmentLabel: "Mac", connectionState: "connected" }];
    mocks.fleetSnapshots = [{ environmentId, localNodeId: "mac", machines: [
      { status: { machine: { nodeId: "peer", name: "Remote peer" }, state: "online" } },
    ] }];
    selectFleetMachine(remoteMachineKey(environmentId, "peer"));
    const screen = renderBots();
    expect(screen.host.querySelector('[data-testid="bots-machine-pill"]')?.textContent).toContain("Remote peer");
    expect(screen.host.querySelector('[data-testid="bots-machine-pill"]')?.textContent).toContain("2/2");
    screen.unmount();
  });

  it("renders deduplicated Now cards with resolved machine labels and working durations, and never demo fixtures", () => {
    mocks.workspace.environments = [
      {
        environmentId: "env-uuid-mac",
        environmentLabel: "Mac Studio",
        connectionState: "connected",
      },
      {
        environmentId: "env-uuid-linux",
        environmentLabel: "Linux Box",
        connectionState: "connected",
      },
    ];
    mocks.inboxItems = [
      {
        id: "dec-1",
        kind: "approval",
        ref: { environmentId: "env-uuid-mac", threadId: "t-wait-1" },
        routing: { routedTo: "person", threadTitle: "Deploy helper" },
        request: { appName: "Allow git push?" },
      },
    ];
    mocks.threads = [
      // Duplicate of inbox item on same environmentId:threadId — must be deduped!
      makeShell({
        id: "t-wait-1",
        environmentId: "env-uuid-mac",
        title: "Deploy helper",
        status: "waiting",
        hasPendingApprovals: true,
      }),
      // Separate waiting thread NOT in inbox — must appear in Now strip + Needs you section
      makeShell({
        id: "t-wait-2",
        environmentId: "env-uuid-linux",
        title: "Confirm SQLite migration",
        status: "waiting",
        pendingRuntimeRequest: { id: "req-2", kind: "user_input" },
      }),
      // Working thread with activityStartedAt 5m ago
      makeShell({
        id: "t-work-1",
        environmentId: "env-uuid-mac",
        title: "Refactor Pen relay",
        status: "running",
        activityStartedAt: "2026-12-01T14:55:00.000Z",
      }),
      // Fourth thread should be capped at 3 in the Now strip
      makeShell({
        id: "t-work-2",
        environmentId: "env-uuid-linux",
        title: "Build Android APK",
        status: "running",
      }),
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    // Human-readable machine labels, NEVER raw UUIDs
    expect(text).toContain("Mac Studio");
    expect(text).toContain("Linux Box");
    expect(text).not.toContain("env-uuid-mac");
    expect(text).not.toContain("env-uuid-linux");

    // Honest working duration subtitle
    expect(text).toContain("Working 5m · Mac Studio");

    // Deduped needs-you items (Allow git push? + Confirm SQLite migration) + 1 working card = 3 Now cards
    const nowCards = host.querySelectorAll('[data-testid="bots-now-card"]');
    expect(nowCards.length).toBe(3);

    // Waiting shell thread appears in Needs you section too
    expect(text).toContain("Needs you");
    expect(text).toContain("Confirm SQLite migration");

    // Never render demo fixture copy
    expect(text).not.toContain("CI Watch");
    expect(text).not.toContain("Release Notes");
    expect(text).not.toContain("Merge PR #7712?");

    unmount();
  });

  it("derives live roster subtitles from threads and surfaces bot-kind shell threads in Bot activity", () => {
    mocks.workspace.environments = [
      {
        environmentId: "env-uuid-mac",
        environmentLabel: "Mac Studio",
        connectionState: "connected",
      },
    ];
    mocks.roster.bots = [
      { kind: "main", profile: { name: "GOAT" } },
      {
        kind: "member",
        profile: {
          botId: "bot-1",
          name: "Ops Bot",
          purpose: "Watches builds",
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-1",
        },
      },
      {
        kind: "member",
        profile: {
          botId: "bot-2",
          name: "Docs Bot",
          purpose: "Updates docs",
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-2",
        },
      },
      {
        kind: "member",
        profile: {
          botId: "bot-3",
          name: "Nightly Bot",
          purpose: "Checks nightly runs",
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-3",
        },
      },
    ];
    mocks.threads = [
      makeShell({
        id: "t-bot-3",
        environmentId: "env-uuid-mac",
        title: "Nightly smoke suite",
        status: "running",
        activityStartedAt: "2026-12-01T14:52:00.000Z",
      }),
      makeShell({
        id: "t-sub-1",
        environmentId: "env-uuid-mac",
        title: "Audit mobile tabs",
        status: "running",
        createdBy: "agent",
        relationshipToParent: "subagent",
      }),
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    // Fourth roster entry appears in Bots list with derived live thread subtitle (not static "Member bot")
    expect(text).toContain("Nightly Bot");
    expect(text).toContain("Working 8m · Mac Studio");
    expect(text).not.toContain("Member bot");

    // Bot-kind / subagent shell thread appears in Bot activity and navigates to Thread on press
    expect(text).toContain("Audit mobile tabs");
    expect(text).toContain("Working · Mac Studio");

    const activityButton = host.querySelector(
      'button[aria-label*="Audit mobile tabs"]',
    ) as HTMLButtonElement | null;
    expect(activityButton).not.toBeNull();
    act(() => {
      activityButton?.click();
    });
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "Thread",
      params: { environmentId: "env-uuid-mac", threadId: "t-sub-1" },
    });

    unmount();
  });

  it("shows recent non-archived live shell threads when no member bots exist on a GOAT 2 host", () => {
    mocks.workspace.environments = [
      {
        environmentId: "env-uuid-mac",
        environmentLabel: "Mac Studio",
        connectionState: "connected",
      },
    ];
    mocks.roster.bots = [{ kind: "main", profile: null }];
    mocks.threads = [
      makeShell({
        id: "t-live-1",
        environmentId: "env-uuid-mac",
        title: "Wire mobile tabs live",
        status: "idle",
      }),
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(text).toContain("Wire mobile tabs live");
    expect(text).toContain("Mac Studio");

    const row = host.querySelector(
      'button[aria-label*="Wire mobile tabs live"]',
    ) as HTMLButtonElement | null;
    expect(row).not.toBeNull();
    act(() => {
      row?.click();
    });
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "Thread",
      params: { environmentId: "env-uuid-mac", threadId: "t-live-1" },
    });

    unmount();
  });

  it("keeps the Pen 2 QR pairing card when no machines are paired", () => {
    mocks.workspace.environments = [];
    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(text).toContain("Pair your GOAT machine");
    expect(text).toContain("Settings → Machines → Devices, select Pair a device");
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

  it("draws its top bar with the shared tab header: account left, machine pill title, + right", () => {
    const { host, unmount } = renderBots();
    const header = host.querySelector('[data-testid="workspace-tab-header"]');
    expect(header).not.toBeNull();
    expect(
      header?.querySelector('[data-testid="workspace-tab-header-leading"] button[aria-label="Account"]'),
    ).not.toBeNull();
    expect(
      header?.querySelector('[data-testid="workspace-tab-header-title"] [data-testid="bots-machine-pill"]'),
    ).not.toBeNull();
    expect(
      header?.querySelector(
        '[data-testid="workspace-tab-header-trailing"] button[aria-label="New chat or bot"]',
      ),
    ).not.toBeNull();
    unmount();
  });
});
