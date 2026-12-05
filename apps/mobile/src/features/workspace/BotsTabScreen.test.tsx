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
  homeBotRef: null as { readonly environmentId: string; readonly threadId: string } | null,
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

vi.mock("react-native-svg", () => ({
  default: (props: { testID?: string; width?: number; height?: number; viewBox?: string; children?: ReactNode }) => (
    <svg data-testid={props.testID} width={props.width} height={props.height} viewBox={props.viewBox}>
      {props.children}
    </svg>
  ),
  Path: (props: { d?: string }) => <path d={props.d} />,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="fleet-modal">{props.children}</div> : null,
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Text: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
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
vi.mock("../../state/entities", () => ({
  useThreadShell: (ref: { readonly environmentId: string; readonly threadId: string } | null) =>
    ref === null
      ? null
      : (mocks.threads.find(
          (thread) => thread.environmentId === ref.environmentId && thread.id === ref.threadId,
        ) ?? null),
}));
vi.mock("../goat-bot/useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ botRef: mocks.homeBotRef }),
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

const CODING_THREAD_TITLES = [
  "Nightly .7 + TestFlight",
  "PR host methods",
  "Fleet health",
  "Refactor Pen relay",
  "Build Android APK",
  "Wire mobile tabs live",
  "Confirm SQLite migration",
];

function hasExactText(host: HTMLElement, value: string): boolean {
  return Array.from(host.querySelectorAll("span")).some(
    (node) => node.textContent?.trim() === value,
  );
}

/** The labels of the bot faces and rows, in screen order. */
function botButtonLabels(host: HTMLElement): string[] {
  return Array.from(host.querySelectorAll("button[aria-label]"))
    .map((node) => node.getAttribute("aria-label") ?? "")
    .filter((label) => label.startsWith("Open "));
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
    mocks.homeBotRef = null;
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

  it("never shows Now cards, Bot activity, Needs you rows or coding threads when no member bots exist", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.roster.bots = [
      {
        kind: "main",
        profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" },
      },
    ];
    mocks.threads = CODING_THREAD_TITLES.map((title, index) =>
      makeShell({
        id: "t-code-" + index,
        environmentId: "env-uuid-mac",
        title,
        status: index % 2 === 0 ? "running" : "waiting",
        hasPendingApprovals: index % 2 === 1,
        activityStartedAt: "2026-12-01T14:50:00.000Z",
        latestAnswerExcerpt: index === 0 ? "Shipped the TestFlight build" : undefined,
        updatedAt: "2026-12-01T14:59:0" + index + ".000Z",
      }),
    );
    mocks.inboxItems = [
      {
        id: "dec-code",
        kind: "approval",
        ref: { environmentId: "env-uuid-mac", threadId: "t-code-1" },
        routing: { routedTo: "person", threadTitle: "PR host methods" },
        request: { appName: "Allow git push?" },
      },
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(host.querySelectorAll('[data-testid="bots-now-card"]').length).toBe(0);
    expect(hasExactText(host, "Now")).toBe(false);
    expect(hasExactText(host, "Bot activity")).toBe(false);
    expect(hasExactText(host, "Needs you")).toBe(false);
    for (const title of CODING_THREAD_TITLES) expect(text).not.toContain(title);
    expect(text).not.toContain("Allow git push?");
    expect(text).not.toContain("Shipped the TestFlight build");
    // Only the main bot, with its own quiet status: no session activity, nothing it owns waits.
    expect(botButtonLabels(host)).toEqual(["Open GOAT. Main assistant"]);
    expect(host.querySelector('[data-testid="bots-needs-you-dot"]')).toBeNull();
    expect(mocks.selectDetail).not.toHaveBeenCalled();

    unmount();
  });

  it("keeps bot-kind child threads out of the Bots tab and lists only the bots", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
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
    ];
    mocks.threads = [
      makeShell({ id: "t-bot-1", environmentId: "env-uuid-mac", title: "Ops Bot", status: "idle" }),
      makeShell({
        id: "t-sub-1",
        environmentId: "env-uuid-mac",
        title: "Audit mobile tabs",
        status: "running",
        createdBy: "agent",
        relationshipToParent: "subagent",
      }),
      makeShell({
        id: "t-server-1",
        environmentId: "env-uuid-mac",
        title: "Server sweep",
        status: "waiting",
        hasPendingUserInput: true,
        creationSource: "server",
      }),
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(hasExactText(host, "Bot activity")).toBe(false);
    expect(text).not.toContain("Audit mobile tabs");
    expect(text).not.toContain("Server sweep");
    expect(botButtonLabels(host)).toEqual(["Open GOAT", "Open Ops Bot"]);

    unmount();
  });

  it("marks only the bot that owns a wait with the blue dot and says it to the screen reader", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.roster.bots = [
      {
        kind: "main",
        profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" },
      },
      ...["Ops Bot", "Docs Bot", "Nightly Bot"].map((name, index) => ({
        kind: "member" as const,
        profile: {
          botId: "bot-" + (index + 1),
          name,
          purpose: "Purpose " + (index + 1),
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-" + (index + 1),
        },
      })),
    ];
    mocks.threads = [
      makeShell({ id: "t-goat", environmentId: "env-uuid-mac", title: "GOAT", status: "idle" }),
      // Nightly Bot's own conversation waits on the person.
      makeShell({
        id: "t-bot-3",
        environmentId: "env-uuid-mac",
        title: "Nightly Bot",
        status: "waiting",
        hasPendingUserInput: true,
      }),
      makeShell({
        id: "t-code-1",
        environmentId: "env-uuid-mac",
        title: "Fleet health",
        status: "waiting",
        hasPendingApprovals: true,
      }),
    ];
    mocks.inboxItems = [
      // Asked by work Ops Bot launched: the server names Ops Bot's conversation as its parent.
      {
        id: "dec-ops",
        kind: "decision",
        ref: { environmentId: "env-uuid-mac", threadId: "t-ops-child" },
        routing: {
          routedTo: "person",
          threadTitle: "Rotate build cache",
          parentRef: { environmentId: "env-uuid-mac", threadId: "t-bot-1" },
        },
        decision: { title: "Rotate the build cache?" },
      },
      // Asked by the main bot's own conversation.
      {
        id: "dec-main",
        kind: "decision",
        ref: { environmentId: "env-uuid-mac", threadId: "t-goat" },
        routing: { routedTo: "person" },
        decision: { title: "Pick a release name" },
      },
      // A person's coding thread: no bot owns it.
      {
        id: "dec-code",
        kind: "approval",
        ref: { environmentId: "env-uuid-mac", threadId: "t-code-1" },
        routing: { routedTo: "person", threadTitle: "Fleet health" },
        request: { appName: "Allow git push?" },
      },
      // Docs Bot's work asks Docs Bot first: it does not need the person yet.
      {
        id: "dec-docs",
        kind: "user_input",
        ref: { environmentId: "env-uuid-mac", threadId: "t-docs-child" },
        routing: {
          routedTo: "parent",
          parentRef: { environmentId: "env-uuid-mac", threadId: "t-bot-2" },
        },
        request: { questions: [{ question: "Which changelog?" }] },
      },
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(botButtonLabels(host)).toEqual([
      "Open GOAT, needs you",
      "Open Ops Bot, needs you",
      "Open Docs Bot",
      "Open Nightly Bot. Needs you · Mac Studio",
    ]);
    expect(host.querySelector('[data-testid="bots-needs-you-dot"]')).not.toBeNull();
    const needsYouOf = (name: string) =>
      host
        .querySelector('button[aria-label^="Open ' + name + '"] [data-needs-you]')
        ?.getAttribute("data-needs-you");
    expect(needsYouOf("Ops Bot")).toBe("true");
    expect(needsYouOf("Docs Bot")).toBe("false");
    expect(needsYouOf("Nightly Bot")).toBe("true");
    expect(text).not.toContain("Fleet health");
    expect(text).not.toContain("Allow git push?");
    expect(text).not.toContain("Rotate the build cache?");
    expect(text).not.toContain("Which changelog?");
    expect(hasExactText(host, "Needs you")).toBe(false);

    unmount();
  });

  it("finds the main bot's conversation through the bot home when the server has no bot profiles", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.roster.bots = [{ kind: "main", profile: null }];
    mocks.homeBotRef = { environmentId: "env-uuid-mac", threadId: "t-home" };
    mocks.inboxItems = [
      {
        id: "dec-home",
        kind: "decision",
        ref: { environmentId: "env-uuid-mac", threadId: "t-home" },
        routing: { routedTo: "person" },
        decision: { title: "Pick a release name" },
      },
    ];

    const { host, unmount } = renderBots();

    expect(botButtonLabels(host)).toEqual(["Open GOAT. 1 item needs you"]);
    expect(host.querySelector('[data-testid="bots-needs-you-dot"]')).not.toBeNull();

    unmount();
  });

  it("derives bot status lines from each bot's own conversation and never borrows a coding thread", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.roster.bots = [
      {
        kind: "main",
        profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" },
      },
    ];
    mocks.threads = [
      makeShell({
        id: "t-goat",
        environmentId: "env-uuid-mac",
        title: "GOAT",
        status: "running",
        activityStartedAt: "2026-12-01T14:55:00.000Z",
        updatedAt: "2026-12-01T14:40:00.000Z",
      }),
      // Newer than the bot's conversation, with an answer excerpt: never the main bot's subtitle.
      makeShell({
        id: "t-live-1",
        environmentId: "env-uuid-mac",
        title: "Wire mobile tabs live",
        status: "idle",
        latestAnswerExcerpt: "Done wiring tabs",
        updatedAt: "2026-12-01T14:59:00.000Z",
      }),
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(text).toContain("Working 5m · Mac Studio");
    expect(text).not.toContain("Wire mobile tabs live");
    expect(text).not.toContain("Done wiring tabs");
    expect(text).not.toContain("env-uuid-mac");

    unmount();
  });

  it("shows member bots past the pinned three with live subtitles from their conversations", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.roster.bots = [
      { kind: "main", profile: { name: "GOAT" } },
      ...["Ops Bot", "Docs Bot", "Nightly Bot", "Release Bot"].map((name, index) => ({
        kind: "member" as const,
        profile: {
          botId: "bot-" + (index + 1),
          name,
          purpose: index === 3 ? "" : "Purpose " + (index + 1),
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-" + (index + 1),
        },
      })),
    ];
    mocks.threads = [
      makeShell({
        id: "t-bot-3",
        environmentId: "env-uuid-mac",
        title: "Nightly smoke suite",
        status: "running",
        activityStartedAt: "2026-12-01T14:52:00.000Z",
      }),
    ];

    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(hasExactText(host, "Bots")).toBe(true);
    expect(text).toContain("Working 8m · Mac Studio");
    expect(text).toContain("Member bot");
    const row = host.querySelector(
      'button[aria-label^="Open Nightly Bot"]',
    ) as HTMLButtonElement | null;
    expect(row).not.toBeNull();
    act(() => {
      row?.click();
    });
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "GoatBot",
      params: { botId: "bot-3" },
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

  it("supports explicit Pin/Unpin up to the bounded 6-bot 2-row grid, Show more on unpinned bots, and status pills (A3 + D3)", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.roster.bots = [
      { kind: "main", profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" } },
      ...Array.from({ length: 10 }, (_, index) => ({
        kind: "member" as const,
        profile: {
          botId: "bot-" + (index + 1),
          name: `Member ${index + 1}`,
          purpose: `Role ${index + 1}`,
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-" + (index + 1),
        },
      })),
    ];
    mocks.threads = [
      makeShell({
        id: "t-bot-3",
        environmentId: "env-uuid-mac",
        title: "Member 3",
        status: "waiting",
        hasPendingUserInput: true,
      }),
      makeShell({
        id: "t-bot-4",
        environmentId: "env-uuid-mac",
        title: "Member 4",
        status: "running",
        activityStartedAt: "2026-12-01T14:54:00.000Z",
      }),
    ];

    const { host, unmount } = renderBots();

    // Default pinned grid has 3 bots (main + first 2 members); remaining 8 unpinned bots collapse to 6 + Show more.
    const pinnedGrid = () => host.querySelector('[data-testid="bots-pinned-grid"]');
    const pinnedOpenCount = () =>
      pinnedGrid()?.querySelectorAll('button[aria-label^="Open "]').length ?? 0;
    expect(pinnedOpenCount()).toBe(3);
    expect(host.querySelector('[data-testid="bot-row-status-needs-you"]')?.textContent).toContain(
      "Needs you · Mac Studio",
    );
    expect(host.querySelector('[data-testid="bot-row-status-working"]')?.textContent).toContain(
      "Working 6m · Mac Studio",
    );
    expect(host.querySelector('[data-testid="bots-show-more"]')?.textContent).toContain(
      "Show more (2)",
    );

    // Pin 3 more member bots to hit the bounded 6-bot (2x3) cap.
    for (const name of ["Member 3", "Member 4", "Member 5"]) {
      const pinBtn = host.querySelector(`button[aria-label="Pin ${name}"]`) as HTMLButtonElement | null;
      expect(pinBtn).not.toBeNull();
      act(() => pinBtn?.click());
    }
    expect(pinnedOpenCount()).toBe(6);
    // Further Pin buttons are disabled at the 6-bot cap.
    const cappedPin = host.querySelector('button[aria-label="Pin Member 6"]') as HTMLButtonElement | null;
    expect(cappedPin?.disabled).toBe(true);

    // Unpinning a pinned member frees a slot and returns it to the Bots list.
    const unpinBtn = host.querySelector('button[aria-label="Unpin Member 3"]') as HTMLButtonElement | null;
    expect(unpinBtn).not.toBeNull();
    act(() => unpinBtn?.click());
    expect(pinnedOpenCount()).toBe(5);
    expect(host.querySelector('button[aria-label="Pin Member 3"]')).not.toBeNull();

    // MachinePill carries the monochrome SVG glyph alongside its status dot.
    expect(host.querySelector('[data-testid="machine-pill-icon"]')).not.toBeNull();

    unmount();
  });

  it("prunes stale pinned bot IDs when roster changes so pinning another bot still succeeds", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    const makeMembers = (ids: number[]) =>
      ids.map((n) => ({
        kind: "member" as const,
        profile: {
          botId: "bot-" + n,
          name: `Member ${n}`,
          purpose: `Role ${n}`,
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-" + n,
        },
      }));
    mocks.roster.bots = [
      { kind: "main", profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" } },
      ...makeMembers([1, 2, 3, 4, 5, 6]),
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    const draw = () =>
      act(() => {
        root.render(<BotsTabScreen onOpenAccountMenu={() => {}} onNewTask={() => {}} />);
      });
    draw();

    // Fill the 6-bot pinned cap (main + Member 1..5).
    for (const name of ["Member 3", "Member 4", "Member 5"]) {
      const btn = host.querySelector(`button[aria-label="Pin ${name}"]`) as HTMLButtonElement | null;
      act(() => btn?.click());
    }
    const pinnedCount = () =>
      host.querySelector('[data-testid="bots-pinned-grid"]')?.querySelectorAll('button[aria-label^="Open "]')
        .length ?? 0;
    expect(pinnedCount()).toBe(6);

    // Remove Member 5 from roster (leaving 5 pinned) and pin Member 6: stale bot-5 must be pruned.
    mocks.roster.bots = [
      { kind: "main", profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" } },
      ...makeMembers([1, 2, 3, 4, 6]),
    ];
    draw();
    expect(pinnedCount()).toBe(5);
    const pin6 = host.querySelector('button[aria-label="Pin Member 6"]') as HTMLButtonElement | null;
    expect(pin6?.disabled).toBe(false);
    act(() => pin6?.click());
    expect(pinnedCount()).toBe(6);

    act(() => root.unmount());
  });
});
