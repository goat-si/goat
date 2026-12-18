// @vitest-environment jsdom
import { act, createContext, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { SHAPES } from "@goat2/bot-face/shapes";

const mocks = vi.hoisted(() => ({
  destination: "env-uuid-mac",
  otherCreate: vi.fn(),
  navigate: vi.fn(),
  openSettings: vi.fn(),
  selectTab: vi.fn(),
  selectDetail: vi.fn(),
  preloadPolicy: vi.fn(),
  alert: vi.fn(),
  uuidCount: 0,
  colorEditable: false,
  readable: true,
  appState: "active",
  focused: true,
  navState: { index: 0, routes: [{ key: "workspace" }] } as {
    index: number;
    routes: Array<{ key: string; params?: object }>;
  },
  manage: {
    canCreate: true,
    connected: true,
    offlineReason: "GOAT's computer isn't connected.",
    create: vi.fn(),
  },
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
    state: { isLoadingConnections: false as boolean, hasConnectingEnvironment: false as boolean },
    environments: [] as Array<{
      readonly environmentId: string;
      readonly environmentLabel: string;
      readonly connectionState: string;
    }>,
  },
  roster: {
    waitingForRoster: false,
    rosterPending: false,
    displayOnlyRefresh: false,
    refusedBy: null as string | null,
    rosterSession: {},
    isRosterCurrent: (): boolean => true,
    homeBotRef: null as { readonly environmentId: string; readonly threadId: string } | null,
    environmentId: "env-uuid-mac" as string | null,
    computerLabel: "Mac Studio" as string | null,
    supportsMembers: true,
    membersUnknown: false,
    groups: { main: null },
    listedBots: [] as Array<{ readonly name: string }>,
    connected: true,
    canRetryBots: true,
    loadingBots: false,
    connecting: false,
    machinesConnecting: false,
    error: null as string | null,
    retryBots: vi.fn(),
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
            readonly purpose?: string;
            readonly environmentId?: string;
            readonly sessionThreadId?: string;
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
  /** The native roster is linked in this "binary"; its theme colours resolve. */
  nativeLinked: false,
  nativeTheme: true,
  nativeViews: [] as Array<Record<string, unknown>>,
}));

vi.mock("@goat2/client/fleet-interest", () => ({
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
  Defs: ({ children }: { children?: ReactNode }) => <defs>{children}</defs>,
  RadialGradient: ({ children, id }: { children?: ReactNode; id?: string }) => (
    <radialGradient id={id}>{children}</radialGradient>
  ),
  Stop: () => <stop />,
  Ellipse: () => <ellipse />,
  Path: (props: { d?: string }) => <path d={props.d} />,
}));
vi.mock("uniwind", () => ({
  useResolveClassNames: () =>
    mocks.nativeLinked && mocks.nativeTheme
      ? { backgroundColor: "#ffffff", color: "#0d0d0d", borderColor: "#ececec" }
      : {},
  withUniwind: <T,>(component: T) => component,
}));
vi.mock("../../../modules/goat-bot-roster/index.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../modules/goat-bot-roster/index.ts")>()),
  goatBotRosterLinked: () => mocks.nativeLinked,
  GoatBotRosterView: (props: Record<string, unknown>) => {
    mocks.nativeViews.push(props);
    return <div data-testid="native-roster" />;
  },
}));
vi.mock("./BotsTabScreen.rosterStatus", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./BotsTabScreen.rosterStatus")>()),
  // The real hook reads every shell from the atom registry; this harness's registry is a stub, so read the
  // same threads the React Native rows read through useBotRowShell.
  useRosterShells: (refs: ReadonlyArray<{ readonly environmentId: string; readonly threadId: string } | null>) =>
    refs.map((ref) =>
      ref === null
        ? null
        : (mocks.threads.find((thread) => thread.environmentId === ref.environmentId && thread.id === ref.threadId) ??
          null),
    ),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  useWindowDimensions: () => ({ width: 390 }),
  StyleSheet: { absoluteFill: {} },
  Easing: { linear: (value: number) => value },
  useAnimatedValue: () => ({ setValue: () => {}, interpolate: () => 0 }),
  Animated: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
  Image: ({ source, style }: { source: { uri: string }; style: { borderRadius: number } }) =>
    <img alt="" src={source.uri} data-radius={style.borderRadius} />,
  Alert: { alert: (...args: unknown[]) => mocks.alert(...args) },
  AppState: {
    get currentState() {
      return mocks.appState;
    },
  },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="fleet-modal">{props.children}</div> : null,
  TextInput: (props: {
    accessibilityLabel?: string;
    value?: string;
    onChangeText?: (value: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      value={props.value ?? ""}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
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
  useIsFocused: () => mocks.focused,
  useNavigation: () => ({
    navigate: mocks.navigate,
    getParent: () => undefined,
    getState: () => mocks.navState,
  }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("@effect/atom-react", () => {
  let cachedInboxItems = mocks.inboxItems;
  let cachedInboxState = { items: mocks.inboxItems };
  let cachedSummaryCount = mocks.inboxItems.length;
  let cachedSummary = { count: mocks.inboxItems.length, refs: [] as const };
  const EMPTY_MOCK_ARRAY: readonly unknown[] = [];
  const resolveMockAtom = (atom: symbol) => {
    if (atom === mocks.inboxAtom) {
      if (cachedInboxItems !== mocks.inboxItems) {
        cachedInboxItems = mocks.inboxItems;
        cachedInboxState = { items: mocks.inboxItems };
      }
      return cachedInboxState;
    }
    if (atom === mocks.inboxSummaryAtom) {
      if (cachedSummaryCount !== mocks.inboxItems.length) {
        cachedSummaryCount = mocks.inboxItems.length;
        cachedSummary = { count: mocks.inboxItems.length, refs: [] };
      }
      return cachedSummary;
    }
    if (atom === mocks.threadsAtom || atom === mocks.allThreadShellsAtom) return mocks.threads;
    return EMPTY_MOCK_ARRAY;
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
  useBotRowShell: (ref: { readonly environmentId: string; readonly threadId: string } | null) =>
    ref === null
      ? null
      : (mocks.threads.find(
          (thread) => thread.environmentId === ref.environmentId && thread.id === ref.threadId,
        ) ?? null),
}));
vi.mock("../goat-bot/useMobileGoatBotHomeMode", async () => ({
  mainBotChat: (await import("../goat-bot/mobilePoolOwner")).mainBotChat,
  useMobileGoatBotHomeMode: () => ({ botRef: mocks.roster.homeBotRef }),
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain, reduceMotion: () => chain };
  return {
    default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
    FadeIn: chain, ReduceMotion: { System: "system" },
  };
});
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: ({ options }: { options: { headerTitle: () => ReactNode } }) =>
    <header>{options.headerTitle()}</header>,
}));
vi.mock("../../connection/penHttpTunnel", () => ({ PEN_HTTP_HOST: "pen.invalid" }));
vi.mock("../../lib/environmentMediaUri", () => ({
  useEnvironmentMediaUri: (id: string, uri: string) => ({
    uri: id ? uri.replace("http://pen.invalid", "file:///cache/" + id) : null,
  }),
}));
vi.mock("../goat-bot/useMobileBotRoster", () => ({
  useMobileBotRoster: () => mocks.roster,
}));
vi.mock("../../state/execution-machine/useExecutionMachine", () => ({
  useExecutionMachine: () => ({
    primary: "env-uuid-mac",
    environmentId: mocks.destination,
    resolution:
      mocks.destination === "env-uuid-mac" ? { kind: "local" } : { kind: "remote", name: "Lab" },
    machines: [
      {
        environmentId: "env-uuid-mac",
        nodeId: "env-uuid-mac",
        name: "Mac Studio",
        available: true,
      },
    ],
  }),
}));
vi.mock("../goat-bot/useMobileBotManage", () => ({
  useMobileBotManage: (id: string) =>
    id === "lab" ? { ...mocks.manage, create: mocks.otherCreate } : mocks.manage,
}));
vi.mock("../goat-bot/useMobileGoatBotMemberModel", () => ({
  useMobileGoatBotColorEditable: () => mocks.colorEditable,
}));
vi.mock("../goat-bot/useMobileBotAvatarActions", () => ({
  useMobileBotAvatarActions: () => undefined,
}));
vi.mock("./deferredBotHomeParts", async () => import("./BotsTabNewBotSheet"));
// Metro loads the native roster on first use with require(); here it is the same module, loaded up front.
vi.mock("../goat-bot/MobileBotRosterNative", async () => import("../goat-bot/MobileBotRosterNativeView"));
vi.mock("../goat-bot/MobileNewBotModel", () => ({
  MobileNewBotModel: ({ environmentId }: { environmentId: string }) => (
    <span data-testid="new-bot-model" data-host={environmentId} />
  ),
}));
vi.mock("../goat-bot/useKeptPerComputer", () => ({
  isComputerReadable: () => mocks.readable,
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "req-" + ++mocks.uuidCount }));
vi.mock("../goat-bot/useMobileGoatBotFace", () => ({
  useMobileGoatBotFace: () => ({ state: "idle" }),
  useMobileGoatBotFaceMotion: () => null,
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
  useSelectWorkspaceDetail: (...args: unknown[]) => {
    mocks.preloadPolicy(...args);
    return mocks.selectDetail;
  },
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

const { GoatBotHeaderFace } = await import("../goat-bot/GoatBotFace");
const { botProfileChanges } = await import("@goat2/client-runtime/state/channels");
const { BotsTabScreen } = await import("./BotsTabScreen");
const { resetFleetUiState, selectFleetMachine } = await import("../fleet/fleetModel");
const { remoteMachineKey } = await import("../fleet/threadMachine");
const { EnvironmentId } = await import("@goat2/contracts");
const { forgetMobileBotPinnedRead, MOBILE_BOT_PINNED_KEY } = await import("../goat-bot/mobileBotPinned");
const { defaultHotShellKvStore } = await import("../../persistence/hot-shell-store");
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
    root.render(<BotsTabScreen onOpenAccountMenu={() => {}} />);
  });
  return {
    host,
    redraw: () => act(() => root.render(<BotsTabScreen onOpenAccountMenu={() => {}} />)),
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
    defaultHotShellKvStore.deleteKeySync(MOBILE_BOT_PINNED_KEY);
    forgetMobileBotPinnedRead();
    mocks.destination = "env-uuid-mac";
    mocks.otherCreate.mockReset();
    mocks.fleetSnapshots = [];
    mocks.navigate.mockReset();
    mocks.openSettings.mockReset();
    mocks.selectTab.mockReset();
    mocks.selectDetail.mockReset();
    mocks.alert.mockReset();
    mocks.uuidCount = 0;
    mocks.colorEditable = false;
    mocks.readable = true;
    mocks.focused = true;
    mocks.appState = "active";
    mocks.navState = { index: 0, routes: [{ key: "workspace" }] };
    mocks.manage.canCreate = true;
    mocks.manage.connected = true;
    mocks.manage.create = vi.fn();
    mocks.roster.environmentId = "env-uuid-mac";
    mocks.roster.computerLabel = "Mac Studio";
    mocks.roster.supportsMembers = true;
    mocks.roster.membersUnknown = false;
    mocks.roster.waitingForRoster = false;
    mocks.roster.rosterPending = false;
    mocks.roster.displayOnlyRefresh = false;
    mocks.roster.refusedBy = null;
    mocks.roster.rosterSession = {};
    mocks.roster.isRosterCurrent = () => true;
    mocks.roster.listedBots = [];
    mocks.roster.retryBots = vi.fn();
    mocks.roster.connected = true;
    mocks.roster.error = null;
    mocks.roster.canRetryBots = true;
    mocks.roster.loadingBots = false;
    mocks.roster.connecting = false;
    mocks.roster.machinesConnecting = false;
    mocks.workspace.state.hasConnectingEnvironment = false;
    mocks.workspace.environments = [];
    mocks.roster.bots = [{ kind: "main", profile: null }];
    mocks.inboxItems = [];
    mocks.threads = [];
    mocks.roster.homeBotRef = null;
    mocks.nativeLinked = false;
    mocks.nativeTheme = true;
    mocks.nativeViews = [];
  });

  it("updates a mounted member row, pinned tile and chat title across photo edits and removal", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    const environmentId = EnvironmentId.make("env-uuid-mac");
    const base = { botId: "review", role: "member" as const, name: "Before", purpose: "Read",
      environmentId, sessionThreadId: "review-chat", avatar: "bean", avatarImageUrl: null as string | null };
    const draw = async (profile: Omit<typeof base, "avatar"> & { avatar: string | null }, pinned: boolean) => {
      const others = ["first", "second"].map((botId) => ({
        kind: "member" as const, profile: { botId, name: botId },
      }));
      const member = { kind: "member" as const, profile };
      mocks.roster.bots = [{ kind: "main", profile: null }, ...(pinned ? [member, ...others] : [...others, member])];
      await act(async () => root.render(<>
        <BotsTabScreen onOpenAccountMenu={() => {}} />
        <GoatBotHeaderFace activity={null} title={profile.name} emoji={profile.avatar}
          avatarImageUrl={profile.avatarImageUrl} avatarEnvironmentId={environmentId}
          avatarSessionThreadId={profile.sessionThreadId} />
      </>));
    };
    const edit = (name: string, avatarImageUrl: string | null) => {
      const draft = { name, avatar: "bean", purpose: name + " builds", avatarImageUrl };
      return { ...base, ...botProfileChanges("edit", base, draft) };
    };
    const path = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
    const replacement = path.replace("0123", "abcd");
    const row = () => host.querySelector('button[aria-label^="Open Review"]');
    try {
      await draw(base, false);
      expect(host.querySelector("img")).toBeNull();
      await draw(edit("Review", path), false);
      await act(async () => { await import("../goat-bot/MobileBotAvatarImageBridge"); });
      expect(row()?.textContent).toContain("Review builds");
      expect(host.querySelector("header")?.textContent).toBe("Review");
      expect(host.querySelector("header img")?.getAttribute("src")).toBe("file:///cache/env-uuid-mac" + path);
      expect(row()?.querySelector("img")?.getAttribute("src")).toBe("file:///cache/env-uuid-mac" + path);
      await draw(edit("Review", replacement), true);
      expect(row()?.querySelector("img")?.getAttribute("src")).toBe("file:///cache/env-uuid-mac" + replacement);
      expect(host.querySelector("header img")?.getAttribute("src")).toBe("file:///cache/env-uuid-mac" + replacement);
      await draw({ ...edit("Review", replacement), sessionThreadId: "goat2-remote:studio%3A1:chat" }, true);
      for (const img of [row()?.querySelector("img"), host.querySelector("header img")]) {
        expect(img?.getAttribute("src")).toBe("file:///cache/env-uuid-mac" + replacement + "?machine=studio%3A1");
      }
      await draw(edit("Review", null), true);
      expect(host.querySelector("img")).toBeNull();
      expect([...row()!.querySelectorAll("path")].some((node) => node.getAttribute("d") === SHAPES.bean.body)).toBe(true);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it.each([false, true])("offers Home recovery with 8/10 online after a tab return (connected %s)", (connected) => {
    mocks.workspace.environments = Array.from({ length: 10 }, (_, i) => ({
      environmentId: i === 0 ? "env-uuid-mac" : "peer-" + i,
      environmentLabel: i === 0 ? "Mac Studio" : "Peer " + i,
      connectionState: (connected ? i < 8 : i > 1) ? "connected" : "disconnected",
    }));
    mocks.roster.connected = connected;
    mocks.roster.error = connected ? "Connection reset" : null;
    mocks.roster.bots.push({ kind: "member", profile: { botId: "one", name: "Scout" } });
    renderBots().unmount();
    const screen = renderBots();
    try {
      expect(screen.host.querySelector('[data-testid="bots-machine-pill"]')?.textContent).toContain("8/10");
      expect(screen.host.textContent).toContain("Scout");
      const strip = screen.host.querySelector('[data-testid="bots-connection-status-strip"]');
      expect(strip?.textContent).toContain(connected ? "Connection reset" : "Mac Studio");
      act(() => strip?.querySelector("button")?.click());
      if (connected) expect(mocks.roster.retryBots).toHaveBeenCalledOnce();
      else expect(mocks.openSettings).toHaveBeenCalledOnce();
    } finally {
      screen.unmount();
    }
  });

  it("keeps retained Pool bots visible with a compact retry after a failed refresh", () => {
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connected" }];
    mocks.roster.displayOnlyRefresh = true;
    mocks.roster.error = "Bots did not answer in time.";
    mocks.roster.bots.push({ kind: "member", profile: { botId: "one", name: "Scout" } });
    const screen = renderBots();
    try {
      expect(screen.host.textContent).toContain("Scout");
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
      expect(screen.host.querySelector('[data-testid="bots-connection-status-strip"]')).toBeNull();
      const notice = screen.host.querySelector('[data-testid="bots-roster-notice"]');
      expect(notice?.textContent).toContain("Bots did not answer in time.");
      act(() => notice?.querySelector("button")?.click());
      expect(mocks.roster.retryBots).toHaveBeenCalledOnce();
    } finally { screen.unmount(); }
  });

  it("shows an honest error for a failed roster with no known bots", () => {
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connected" }];
    mocks.roster.bots = [];
    mocks.roster.error = "Bots did not answer in time.";
    const screen = renderBots();
    try {
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
      expect(screen.host.textContent).toContain("Bots did not answer in time.");
      expect(screen.host.textContent).not.toContain("Could not deliver the channel message.");
    } finally { screen.unmount(); }
  });

  it("ends the empty roster skeleton when owner discovery never settles", async () => {
    vi.useFakeTimers();
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connected" }];
    mocks.roster.waitingForRoster = true;
    mocks.roster.rosterPending = true;
    mocks.roster.bots = [];
    const screen = renderBots();
    try {
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).not.toBeNull();
      await act(async () => vi.advanceTimersByTimeAsync(3_000));
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
      expect(screen.host.textContent).toContain("Bots did not answer in time.");
    } finally { screen.unmount(); vi.useRealTimers(); }
  });

  // Owner report: a slow first load on the phone showed a failure while it was still loading.
  it.each(["read", "Home connection", "unchosen Home", "entry machine outside the view"] as const)("keeps the skeleton calm while the roster %s is in progress, then bounds it", async (busy) => {
    vi.useFakeTimers();
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac",
      connectionState: busy === "read" ? "connected" : "connecting" }];
    mocks.roster.waitingForRoster = true;
    mocks.roster.rosterPending = true;
    mocks.roster.bots = [];
    if (busy === "read") mocks.roster.loadingBots = true;
    else {
      // A supervisor that keeps reconnecting the selected Home, or several machines still
      // connecting before one is chosen as Home (no selected entry, so no Home connecting flag).
      mocks.roster.connected = false;
      mocks.roster.canRetryBots = false;
      if (busy === "Home connection") mocks.roster.connecting = true;
      else if (busy === "unchosen Home") { mocks.roster.environmentId = null; mocks.workspace.state.hasConnectingEnvironment = true; }
      else {
        // A cold launch dials only the stored entry machine, which the workspace scope may not show.
        mocks.roster.environmentId = null;
        mocks.roster.machinesConnecting = true;
      }
    }
    const screen = renderBots();
    const calm = () => {
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).not.toBeNull();
      expect(screen.host.querySelector('[data-testid="bots-connection-status-strip"]')).toBeNull();
      expect(screen.host.textContent).not.toContain("Bots did not answer in time.");
      expect(screen.host.querySelector('button[aria-label="Try again"]')).toBeNull();
    };
    try {
      calm();
      await act(async () => vi.advanceTimersByTimeAsync(3_000));
      calm();
      await act(async () => vi.advanceTimersByTimeAsync(12_000));
      calm();
      if (busy !== "read") {
        // A connection that never completes still ends the empty screen after one full attempt.
        await act(async () => vi.advanceTimersByTimeAsync(29_999));
        calm();
        await act(async () => vi.advanceTimersByTimeAsync(1));
        expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
        expect(screen.host.textContent).toContain("Bots did not answer in time.");
        return;
      }
      // The read ended without bots or an error of its own: the screen is still bounded.
      mocks.roster.loadingBots = false;
      screen.redraw();
      await act(async () => vi.advanceTimersByTimeAsync(3_000));
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
      expect(screen.host.textContent).toContain("Bots did not answer in time.");
      expect(screen.host.querySelector('button[aria-label="Try again"]')).not.toBeNull();
    } finally { screen.unmount(); vi.useRealTimers(); }
  });

  it("ends the empty screen one connection attempt after it began waiting, however often connecting flaps", async () => {
    vi.useFakeTimers();
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connecting" }];
    mocks.roster.waitingForRoster = true;
    mocks.roster.rosterPending = true;
    mocks.roster.bots = [];
    mocks.roster.canRetryBots = false;
    const screen = renderBots();
    const failed = () => screen.host.textContent?.includes("Bots did not answer in time.") === true;
    try {
      // Ten seconds connecting, two connected with no owner or read yet, again and again.
      for (let cycle = 0; cycle < 3; cycle++) {
        mocks.roster.connecting = true;
        mocks.roster.connected = false;
        screen.redraw();
        await act(async () => vi.advanceTimersByTimeAsync(10_000));
        mocks.roster.connecting = false;
        mocks.roster.connected = true;
        screen.redraw();
        await act(async () => vi.advanceTimersByTimeAsync(2_000));
        expect(failed()).toBe(false);
      }
      mocks.roster.connecting = true;
      mocks.roster.connected = false;
      screen.redraw();
      await act(async () => vi.advanceTimersByTimeAsync(8_999));
      expect(failed()).toBe(false);
      await act(async () => vi.advanceTimersByTimeAsync(1));
      expect(failed()).toBe(true);
    } finally { screen.unmount(); vi.useRealTimers(); }
  });

  it("keeps kept bots with a quiet syncing line and no Try again while the roster retries by itself", async () => {
    vi.useFakeTimers();
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connected" }];
    mocks.roster.displayOnlyRefresh = true;
    mocks.roster.loadingBots = true;
    mocks.roster.bots.push({ kind: "member", profile: { botId: "one", name: "Scout" } });
    const screen = renderBots();
    try {
      await act(async () => vi.advanceTimersByTimeAsync(200));
      expect(screen.host.textContent).toContain("Scout");
      const notice = screen.host.querySelector('[data-testid="bots-roster-notice"]');
      expect(notice?.textContent).toContain("Syncing your bots and recent activity.");
      expect(screen.host.querySelector('button[aria-label="Try again"]')).toBeNull();
    } finally { screen.unmount(); vi.useRealTimers(); }
  });

  it("explains the pending roster when eight peers are online but Bot Home has no owner", () => {
    mocks.workspace.environments = Array.from({ length: 10 }, (_, i) => ({
      environmentId: "peer-" + i,
      environmentLabel: "Peer " + i,
      connectionState: i < 8 ? "connected" : "disconnected",
    }));
    mocks.roster.waitingForRoster = true;
    mocks.roster.environmentId = null;
    mocks.roster.connected = false;
    const screen = renderBots();
    try {
      expect(screen.host.querySelector('[data-testid="bots-machine-pill"]')?.textContent).toContain("8/10");
      expect(screen.host.textContent).toContain("Syncing your bots and recent activity.");
      expect(screen.host.textContent).not.toContain("offline");
      const manage = screen.host.querySelector<HTMLButtonElement>('button[aria-label="Manage machines"]');
      expect(manage).not.toBeNull();
      act(() => manage?.click());
      expect(mocks.openSettings).toHaveBeenCalledOnce();
      expect(mocks.roster.retryBots).not.toHaveBeenCalled();
    } finally {
      screen.unmount();
    }
  });

  it("explains lost Home access even while another machine is online", () => {
    mocks.workspace.environments = [{ environmentId: "peer", environmentLabel: "Peer", connectionState: "connected" }];
    mocks.roster.environmentId = null;
    mocks.roster.connected = false;
    mocks.roster.refusedBy = "Home";
    mocks.roster.bots = [];
    const screen = renderBots();
    try {
      expect(screen.host.textContent).toContain("GOAT on Home did not accept this device");
      expect(screen.host.textContent).not.toContain("Try again");
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
    } finally {
      screen.unmount();
    }
  });

  it("explains a refusal without offering a retry", () => {
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connected" }];
    mocks.roster.error = "Not permitted";
    mocks.roster.canRetryBots = false;
    const screen = renderBots();
    try {
      expect(screen.host.textContent).toContain("Not permitted");
      expect(screen.host.textContent).not.toContain("Try again");
    } finally {
      screen.unmount();
    }
  });

  it("keeps a failed projected member tap on Home with the error and retry", () => {
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connected" }];
    mocks.roster.error = "Connection reset";
    mocks.roster.bots.push({ kind: "member", profile: { botId: "one", name: "Scout" } });
    const screen = renderBots();
    try {
      const row = screen.host.querySelector<HTMLButtonElement>('button[aria-label^="Open Scout"]');
      act(() => row?.click());
      expect(mocks.selectDetail).not.toHaveBeenCalled();
      expect(mocks.alert).toHaveBeenCalledWith("Scout", "Connection reset");
      expect(screen.host.textContent).toContain("Try again");
    } finally {
      screen.unmount();
    }
  });

  it("reports Home sync before capabilities arrive without claiming the network is offline", () => {
    mocks.workspace.environments = [{ environmentId: "env-uuid-mac", environmentLabel: "Mac", connectionState: "connected" }];
    mocks.roster.membersUnknown = true;
    const screen = renderBots();
    try {
      expect(screen.host.textContent).toContain("Syncing your bots and recent activity.");
      expect(screen.host.textContent).not.toContain("offline");
    } finally {
      screen.unmount();
    }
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
      host.querySelector('button[aria-label^="Open ' + name + '"] [data-testid="bots-needs-you-dot"]');
    expect(needsYouOf("Ops Bot")).not.toBeNull();
    expect(needsYouOf("Docs Bot")).toBeNull();
    expect(needsYouOf("Nightly Bot")).not.toBeNull();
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
    mocks.roster.homeBotRef = { environmentId: "env-uuid-mac", threadId: "t-home" };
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

  it("waits for the connection catalog before offering first-time pairing", () => {
    mocks.workspace.state.isLoadingConnections = true;
    const screen = renderBots();
    try {
      expect(screen.host.textContent).not.toContain("Pair your GOAT machine");
      expect(mocks.preloadPolicy).toHaveBeenLastCalledWith("GoatBot", true);
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).not.toBeNull();
      mocks.workspace.state.isLoadingConnections = false;
      screen.redraw();
      expect(screen.host.textContent).toContain("Pair your GOAT machine");
      expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
    } finally {
      mocks.workspace.state.isLoadingConnections = false;
      screen.unmount();
    }
  });

  it("keeps the Pen 2 QR pairing card when no machines are paired", () => {
    mocks.workspace.environments = [];
    const { host, unmount } = renderBots();
    const text = host.textContent ?? "";

    expect(text).toContain("Pair your GOAT machine");
    expect(text).toContain("Settings › Machines › Devices that can connect › Pair a device");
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
        '[data-testid="workspace-tab-header-trailing"] button[aria-label="New bot"]',
      ),
    ).not.toBeNull();
    unmount();
  });

  it("opens the New Bot sheet from +, creates the bot through manage.create and opens its chat", async () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.manage.create = vi.fn(async () => ({ botId: "bot-new", name: "Ops Bot" }));
    const { host, unmount } = renderBots();
    expect(host.querySelector('button[aria-label="Create"]')).toBeNull();

    act(() => {
      (host.querySelector('button[aria-label="New bot"]') as HTMLButtonElement).click();
    });
    // The create sheet, never a new coding thread.
    expect(host.querySelector('button[aria-label="Create"]')).not.toBeNull();
    expect(hasExactText(host, "New bot")).toBe(true);
    expect(mocks.navigate).not.toHaveBeenCalled();
    expect(mocks.selectDetail).not.toHaveBeenCalled();
    // The model picker sits under More, as in the roster's sheets.
    act(() => {
      (host.querySelector('button[aria-label="More"]') as HTMLButtonElement).click();
    });
    expect(host.querySelector('[data-testid="new-bot-model"]')).not.toBeNull();

    const name = host.querySelector('input[aria-label="Name"]') as HTMLInputElement;
    expect(name.value).not.toBe("");
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(name, "Ops Bot");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      (host.querySelector('button[aria-label="Create"]') as HTMLButtonElement).click();
    });

    expect(mocks.manage.create).toHaveBeenCalledTimes(1);
    expect(mocks.manage.create).toHaveBeenCalledWith(
      { name: "Ops Bot", avatar: expect.any(String), purpose: "" },
      null,
      "req-2",
    );
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "GoatBot",
      params: { botId: "bot-new" },
    });
    expect(host.querySelector('button[aria-label="Create"]')).toBeNull();
    expect(mocks.navigate).not.toHaveBeenCalled();
    unmount();
  });

  it("uses the paired default for the model, the create socket and the new conversation", async () => {
    mocks.workspace.environments = [
      {
        environmentId: "env-uuid-mac",
        environmentLabel: "Mac Studio",
        connectionState: "connected",
      },
    ];
    mocks.destination = "lab";
    mocks.otherCreate.mockResolvedValue({
      botId: "bot-lab",
      environmentId: "lab",
      sessionThreadId: "lab-thread",
    });
    const { host, unmount } = renderBots();
    act(() => host.querySelector<HTMLButtonElement>('button[aria-label="New bot"]')!.click());
    act(() => host.querySelector<HTMLButtonElement>('button[aria-label="More"]')!.click());
    expect(host.querySelector('[data-testid="new-bot-model"]')?.getAttribute("data-host")).toBe(
      "lab",
    );
    await act(async () =>
      host.querySelector<HTMLButtonElement>('button[aria-label="Create"]')!.click(),
    );
    expect(mocks.otherCreate).toHaveBeenCalledTimes(1);
    expect(mocks.manage.create).not.toHaveBeenCalled();
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "Thread",
      params: { environmentId: "lab", threadId: "lab-thread" },
    });
    unmount();
  });

  it("requires an explicit paired choice for a fleet-only bot default", async () => {
    mocks.workspace.environments = [
      {
        environmentId: "env-uuid-mac",
        environmentLabel: "Mac Studio",
        connectionState: "connected",
      },
    ];
    mocks.destination = "goat2-fleet-remote:env-uuid-mac:lab";
    mocks.manage.create.mockResolvedValue({ botId: "bot-here" });
    const { host, unmount } = renderBots();
    act(() => host.querySelector<HTMLButtonElement>('button[aria-label="New bot"]')!.click());
    expect(host.textContent).toContain("Bots on Lab are created from a computer");
    const create = () => host.querySelector<HTMLButtonElement>('button[aria-label="Create"]')!;
    expect(create().disabled).toBe(true);
    act(() =>
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === "Use this machine")!
        .click(),
    );
    await act(async () => create().click());
    expect(mocks.manage.create).toHaveBeenCalledTimes(1);
    unmount();
  });

  it("creates with one tap using a preset, colour and inherited model", async () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.colorEditable = true;
    mocks.manage.create = vi.fn(async () => ({ botId: "bot-new", name: "Scout" }));
    const { host, unmount } = renderBots();
    act(() => (host.querySelector('button[aria-label="New bot"]') as HTMLButtonElement).click());
    await act(async () => (host.querySelector('button[aria-label="Create"]') as HTMLButtonElement).click());
    const [changes, model] = mocks.manage.create.mock.calls[0]!;
    expect(Object.hasOwn(SHAPES, changes.avatar)).toBe(true);
    expect(changes.color).toMatch(/^#[0-9a-f]{6}$/i);
    expect(model).toBeNull();
    expect(host.querySelector('button[aria-label="Create"]')).toBeNull();
    unmount();
  });

  it("keeps the New Bot sheet open with the server's message when the create fails", async () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.manage.create = vi.fn(async () => "A bot with that name already exists.");
    const { host, unmount } = renderBots();
    act(() => {
      (host.querySelector('button[aria-label="New bot"]') as HTMLButtonElement).click();
    });
    await act(async () => {
      (host.querySelector('button[aria-label="Create"]') as HTMLButtonElement).click();
    });
    expect(host.textContent).toContain("A bot with that name already exists.");
    expect(host.querySelector('button[aria-label="Create"]')).not.toBeNull();
    expect(mocks.selectDetail).not.toHaveBeenCalled();
    unmount();
  });

  it("retries an unchanged New Bot with the same request id and joins a create already under way", async () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    const answers: Array<(value: unknown) => void> = [];
    mocks.manage.create = vi.fn(() => new Promise((resolve) => answers.push(resolve)));
    const { host, unmount } = renderBots();
    act(() => {
      (host.querySelector('button[aria-label="New bot"]') as HTMLButtonElement).click();
    });
    const create = () => host.querySelector('button[aria-label="Create"]') as HTMLButtonElement;
    // Two presses before the sheet re-renders send one create.
    const first = create();
    act(() => {
      first.click();
      first.click();
    });
    expect(mocks.manage.create).toHaveBeenCalledTimes(1);

    // The answer was lost: the retry is the same request, so the server returns one bot.
    await act(async () => answers[0]?.("Couldn't reach Mac Studio."));
    expect(host.textContent).toContain("Couldn't reach Mac Studio.");
    act(() => create().click());
    await act(async () => answers[1]?.("Couldn't reach Mac Studio."));
    const ids = vi.mocked(mocks.manage.create).mock.calls.map((call) => call[2]);
    expect(ids).toEqual(["req-2", "req-2"]);

    // A different name is a different request.
    const name = host.querySelector('input[aria-label="Name"]') as HTMLInputElement;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(name, "Docs Bot");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => create().click());
    await act(async () => answers[2]?.({ botId: "bot-docs", name: "Docs Bot" }));
    expect(vi.mocked(mocks.manage.create).mock.calls.map((call) => call[2])).toEqual([
      "req-2",
      "req-2",
      "req-3",
    ]);
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "GoatBot",
      params: { botId: "bot-docs" },
    });
    unmount();
  });

  it("opens the new bot only if the person is still where they pressed Create", async () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    const host = document.createElement("div");
    const root = createRoot(host);
    const draw = () =>
      act(() => {
        root.render(<BotsTabScreen onOpenAccountMenu={() => {}} />);
      });
    const pressCreate = () => {
      draw();
      act(() => {
        (host.querySelector('button[aria-label="New bot"]') as HTMLButtonElement).click();
      });
      act(() => {
        (host.querySelector('button[aria-label="Create"]') as HTMLButtonElement).click();
      });
    };
    let answer: (value: unknown) => void = () => {};
    mocks.manage.create = vi.fn(() => new Promise((resolve) => (answer = resolve)));
    const bot = { botId: "bot-new", name: "Ops Bot" };

    // The roster moved to another computer while the create ran.
    pressCreate();
    mocks.roster.environmentId = "env-uuid-other";
    draw();
    await act(async () => answer(bot));
    expect(mocks.selectDetail).not.toHaveBeenCalled();
    mocks.roster.environmentId = "env-uuid-mac";

    // Another screen took focus (say a notification opened a thread).
    pressCreate();
    mocks.navState = { index: 0, routes: [{ key: "thread", params: { threadId: "t-1" } }] };
    await act(async () => answer(bot));
    expect(mocks.selectDetail).not.toHaveBeenCalled();
    mocks.navState = { index: 0, routes: [{ key: "workspace" }] };

    // The computer may no longer be read.
    pressCreate();
    mocks.readable = false;
    await act(async () => answer(bot));
    expect(mocks.selectDetail).not.toHaveBeenCalled();
    mocks.readable = true;

    // The app went to the background.
    pressCreate();
    mocks.appState = "background";
    await act(async () => answer(bot));
    expect(mocks.selectDetail).not.toHaveBeenCalled();
    mocks.appState = "active";

    // The screen left (another tab).
    pressCreate();
    act(() => root.render(<div />));
    await act(async () => answer(bot));
    expect(mocks.selectDetail).not.toHaveBeenCalled();

    act(() => root.unmount());
  });

  it("opens pairing from + when no machine is paired yet", () => {
    mocks.workspace.environments = [];
    mocks.roster.environmentId = null;
    const { host, unmount } = renderBots();
    act(() => {
      (host.querySelector('button[aria-label="New bot"]') as HTMLButtonElement).click();
    });
    expect(mocks.openSettings).toHaveBeenCalledWith(expect.anything(), "SettingsEnvironmentNew");
    expect(host.querySelector('button[aria-label="Create"]')).toBeNull();
    expect(mocks.alert).not.toHaveBeenCalled();
    unmount();
  });

  it("says why + cannot add a bot while the paired machine is offline or cannot create bots", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "offline" },
    ];
    mocks.manage.connected = false;
    mocks.manage.canCreate = false;
    const { host, unmount } = renderBots();
    const plus = () => host.querySelector('button[aria-label="New bot"]') as HTMLButtonElement;
    act(() => plus().click());
    expect(mocks.alert).toHaveBeenLastCalledWith("New bot", "Unavailable while Mac Studio is offline");

    mocks.manage.connected = true;
    mocks.roster.supportsMembers = false;
    act(() => plus().click());
    expect(mocks.alert).toHaveBeenLastCalledWith("New bot", "Update GOAT on Mac Studio to add bots");

    mocks.roster.supportsMembers = true;
    act(() => plus().click());
    expect(mocks.alert).toHaveBeenLastCalledWith(
      "New bot",
      "You don't have permission to add bots on Mac Studio",
    );
    expect(host.querySelector('button[aria-label="Create"]')).toBeNull();
    expect(mocks.openSettings).not.toHaveBeenCalled();
    expect(mocks.navigate).not.toHaveBeenCalled();
    unmount();
  });

  it("shows a bot's latest answer as plain text, with markdown marks stripped", () => {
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
        status: "idle",
        latestAnswerExcerpt: "전반적으로는 **큰 문제 없이 순조롭게 진행 중**…",
      }),
    ];
    const first = renderBots();
    expect(botButtonLabels(first.host)).toEqual(["Open GOAT. 전반적으로는 큰 문제 없이 순조롭게 진행 중…"]);
    expect(hasExactText(first.host, "전반적으로는 큰 문제 없이 순조롭게 진행 중…")).toBe(true);
    expect(first.host.textContent).not.toContain("**");
    first.unmount();

    mocks.roster.bots = [
      { kind: "main", profile: { name: "GOAT" } },
      ...["Ops Bot", "Docs Bot", "Nightly Bot"].map((name, index) => ({
        kind: "member" as const,
        profile: {
          botId: "bot-" + (index + 1),
          name,
          purpose: "Purpose",
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-" + (index + 1),
        },
      })),
    ];
    mocks.threads = [
      makeShell({
        id: "t-bot-3",
        environmentId: "env-uuid-mac",
        status: "idle",
        latestAnswerExcerpt: "## Done\n- Ran `pnpm test`, see [the run](https://example.com/run) and __all__ *green*",
      }),
    ];
    const second = renderBots();
    expect(hasExactText(second.host, "Done Ran pnpm test, see the run and all green")).toBe(true);
    second.unmount();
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

  it("uses saved pins and opens a projected row on its original computer before profiles arrive", () => {
    const environmentId = "env-uuid-mac";
    mocks.workspace.environments = [{ environmentId, environmentLabel: "Studio", connectionState: "connecting" }];
    defaultHotShellKvStore.setStringSync(MOBILE_BOT_PINNED_KEY, JSON.stringify({ [environmentId]: ["two"] }));
    mocks.roster.bots = [
      { kind: "main", profile: { name: "Main" } },
      { kind: "member", profile: { botId: "one", name: "One" } },
      { kind: "member", profile: { botId: "two", name: "Two" } },
    ];
    const screen = renderBots();
    const grid = screen.host.querySelector('[data-testid="bots-pinned-grid"]');
    expect(grid?.textContent).toContain("Two");
    expect(grid?.textContent).not.toContain("One");
    expect(screen.host.textContent).toContain("Member bot");
    const row = screen.host.querySelector<HTMLButtonElement>('button[aria-label^="Open One"]');
    act(() => row?.click());
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "GoatBot", params: { botId: "one", rosterEnvironmentId: environmentId },
    });
    screen.unmount();
  });

  it("keeps an unpinned bot unpinned across tab switches and restarts, even with no member left pinned", () => {
    mocks.workspace.environments = [
      { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    mocks.roster.bots = [
      { kind: "main", profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" } },
      ...[1, 2, 3].map((n) => ({
        kind: "member" as const,
        profile: {
          botId: "bot-" + n,
          name: `Member ${n}`,
          purpose: `Role ${n}`,
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-" + n,
        },
      })),
    ];
    const pinnedNames = (host: HTMLElement) =>
      Array.from(
        host.querySelectorAll('[data-testid="bots-pinned-grid"] button[aria-label^="Unpin "]'),
      ).map((node) => node.getAttribute("aria-label"));
    const unpin = (host: HTMLElement, name: string) => {
      const button = host.querySelector(`button[aria-label="Unpin ${name}"]`) as HTMLButtonElement | null;
      expect(button).not.toBeNull();
      act(() => button?.click());
    };

    const first = renderBots();
    expect(pinnedNames(first.host)).toEqual(["Unpin Member 1", "Unpin Member 2"]);
    unpin(first.host, "Member 1");
    expect(pinnedNames(first.host)).toEqual(["Unpin Member 2"]);
    expect(first.host.querySelector('button[aria-label="Pin Member 1"]')).not.toBeNull();
    // Unpin is its own button: it never opens the bot.
    expect(mocks.selectDetail).not.toHaveBeenCalled();
    // iOS unmounts the Bots tab when another tab is selected.
    first.unmount();

    const second = renderBots();
    expect(pinnedNames(second.host)).toEqual(["Unpin Member 2"]);
    unpin(second.host, "Member 2");
    // No member pinned is a choice: the three default pins never come back.
    expect(pinnedNames(second.host)).toEqual([]);
    second.unmount();

    // A restart reads the pins from device storage.
    forgetMobileBotPinnedRead();
    const third = renderBots();
    expect(pinnedNames(third.host)).toEqual([]);
    expect(third.host.querySelector('button[aria-label="Pin Member 1"]')).not.toBeNull();
    expect(third.host.querySelector('button[aria-label="Pin Member 2"]')).not.toBeNull();
    third.unmount();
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
        root.render(<BotsTabScreen onOpenAccountMenu={() => {}} />);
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

  describe("native roster", () => {
    type NativeProps = {
      readonly model: {
        readonly epoch: string;
        readonly populated: boolean;
        readonly source: string;
        readonly listHeader: string | null;
        readonly more: { readonly label: string } | null;
        readonly rows: ReadonlyArray<{
          readonly id: string;
          readonly section: string;
          readonly name: string;
          readonly subtitle: string;
          readonly status: string;
          readonly label: string;
          readonly needsYouDot: boolean;
          readonly pin: { readonly label: string; readonly enabled: boolean } | null;
          readonly unpin: { readonly label: string; readonly text: string } | null;
          readonly avatar: { readonly size: number; readonly photo: { readonly uri: string } | null };
        }>;
      };
      readonly onAction: (action: { kind: string; botId: string | null; epoch: string }) => void;
      readonly onUnsupported: (event: { reason: string }) => void;
    };
    const latest = () => mocks.nativeViews.at(-1) as unknown as NativeProps;
    const PHOTO = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
    const members = (count: number) =>
      Array.from({ length: count }, (_, index) => ({
        kind: "member" as const,
        profile: {
          botId: "bot-" + (index + 1),
          name: `Member ${index + 1}`,
          purpose: `Role ${index + 1}`,
          environmentId: "env-uuid-mac",
          sessionThreadId: "t-bot-" + (index + 1),
        },
      }));
    const setRoster = (count: number) => {
      mocks.workspace.environments = [
        { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
      ];
      mocks.roster.bots = [
        { kind: "main", profile: { name: "GOAT", environmentId: "env-uuid-mac", sessionThreadId: "t-goat" } },
        ...members(count),
      ];
    };

    it("draws the live roster natively with the React Native list's order, status and labels", () => {
      mocks.nativeLinked = true;
      setRoster(9);
      mocks.threads = [
        makeShell({ id: "t-bot-5", title: "Member 5", status: "waiting", hasPendingUserInput: true }),
        makeShell({ id: "t-bot-6", title: "Member 6", status: "running", activityStartedAt: "2026-12-01T14:55:00.000Z" }),
      ];
      const screen = renderBots();
      expect(screen.host.querySelector('[data-testid="native-roster"]')).not.toBeNull();
      expect(screen.host.querySelector('[data-testid="bots-pinned-grid"]')).toBeNull();
      const { model } = latest();
      expect(model.rows.map((row) => `${row.section}:${row.id}`)).toEqual([
        "pinned:main", "pinned:bot-1", "pinned:bot-2",
        "list:bot-3", "list:bot-4", "list:bot-5", "list:bot-6", "list:bot-7", "list:bot-8",
      ]);
      expect(model.listHeader).toBe("Bots");
      expect(model.more).toEqual({ label: "Show more (1)" });
      expect(model.populated).toBe(true);
      expect(model.source).toBe("live");
      const row = (id: string) => model.rows.find((item) => item.id === id)!;
      expect(row("main").unpin).toBeNull();
      expect(row("bot-1").unpin).toEqual({ label: "Unpin Member 1", text: "Unpin" });
      expect(row("bot-3").pin).toEqual({ label: "Pin Member 3", enabled: true });
      expect(row("main").label).toBe("Open GOAT");
      expect(row("bot-5").label).toBe("Open Member 5. Needs you · Mac Studio");
      expect(row("bot-5").needsYouDot).toBe(true);
      expect(row("bot-5")).toMatchObject({ status: "needsYou", needsYouDot: true, subtitle: "Needs you · Mac Studio" });
      expect(row("bot-6")).toMatchObject({ status: "working", needsYouDot: false, subtitle: "Working 5m · Mac Studio" });
      expect(row("bot-7")).toMatchObject({ status: "plain", subtitle: "Role 7" });
      expect(row("main").avatar.size).toBe(66);
      expect(row("bot-3").avatar.size).toBe(34);
      screen.unmount();
    });

    it("acts on native taps only through the screen's own checks, dropping stale ones", () => {
      mocks.nativeLinked = true;
      setRoster(9);
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      const screen = renderBots();
      const first = latest();
      act(() => first.onAction({ kind: "open", botId: "bot-4", epoch: first.model.epoch }));
      expect(mocks.selectDetail).toHaveBeenCalledWith({ name: "GoatBot", params: { botId: "bot-4" } });
      act(() => first.onAction({ kind: "open", botId: "main", epoch: first.model.epoch }));
      expect(mocks.selectDetail).toHaveBeenLastCalledWith({ name: "GoatBot", params: {} });

      // A status change does not change the epoch: a tap made before it still lands.
      mocks.threads = [makeShell({ id: "t-bot-3", status: "running" })];
      act(() => screen.host.dispatchEvent(new Event("noop")));
      const refreshed = renderBots();
      expect(latest().model.epoch).toBe(first.model.epoch);
      refreshed.unmount();

      act(() => first.onAction({ kind: "pin", botId: "bot-3", epoch: first.model.epoch }));
      const pinned = latest();
      expect(pinned.model.rows.filter((row) => row.section === "pinned").map((row) => row.id)).toEqual([
        "main", "bot-1", "bot-2", "bot-3",
      ]);
      // The pin changed the structure: a tap made before it and delivered after it is dropped.
      mocks.selectDetail.mockReset();
      act(() => pinned.onAction({ kind: "open", botId: "bot-4", epoch: first.model.epoch }));
      expect(mocks.selectDetail).not.toHaveBeenCalled();
      expect(warn).toHaveBeenCalledWith("[bot-roster] dropped open: the roster changed");

      // Unpin only what is pinned; main never unpins; an unlisted bot never opens.
      act(() => pinned.onAction({ kind: "unpin", botId: "main", epoch: pinned.model.epoch }));
      expect(warn).toHaveBeenLastCalledWith("[bot-roster] dropped unpin: not pinned");
      act(() => pinned.onAction({ kind: "open", botId: "bot-99", epoch: pinned.model.epoch }));
      expect(mocks.selectDetail).not.toHaveBeenCalled();
      act(() => pinned.onAction({ kind: "unpin", botId: "bot-3", epoch: pinned.model.epoch }));
      expect(latest().model.rows.filter((row) => row.section === "pinned").map((row) => row.id)).toEqual([
        "main", "bot-1", "bot-2",
      ]);

      // Show more shows every unpinned bot and offers Show less.
      const collapsed = latest();
      act(() => collapsed.onAction({ kind: "toggleMore", botId: null, epoch: collapsed.model.epoch }));
      expect(latest().model.rows.filter((row) => row.section === "list")).toHaveLength(7);
      expect(latest().model.more).toEqual({ label: "Show less" });
      warn.mockRestore();
      screen.unmount();
    });

    it("rejects an old standalone action before the next route has rendered", async () => {
      const { mobilePoolObserver } = await import("../goat-bot/mobilePoolOwner");
      mocks.nativeLinked = true;
      setRoster(3);
      const id = "standalone-before-cutover";
      mocks.roster.environmentId = id;
      const screen = renderBots();
      const previous = latest();
      const source = mobilePoolObserver(id);
      try {
        const open = () => previous.onAction({ kind: "open", botId: "bot-1", epoch: previous.model.epoch });
        act(open);
        expect(mocks.selectDetail).toHaveBeenCalledOnce();
        mocks.selectDetail.mockClear();
        source.hello(id);
        source.apply();
        act(open);
        expect(mocks.selectDetail).not.toHaveBeenCalled();
      } finally {
        source.close();
        screen.unmount();
      }
    });

    it("rejects queued actions after a read refusal or unmount", () => {
      mocks.nativeLinked = true;
      setRoster(3);
      const screen = renderBots();
      const original = latest();
      const open = () => original.onAction({ kind: "open", botId: "bot-1", epoch: original.model.epoch });
      mocks.readable = false;
      act(open);
      mocks.readable = true;
      screen.unmount();
      act(open);
      expect(mocks.selectDetail).not.toHaveBeenCalled();
    });

    it("rejects a delayed open when the same member now points at a different chat", () => {
      mocks.nativeLinked = true;
      setRoster(3);
      const screen = renderBots();
      const previous = latest();
      mocks.roster.bots = mocks.roster.bots.map((entry) =>
        entry.kind === "member" && entry.profile.botId === "bot-1"
          ? { ...entry, profile: { ...entry.profile, sessionThreadId: "replacement" } } : entry);
      screen.redraw();
      const open = { kind: "open", botId: "bot-1", epoch: previous.model.epoch };
      act(() => previous.onAction(open));
      act(() => latest().onAction(open));
      expect(mocks.selectDetail).not.toHaveBeenCalled();
      act(() => latest().onAction({ ...open, epoch: latest().model.epoch }));
      expect(mocks.selectDetail).toHaveBeenCalledOnce();
      screen.unmount();
    });

    it("drops a delayed tap after the structure changes and returns", () => {
      mocks.nativeLinked = true;
      setRoster(9);
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      const screen = renderBots();
      const before = latest().model.epoch;
      act(() => latest().onAction({ kind: "pin", botId: "bot-3", epoch: before }));
      const pinned = latest();
      act(() => pinned.onAction({ kind: "unpin", botId: "bot-3", epoch: pinned.model.epoch }));
      // Same pins as at the start, a new generation: the tap made before the pin is stale.
      expect(latest().model.rows.filter((row) => row.section === "pinned").map((row) => row.id)).toEqual([
        "main", "bot-1", "bot-2",
      ]);
      expect(latest().model.epoch).not.toBe(before);
      mocks.selectDetail.mockReset();
      act(() => latest().onAction({ kind: "open", botId: "bot-4", epoch: before }));
      expect(mocks.selectDetail).not.toHaveBeenCalled();
      warn.mockRestore();
      screen.unmount();
    });

    it("refuses a pin past the six-bot cap even when the tap claims a free slot", () => {
      mocks.nativeLinked = true;
      setRoster(9);
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      const screen = renderBots();
      for (const id of ["bot-3", "bot-4", "bot-5"]) {
        const view = latest();
        act(() => view.onAction({ kind: "pin", botId: id, epoch: view.model.epoch }));
      }
      const full = latest();
      expect(full.model.rows.filter((row) => row.section === "pinned")).toHaveLength(6);
      expect(full.model.rows.find((row) => row.id === "bot-6")?.pin).toEqual({ label: "Pin Member 6", enabled: false });
      act(() => full.onAction({ kind: "pin", botId: "bot-6", epoch: full.model.epoch }));
      expect(latest().model.rows.filter((row) => row.section === "pinned")).toHaveLength(6);
      expect(warn).toHaveBeenLastCalledWith("[bot-roster] dropped pin: cannot pin");
      warn.mockRestore();
      screen.unmount();
    });

    it("sends native props without computer, owner or error details", () => {
      mocks.nativeLinked = true;
      setRoster(3);
      mocks.roster.error = "refused at /Users/someone/.goat2 by node-secret-7";
      const screen = renderBots();
      const serialized = JSON.stringify(latest().model);
      expect(serialized).not.toContain("env-uuid-mac");
      expect(serialized).not.toContain("t-bot-1");
      expect(serialized).not.toContain("refused at");
      expect(latest().model.epoch).toMatch(/^[0-9a-f]{16}$/u);
      screen.unmount();
    });

    it("keeps the roster error alert for a member the roster cannot open", () => {
      mocks.nativeLinked = true;
      mocks.workspace.environments = [
        { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
      ];
      mocks.roster.error = "Mac Studio refused the bot list.";
      mocks.roster.bots = [
        { kind: "main", profile: null },
        { kind: "member", profile: { botId: "bot-1", name: "Atlas" } },
      ];
      const screen = renderBots();
      const view = latest();
      act(() => view.onAction({ kind: "open", botId: "bot-1", epoch: view.model.epoch }));
      expect(mocks.alert).toHaveBeenCalledWith("Atlas", "Mac Studio refused the bot list.");
      expect(mocks.selectDetail).not.toHaveBeenCalled();
      screen.unmount();
    });

    it("does not park idle route work on an offline or unpaired Home with unknown capabilities", () => {
      mocks.roster.membersUnknown = true;
      mocks.roster.connected = false;
      mocks.roster.environmentId = null;
      const screen = renderBots();
      try {
        expect(mocks.preloadPolicy).toHaveBeenLastCalledWith("GoatBot", false);
        mocks.workspace.environments = [
          { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "offline" },
        ];
        mocks.roster.environmentId = "env-uuid-mac";
        screen.redraw();
        expect(mocks.preloadPolicy).toHaveBeenLastCalledWith("GoatBot", false);
      } finally {
        screen.unmount();
      }
    });

    it.each([true, false])("keeps the grid footprint without a false solo during owner checks (native %s)", (linked) => {
      mocks.nativeLinked = linked;
      setRoster(4);
      const screen = renderBots();
      try {
        mocks.roster.bots = [];
        mocks.roster.rosterPending = true;
        mocks.roster.waitingForRoster = true;
        mocks.roster.canRetryBots = false;
        screen.redraw();
        const slots = screen.host.querySelector('[data-testid="bots-roster-pending"]');
        expect(slots?.querySelectorAll('[data-testid="bots-pending-tile"]')).toHaveLength(3);
        expect(slots?.querySelectorAll('[data-testid="bots-pending-row"]')).toHaveLength(2);
        expect(screen.host.querySelector('[data-testid="native-roster"]')).toBeNull();
        expect(screen.host.querySelector('button[aria-label^="Open "]')).toBeNull();
        expect(screen.host.querySelector('[data-testid="bots-connection-status-strip"]')).toBeNull();
        expect(screen.host.textContent).not.toContain("Member 1");
        expect(screen.host.textContent).toContain("Syncing your bots and recent activity.");
        mocks.roster.rosterPending = false;
        mocks.roster.waitingForRoster = false;
        setRoster(0);
        screen.redraw();
        expect(screen.host.querySelector('[data-testid="bots-roster-pending"]')).toBeNull();
        if (linked) expect(latest().model.rows.map(row => row.id)).toEqual(["main"]);
        else expect(screen.host.querySelectorAll('button[aria-label^="Open GOAT"]')).toHaveLength(1);
      } finally {
        screen.unmount();
      }
    });

    it("preserves visible profiles during a refresh without accepting actions from the old proof", () => {
      mocks.nativeLinked = true;
      setRoster(3);
      const screen = renderBots();
      const before = latest();
      try {
        mocks.roster.displayOnlyRefresh = true;
        screen.redraw();
        const during = latest();
        expect(during.model.rows.map(row => row.name)).toEqual(before.model.rows.map(row => row.name));
        expect(during.model.epoch).not.toBe(before.model.epoch);
        expect(during.model.populated).toBe(false);
        expect(screen.host.querySelector('[data-testid="bots-connection-status-strip"]')).toBeNull();
        for (const view of [before, during]) {
          act(() => view.onAction({ kind: "open", botId: "bot-1", epoch: view.model.epoch }));
          act(() => view.onAction({ kind: "pin", botId: "bot-3", epoch: view.model.epoch }));
        }
        expect(mocks.selectDetail).not.toHaveBeenCalled();
        mocks.roster.displayOnlyRefresh = false;
        screen.redraw();
        expect(latest().model.rows.filter(row => row.section === "pinned")).toHaveLength(3);
        const renewed = latest();
        mocks.roster.rosterSession = {};
        screen.redraw();
        expect(latest().model.epoch).not.toBe(renewed.model.epoch);
        act(() => renewed.onAction({ kind: "open", botId: "bot-1", epoch: renewed.model.epoch }));
        expect(mocks.selectDetail).not.toHaveBeenCalled();
      } finally {
        screen.unmount();
      }
    });

    it.each([true, false])("checks the current grant before opening or pinning (native %s)", (linked) => {
      mocks.nativeLinked = linked;
      setRoster(3);
      let current = true;
      mocks.roster.isRosterCurrent = () => current;
      const screen = renderBots();
      try {
        current = false;
        if (linked) {
          const view = latest();
          for (const kind of ["open", "pin"]) {
            act(() => view.onAction({ kind, botId: "bot-3", epoch: view.model.epoch }));
          }
        } else {
          for (const label of ["Open Member 3", "Pin Member 3"]) {
            const button = screen.host.querySelector<HTMLButtonElement>('button[aria-label^="' + label + '"]');
            expect(button).not.toBeNull();
            act(() => button?.click());
          }
        }
        expect(mocks.selectDetail).not.toHaveBeenCalled();
        expect(defaultHotShellKvStore.getStringSync(MOBILE_BOT_PINNED_KEY)).toBeFalsy();
      } finally {
        screen.unmount();
      }
    });

    it("does not flash recovery actions while a paired Home is loading", () => {
      vi.useFakeTimers();
      setRoster(2);
      mocks.roster.waitingForRoster = true;
      mocks.roster.canRetryBots = false;
      mocks.roster.bots = [];
      const screen = renderBots();
      try {
        expect(screen.host.textContent).not.toContain("Manage machines");
        act(() => vi.advanceTimersByTime(1_500));
        expect(screen.host.textContent).not.toContain("Manage machines");
        mocks.focused = false;
        screen.redraw();
        act(() => vi.advanceTimersByTime(10_000));
        expect(screen.host.textContent).not.toContain("Manage machines");
        mocks.focused = true;
        screen.redraw();
        act(() => vi.advanceTimersByTime(8_000));
        expect(screen.host.textContent).toContain("Manage machines");
        mocks.roster.waitingForRoster = false;
        setRoster(2);
        screen.redraw();
        expect(screen.host.textContent).not.toContain("Manage machines");
        expect(botButtonLabels(screen.host)).toHaveLength(3);
      } finally {
        screen.unmount();
        vi.useRealTimers();
      }
    });

    it("keeps the same rows and gives feedback for a slow refresh without flashing on fast refresh", () => {
      vi.useFakeTimers();
      setRoster(3);
      const screen = renderBots();
      const label = "Syncing your bots and recent activity.";
      try {
        const grid = screen.host.querySelector('[data-testid="bots-pinned-grid"]');
        mocks.roster.displayOnlyRefresh = true;
        screen.redraw();
        act(() => vi.advanceTimersByTime(100));
        expect(screen.host.textContent).not.toContain(label);
        mocks.roster.displayOnlyRefresh = false;
        screen.redraw();
        act(() => vi.advanceTimersByTime(500));
        expect(screen.host.textContent).not.toContain(label);
        mocks.roster.displayOnlyRefresh = true;
        screen.redraw();
        act(() => vi.advanceTimersByTime(300));
        expect(screen.host.textContent).toContain(label);
        expect(screen.host.querySelector('[data-testid="bots-pinned-grid"]')).toBe(grid);
        expect(screen.host.textContent).not.toContain("Manage machines");
        mocks.roster.displayOnlyRefresh = false;
        screen.redraw();
        expect(screen.host.textContent).not.toContain(label);
        expect(mocks.selectDetail).not.toHaveBeenCalled();
      } finally {
        screen.unmount();
        vi.useRealTimers();
      }
    });

    it("keeps an explicit retry immediately usable during an incomplete answer", () => {
      setRoster(3);
      mocks.roster.bots = [];
      mocks.roster.waitingForRoster = true;
      mocks.roster.canRetryBots = true;
      const screen = renderBots();
      try {
        act(() => screen.host.querySelector<HTMLButtonElement>('button[aria-label="Try again"]')?.click());
        expect(mocks.roster.retryBots).toHaveBeenCalledOnce();
      } finally {
        screen.unmount();
      }
    });

    it("counts only real roster data as populated", () => {
      mocks.nativeLinked = true;
      mocks.workspace.environments = [
        { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
      ];
      mocks.roster.waitingForRoster = true;
      const waiting = renderBots();
      expect(mocks.nativeViews).toHaveLength(0);
      expect(waiting.host.querySelector('[data-testid="bots-roster-pending"]')).not.toBeNull();
      expect(mocks.preloadPolicy).toHaveBeenLastCalledWith("GoatBot", true);
      setRoster(2);
      waiting.redraw();
      expect(mocks.preloadPolicy).toHaveBeenLastCalledWith("GoatBot", false);
      mocks.roster.bots = [{ kind: "main", profile: null }];
      waiting.unmount();
      mocks.roster.waitingForRoster = false;
      const settled = renderBots();
      expect(latest().model.populated).toBe(false);
      settled.unmount();
    });

    it("draws the React Native list when the theme cannot be read or the view refuses its model", () => {
      mocks.nativeLinked = true;
      mocks.nativeTheme = false;
      setRoster(2);
      const noTheme = renderBots();
      expect(noTheme.host.querySelector('[data-testid="native-roster"]')).toBeNull();
      expect(noTheme.host.querySelector('[data-testid="bots-pinned-grid"]')).not.toBeNull();
      noTheme.unmount();

      mocks.nativeTheme = true;
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      const refused = renderBots();
      expect(refused.host.querySelector('[data-testid="native-roster"]')).not.toBeNull();
      act(() => latest().onUnsupported({ reason: "path:art" }));
      expect(refused.host.querySelector('[data-testid="native-roster"]')).toBeNull();
      expect(botButtonLabels(refused.host)).toEqual(["Open GOAT", "Open Member 1", "Open Member 2"]);
      expect(warn).toHaveBeenCalledWith(
        "[bot-roster] native roster refused its model (path:art); drawing the React Native list",
      );
      warn.mockRestore();
      refused.unmount();
    });

    it("keeps the demo showcase and an unlinked binary on the React Native list", () => {
      setRoster(2);
      const unlinked = renderBots();
      expect(unlinked.host.querySelector('[data-testid="native-roster"]')).toBeNull();
      expect(mocks.nativeViews).toHaveLength(0);
      unlinked.unmount();
    });

    it("hands a resolved host photo to the native view", async () => {
      mocks.nativeLinked = true;
      mocks.workspace.environments = [
        { environmentId: "env-uuid-mac", environmentLabel: "Mac Studio", connectionState: "connected" },
      ];
      mocks.roster.bots = [
        { kind: "main", profile: null },
        {
          kind: "member",
          profile: {
            botId: "bot-1",
            role: "member",
            name: "Atlas",
            environmentId: "env-uuid-mac",
            sessionThreadId: "t-1",
            avatarImageUrl: PHOTO,
          } as never,
        },
      ];
      const screen = renderBots();
      expect(latest().model.rows.find((row) => row.id === "bot-1")?.avatar.photo).toBeNull();
      await act(async () => {
        await import("../goat-bot/MobileBotAvatarImageBridge");
      });
      expect(latest().model.rows.find((row) => row.id === "bot-1")?.avatar.photo?.uri).toBe(
        "file:///cache/env-uuid-mac" + PHOTO,
      );
      screen.unmount();
    });
  });
});
