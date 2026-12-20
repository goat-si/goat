// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { ProjectCardPager, type ProjectPageAnswer, encodeRemoteMachineThreadId } from "@goat2/client";
import * as projectPages from "@goat2/client-runtime/goat2/projectPages";
import { EnvironmentId, ProjectId, RunId, ThreadId } from "@goat2/contracts";
import type {
  EnvironmentProject,
  EnvironmentThreadShell,
} from "@goat2/client-runtime/state/shell";
import { type Atom, AtomRegistry } from "effect/reactivity";
import { act, createContext, Profiler, type ComponentProps, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { WorkspaceEnvironment, WorkspaceState } from "../../state/workspaceModel";
import { initialWorkspaceTabsState } from "../workspace/workspace-tabs-state";

// Owner report 2026-12-04 (phone Threads home screenshot): two "Syncing…" pills rendered at once —
// one in the Threads header next to GOAT (WorkspaceConnectionTitle) and a second chip with a grey
// dot under the avatar (HomeScreen NonBlockingSyncStrip). GOAT 1 mobile keeps only the single
// header indicator (v1 apps/mobile/src/features/home/WorkspaceConnectionTitle.tsx:105-163,
// v1 apps/mobile/src/features/home/HomeScreen.tsx:770-785 @ origin/dev).

const ENV_ID = EnvironmentId.make("env-hub");
const PROJECT_ID = ProjectId.make("proj-goat2");
const THREAD_ID = ThreadId.make("thr-main");

const fixture = vi.hoisted(() => {
  Object.assign(globalThis, { __DEV__: false });
  return {
    terminalStatuses: [] as string[],
    catalogState: null as unknown as WorkspaceState,
    environments: [] as ReadonlyArray<WorkspaceEnvironment>,
  };
});

function Box(props: { readonly children?: ReactNode; readonly testID?: string }) {
  return <div data-testid={props.testID}>{props.children}</div>;
}

vi.mock("../terminal/useTerminalSummariesAcross", () => ({
  useTerminalSummariesAcross: () => fixture.terminalStatuses.map((status, index) => ({
    environmentId: ENV_ID,
    summary: { threadId: THREAD_ID, status, terminalId: String(index), cwd: "/workspace" },
  })),
}));
vi.mock("../terminal/openThreadTerminal", () => ({ openTerminalInThread: vi.fn() }));
vi.mock("../../state/entities", () => ({ useThreadShells: () => [] }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../terminal/NewTerminalSheet", () => ({ NewTerminalSheet: () => null }));
// Other machines' live rows render as a probe so the test can see where Home puts them.
vi.mock("../threads/ThreadListLiveHeads", () => ({
  ThreadListLiveHeads: () => <div data-testid="live-heads-probe">Other machines</div>,
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false, dismiss: vi.fn() },
}));
vi.mock("react-native", () => {
  class MockAnimatedValue {
    value: number;
    constructor(initial: number) {
      this.value = initial;
    }
    setValue(next: number) {
      this.value = next;
    }
  }
  const noopAnim = { start: () => {}, stop: () => {} };
  return {
    Platform: { OS: "ios", Version: "18.0" },
    Keyboard: { dismiss: vi.fn() },
    AccessibilityInfo: {
      isReduceMotionEnabled: () => Promise.resolve(true),
      addEventListener: () => ({ remove: () => {} }),
    },
    Animated: {
      Value: MockAnimatedValue,
      View: (props: { children?: ReactNode; testID?: string }) => (
        <div data-testid={props.testID}>{props.children}</div>
      ),
      timing: () => noopAnim,
      sequence: () => noopAnim,
      loop: () => noopAnim,
    },
    Easing: {
      ease: (t: number) => t,
      inOut: (fn: (t: number) => number) => fn,
    },
    View: (props: {
      children?: ReactNode;
      testID?: string;
      accessibilityLabel?: string;
      accessibilityRole?: string;
      accessibilityLiveRegion?: string;
    }) => (
      <div
        data-testid={props.testID}
        aria-label={props.accessibilityLabel}
        role={props.accessibilityRole}
        aria-live={props.accessibilityLiveRegion === "polite" ? "polite" : undefined}
      >
        {props.children}
      </div>
    ),
    ScrollView: Box,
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
    useWindowDimensions: () => ({ width: 390, height: 844 }),
  };
});

vi.mock("expo", () => ({
  requireOptionalNativeModule: () => null,
  requireNativeModule: () => ({}),
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: {} } }));
vi.mock("expo-secure-store", () => ({
  getItemAsync: async () => null,
  setItemAsync: async () => {},
  deleteItemAsync: async () => {},
}));
vi.mock("expo-crypto", () => ({
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
  randomUUID: () => "00000000-0000-4000-8000-000000000001",
  getRandomBytes: (size: number) => new Uint8Array(size),
  digest: async () => new ArrayBuffer(32),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 47, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn() }),
  useFocusEffect: () => {},
  useIsFocused: () => true,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: Box,
}));
vi.mock("../../components/CompactBrandTitle", () => ({
  brandTitleOffset: () => 0,
  CompactBrandTitle: () => <span data-testid="brand-title">GOAT</span>,
  getCompactBrandHeaderOptions: () => ({}),
}));
vi.mock("../../components/ui/useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({ scale: 1, fabClearance: 80, smallIconSize: 16 }),
}));
vi.mock("../../components/ui/EmptyState", () => ({
  EmptyState: (props: { title: string; detail?: string }) => (
    <div data-testid="empty-state">
      <span>{props.title}</span>
      {props.detail ? <span>{props.detail}</span> : null}
    </div>
  ),
}));
vi.mock("../../components/ui/FloatingActionButton", () => ({
  FloatingActionButton: () => null,
}));
vi.mock("../../connection/catalog-store", () => ({
  readStoredHubEnvironmentIdSync: () => ENV_ID,
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string, vars?: Record<string, string>) =>
    vars ? text.replace(/\{(\w+)\}/g, (_, k: string) => vars[k] ?? "") : text,
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceEnvironments: () => fixture.environments,
  useWorkspaceState: () => ({
    environments: fixture.environments,
    state: fixture.catalogState,
  }),
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: <A,>(props: {
    data: readonly A[];
    ListHeaderComponent?: ReactNode;
    ListFooterComponent?: ReactNode;
    ListEmptyComponent?: ReactNode;
    renderItem: (info: { item: A; index: number }) => ReactNode;
    keyExtractor: (item: A) => string;
    refreshing?: boolean;
    onRefresh?: () => void;
  }) => (
    <section data-testid="home-thread-list">
      {/* The native refresh control: a spinner above the rows while refreshing. */}
      {props.onRefresh ? (
        <div data-testid="home-refresh-control">
          {props.refreshing ? <span role="progressbar">Refreshing</span> : null}
          <button type="button" onClick={props.onRefresh}>
            Pull down
          </button>
        </div>
      ) : null}
      <div data-testid="home-list-header">{props.ListHeaderComponent}</div>
      {props.data.length > 0
        ? props.data.map((item, index) => (
            <div key={props.keyExtractor(item)}>{props.renderItem({ item, index })}</div>
          ))
        : props.ListEmptyComponent}
      <div data-testid="home-list-footer">{props.ListFooterComponent}</div>
    </section>
  ),
}));
vi.mock("@legendapp/list/reanimated", async () => ({
  AnimatedLegendList: (await import("@legendapp/list/react-native")).LegendList,
}));
vi.mock("../threads/threadListAnimations", () => ({ THREAD_SIDEBAR_ROW_LAYOUT: undefined }));
vi.mock("../../native/NativeScrollViewMarker", () => ({ NativeScrollViewMarker: Box }));
vi.mock("react-native-gesture-handler", () => ({
  GestureDetector: Box,
  useNativeGesture: () => ({}),
}));
vi.mock("../../native/v5-workspace-context", () => ({
  NativePrimaryColumnContext: createContext(null),
  NativeWorkspaceTabActivityContext: createContext<{
    readonly active: boolean;
    readonly prewarming?: boolean;
    readonly isActive: () => boolean;
  } | null>(null),
}));
vi.mock("../../native/scrollEdgeEffects", () => ({ nativeHeaderScrollEdgeEffects: {} }));
vi.mock("../../native/native-layout-metrics", () => ({
  useNativeLayoutMetrics: () => null,
  useNativeColumnLayoutMetrics: () => null,
}));
vi.mock("../../native/native-glass", () => ({ NATIVE_LIQUID_GLASS_SUPPORTED: false }));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  useNativeWorkspaceColumnsSupported: () => false,
}));
vi.mock("../../lib/startupMetrics", () => ({ markInteractive: () => {} }));
vi.mock("../../state/active-new-task", () => ({ useActiveNewTask: () => null }));
vi.mock("../../state/queries", () => ({
  useThreadSearch: (_ids: unknown, query: string) => ({
    matches: [],
    query,
    isPending: false,
    failed: false,
  }),
}));
vi.mock("../../state/thread-order", () => ({ usePendingThreadOrder: () => null }));
vi.mock("../threads/goatBotThreadVisibility", async () => {
  const { Atom } = await import("effect/reactivity");
  return { hiddenGoatBotThreadKeysAtom: Atom.make(new Set<string>() as ReadonlySet<string>) };
});
vi.mock("../../state/use-thread-outbox", () => ({ useQueuedThreadKeys: () => new Set() }));
vi.mock("../../state/olderSettledShelf", () => ({
  useOlderSettledShelf: () => ({
    isListed: () => true,
    unloadedCount: () => 0,
    loading: false,
    error: null,
    retry: () => {},
  }),
  useOlderSettledShelfGrowth: () => 0,
}));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    launchSubagentRowsAtom: Atom.make(new Map()),
    // Every thread shell, subagent children included; the Bots fold reads it.
    environmentThreadShells: {
      quietThreadShellsAtom: Atom.make([] as ReadonlyArray<unknown>).pipe(Atom.keepAlive),
    },
  };
});
vi.mock("../threads/remoteLauncherReads", () => ({
  useRemoteLauncherReads: () => new Map(),
}));
vi.mock("../../state/presentation", () => import("../../testing/threadListEnvironments"));
vi.mock("../threads/useEnvironmentHues", () => ({ useEnvironmentHues: () => new Map() }));
vi.mock("../threads/thread-provider-instance", () => ({
  useThreadRowProviderInstanceResolver: () => () => null,
}));
vi.mock("../threads/use-open-thread-pull-requests", () => ({
  useOpenThreadPullRequests: () => new Map(),
}));
vi.mock("../threads/use-thread-list-v2-shelf-preferences", () => ({
  useThreadListV2ShelfPreferences: () => ({
    loaded: true,
    settledShelfExpanded: false,
    snoozedShelfExpanded: false,
    workingShelfEnabled: false,
    workingShelfExpanded: false,
    toggleSettledShelf: () => {},
    toggleSnoozedShelf: () => {},
    toggleWorkingShelf: () => {},
  }),
}));
vi.mock("../threads/use-thread-list-v2-launch-groups", () => import("../../testing/launchGroups"));
vi.mock("../threads/thread-list-v2-items", () => ({
  ThreadListV2Row: (props: { thread: EnvironmentThreadShell }) => (
    <div data-testid="thread-row">{props.thread.title}</div>
  ),
  ThreadListV2PendingRow: () => null,
  ThreadListV2SectionDivider: (props: { label: string }) => <div>{props.label}</div>,
  ThreadListV2SettledShelfHeader: () => <div>Settled</div>,
  ThreadListV2SnoozedShelfHeader: () => <div>Snoozed</div>,
  ThreadListV2WorkingShelfHeader: () => <div>Working</div>,
}));
vi.mock("../threads/thread-list-v2-priority-header", () => ({
  ThreadListV2PriorityHeader: () => <div>Priority</div>,
}));
vi.mock("../keyboard/threadKeyboardShortcuts", () => ({ useThreadJumpShortcuts: () => {} }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({ useHardwareKeyboardCommand: () => {} }));
vi.mock("./thread-swipe-actions", () => ({
  SwipeableScrollGateProvider: Box,
  useSwipeableScrollGate: () => ({ swipeEnabled: false, scrollGateHandlers: {} }),
}));
vi.mock("./FabScrollContext", () => ({ useFabScroll: () => () => {} }));
vi.mock("./home-launch-splash", () => ({
  holdLaunchSplashForHomeRows: () => () => {},
  settleLaunchSplashHomeRows: () => {},
}));
vi.mock("./ThreadListFilters", () => ({
  ThreadListFilters: ({ terminals }: { terminals?: { count: number | null; selected: boolean; onToggle: () => void } }) => (
    <button data-testid="thread-list-filters" aria-selected={terminals?.selected} onClick={terminals?.onToggle}>
      Filters {terminals?.count}
    </button>
  ),
}));
vi.mock("../decisions/DecisionInboxRow", () => ({ DecisionInboxRow: () => null }));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => false,
  useMobilePreviewDemoState: () => ({ enabled: false, accountName: "G" }),
}));
vi.mock("../workspace/AccountMenuPopover", () => ({
  AccountAvatarButton: () => <button type="button" aria-label="Account menu">G</button>,
}));
vi.mock("../workspace/navigation-tabs", () => ({
  useNavigationTabOrder: () => [],
  useHiddenNavigationTabs: () => [],
}));
vi.mock("../workspace/navigation-tab-order", () => ({ resolveSelectedNavigationTab: () => null }));
vi.mock("../workspace/WorkspaceSearchField", () => ({ WorkspaceSearchField: () => null }));
vi.mock("expo-haptics", () => ({
  impactAsync: async () => {},
  ImpactFeedbackStyle: { Light: "light" },
}));

import { resetThreadsTabFilterForTests } from "../workspace/threadsTabFilter";
import { ThreadsTabHeader } from "../workspace/ThreadsTabHeader";
vi.mock("../goat-bot/GoatBotFace", () => ({ GoatBotFace: () => null, GoatBotFaceAvatar: () => null }));
vi.mock("../goat-bot/useMobileBotRoster", () => ({ useMobileBotRoster: () => ({ listedBots: [] }) }));
import { environmentThreadShells } from "../../state/threads";
import { NativePrimaryColumnContext } from "../../native/v5-workspace-context";
import { remoteMachineKey } from "../../lib/fleetMachineKey";
import { makeThreadShellFixture } from "../../test-fixtures";
import { WorkspaceTabsContext } from "../workspace/WorkspaceTabsContext";
import { WorkspaceTabHeaderAboveContext } from "../workspace/workspace-tab-header-context";
import { HomeScreen } from "./HomeScreen";
import { WorkspaceConnectionStatusProvider } from "./WorkspaceConnectionTitle";
import { QUIET_RESUME_MS, SYNC_STATUS_DELAY_MS } from "./workspace-connection-status";
import { usePullRefresh, type PullRefreshOutcome } from "../../state/use-environment-pull-refresh";

function makeWorkspaceState(overrides: Partial<WorkspaceState> = {}): WorkspaceState {
  return {
    isLoadingConnections: false,
    hasConnections: true,
    hasLoadedShellSnapshot: true,
    hasPendingShellSnapshot: false,
    hasSyncingConnectedEnvironment: false,
    hasReadyEnvironment: true,
    hasConnectingEnvironment: false,
    connectingEnvironments: [],
    connectionState: "connected",
    connectionError: null,
    shellSnapshotError: null,
    networkStatus: "online",
    ...overrides,
  };
}

function makeProject(): EnvironmentProject {
  return {
    id: PROJECT_ID,
    environmentId: ENV_ID,
    title: "goat2",
    workspaceRoot: "/Users/jun/Developer/goat2",
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-04T09:00:00.000Z" as never,
    updatedAt: "2026-12-04T09:00:00.000Z" as never,
  } as unknown as EnvironmentProject;
}

function makeThread(): EnvironmentThreadShell {
  return {
    id: THREAD_ID,
    environmentId: ENV_ID,
    projectId: PROJECT_ID,
    title: "Main thread",
    branch: "goat2",
    worktreePath: null,
    createdAt: "2026-12-04T09:00:00.000Z",
    updatedAt: "2026-12-04T09:15:00.000Z",
    archivedAt: null,
    deletedAt: null,
    settledAt: null,
    pinnedAt: null,
    snoozedUntil: null,
    autoSettle: false,
    visitedAt: "2026-12-04T09:15:00.000Z",
    latestTurnCompletedAt: null,
    latestUserMessageAt: "2026-12-04T09:00:00.000Z",
    status: "running",
    runtime: { status: "running", activeRunId: "run-1" },
    pendingRequests: [],
    pendingBackgroundTasks: [],
    source: { kind: "user" },
    lineage: { parentThreadId: null, rootThreadId: THREAD_ID },
    launchedBy: null,
  } as unknown as EnvironmentThreadShell;
}

const noop = () => {};
const ok = async () => true;

function makeHomeProps(
  catalogState: WorkspaceState,
  threads: ReadonlyArray<EnvironmentThreadShell> = [makeThread()],
): ComponentProps<typeof HomeScreen> {
  return {
    projects: [makeProject()],
    threads,
    pendingTasks: [],
    catalogState,
    savedConnectionsById: {},
    environments: [],
    searchQuery: "",
    selectedEnvironmentId: null,
    selectedProjectKey: null,
    projectSortOrder: "updated_at",
    projectGroupingMode: "repository",
    onSearchQueryChange: noop,
    onEnvironmentChange: noop,
    onProjectChange: noop,
    onAddConnection: noop,
    onOpenDecisions: noop,
    onOpenSettings: noop,
    onStartNewTask: noop,
    onSelectThread: noop,
    onArchiveThread: noop,
    onDeleteThread: noop,
    onSettleThread: ok,
    onSnoozeThread: ok,
    onUnsnoozeThread: ok,
    onUnsettleThread: noop,
    onPinThread: ok,
    onUnpinThread: ok,
    onSetThreadAutoSettle: ok,
    onMoveThread: ok,
    onRenameThread: noop,
    onRegenerateThreadTitle: ok,
    onMarkThreadUnread: noop,
    onSelectPendingTask: noop,
    onDeletePendingTask: noop,
    onNewThreadOnBranch: noop,
    onNewThreadInProject: noop,
  };
}

function PhoneThreadsHomeHarness(props: {
  readonly catalogState: WorkspaceState;
  readonly list?: Partial<ComponentProps<typeof HomeScreen>>;
  readonly threads?: ReadonlyArray<EnvironmentThreadShell>;
  readonly onSelectThread?: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => void;
  readonly pullRun?: (signal: AbortSignal) => Promise<PullRefreshOutcome>;
}) {
  const pullRefresh = usePullRefresh(props.pullRun ?? null);
  const workspaceValue = {
    state: initialWorkspaceTabsState("threads"),
    dispatch: noop,
    isTabActive: (tab: string) => tab === "threads",
    bottomClearance: 120,
    bottomSafeArea: 34,
    settingsOpen: false,
    getScrollOffset: () => 0,
    recordScrollOffset: noop,
  };
  return (
    <WorkspaceConnectionStatusProvider>
      <WorkspaceTabsContext value={workspaceValue}>
        <div data-testid="phone-threads-home">
          <ThreadsTabHeader onOpenAccountMenu={noop} />
          <WorkspaceTabHeaderAboveContext value>
            <HomeScreen
              onNewTerminal={noop}
              {...makeHomeProps(props.catalogState, props.threads)}
              {...props.list}
              {...(props.onSelectThread ? { onSelectThread: props.onSelectThread } : {})}
              pullRefresh={pullRefresh}
            />
          </WorkspaceTabHeaderAboveContext>
        </div>
      </WorkspaceTabsContext>
    </WorkspaceConnectionStatusProvider>
  );
}

function countOccurrences(rootEl: Element, text: string): number {
  let count = 0;
  for (const el of rootEl.querySelectorAll("span")) {
    if (el.textContent?.trim() === text) count += 1;
  }
  return count;
}

describe("Phone Threads home sync indicator parity (never two Syncing… indicators)", () => {
  let container: HTMLDivElement;
  let root: Root | null = null;

  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    fixture.terminalStatuses = [];
    fixture.environments = [
      {
        environmentId: ENV_ID,
        environmentLabel: "mac-studio",
        displayUrl: "",
        isRelayManaged: false,
        isEnabled: true,
        connectionState: "connected",
        connectionError: null,
        connectionErrorTraceId: null,
      },
    ];
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root?.unmount());
    resetThreadsTabFilterForTests();
    root = null;
    container.remove();
    vi.useRealTimers();
  });

  const connectionStates: ReadonlyArray<{
    readonly name: string;
    readonly state: WorkspaceState;
    readonly threads?: ReadonlyArray<EnvironmentThreadShell>;
    readonly expectedHeaderLabel: string | null;
    readonly expectedSyncingCount: number;
  }> = [
    {
      name: "connected idle",
      state: makeWorkspaceState(),
      expectedHeaderLabel: null,
      expectedSyncingCount: 0,
    },
    {
      name: "primary connected and syncing shell catch-up",
      state: makeWorkspaceState({
        hasReadyEnvironment: true,
        hasSyncingConnectedEnvironment: true,
        hasPendingShellSnapshot: true,
      }),
      expectedHeaderLabel: "Syncing…",
      expectedSyncingCount: 1,
    },
    {
      name: "primary ready while secondary environment reconnects (stays quiet)",
      state: makeWorkspaceState({
        hasReadyEnvironment: true,
        hasSyncingConnectedEnvironment: false,
        hasPendingShellSnapshot: true,
        hasConnectingEnvironment: true,
        connectingEnvironments: [
          {
            environmentId: EnvironmentId.make("env-secondary"),
            environmentLabel: "Sleeping laptop",
            displayUrl: "",
            isRelayManaged: false,
            isEnabled: true,
            connectionState: "reconnecting",
            connectionError: null,
            connectionErrorTraceId: null,
          },
        ],
      }),
      expectedHeaderLabel: null,
      expectedSyncingCount: 0,
    },
    {
      name: "cached threads shown while initial shell snapshot is pending",
      state: makeWorkspaceState({
        hasReadyEnvironment: false,
        hasLoadedShellSnapshot: true,
        hasPendingShellSnapshot: true,
        hasSyncingConnectedEnvironment: false,
      }),
      expectedHeaderLabel: "Syncing…",
      expectedSyncingCount: 1,
    },
    {
      name: "reconnecting to single machine",
      state: makeWorkspaceState({
        hasReadyEnvironment: false,
        hasConnectingEnvironment: true,
        hasSyncingConnectedEnvironment: false,
        connectionState: "reconnecting",
        connectingEnvironments: [
          {
            environmentId: ENV_ID,
            environmentLabel: "mac-studio",
            displayUrl: "",
            isRelayManaged: false,
            isEnabled: true,
            connectionState: "reconnecting",
            connectionError: null,
            connectionErrorTraceId: null,
          },
        ],
      }),
      expectedHeaderLabel: "Reconnecting to mac-studio",
      expectedSyncingCount: 0,
    },
    {
      name: "reconnecting hub (multiple machines)",
      state: makeWorkspaceState({
        hasReadyEnvironment: false,
        hasConnectingEnvironment: true,
        connectionState: "reconnecting",
        connectingEnvironments: [
          {
            environmentId: ENV_ID,
            environmentLabel: "mac-studio",
            displayUrl: "",
            isRelayManaged: false,
            isEnabled: true,
            connectionState: "reconnecting",
            connectionError: null,
            connectionErrorTraceId: null,
          },
          {
            environmentId: EnvironmentId.make("env-2"),
            environmentLabel: "cc-09",
            displayUrl: "",
            isRelayManaged: false,
            isEnabled: true,
            connectionState: "reconnecting",
            connectionError: null,
            connectionErrorTraceId: null,
          },
        ],
      }),
      expectedHeaderLabel: "Reconnecting hub…",
      expectedSyncingCount: 0,
    },
    {
      name: "offline even with lingering sync flags",
      state: makeWorkspaceState({
        networkStatus: "offline",
        hasReadyEnvironment: false,
        hasSyncingConnectedEnvironment: true,
        hasPendingShellSnapshot: true,
        connectionState: "offline",
      }),
      expectedHeaderLabel: "Offline",
      expectedSyncingCount: 0,
    },
    {
      name: "hub unreachable error",
      state: makeWorkspaceState({
        hasReadyEnvironment: false,
        connectionState: "error",
        connectionError: "Connection refused",
      }),
      expectedHeaderLabel: "Hub unreachable",
      expectedSyncingCount: 0,
    },
    {
      name: "not connected",
      state: makeWorkspaceState({
        hasReadyEnvironment: false,
        hasLoadedShellSnapshot: true,
        connectionState: "available",
      }),
      expectedHeaderLabel: "Not connected",
      expectedSyncingCount: 0,
    },
    {
      name: "empty list while primary syncs",
      state: makeWorkspaceState({
        hasReadyEnvironment: true,
        hasSyncingConnectedEnvironment: true,
        hasPendingShellSnapshot: true,
        hasLoadedShellSnapshot: false,
      }),
      threads: [],
      expectedHeaderLabel: "Syncing…",
      expectedSyncingCount: 1,
    },
  ];

  it("keeps the same filter row mounted above either list, including empty terminals", () => {
    fixture.catalogState = makeWorkspaceState();
    const commits: Array<{ selected: string | null; loading: boolean; hasContent: boolean }> = [];
    const recordCommit = () => {
      commits.push({
        selected: container.querySelector('[data-testid="thread-list-filters"]')?.getAttribute("aria-selected") ?? null,
        loading: container.querySelector('[data-testid="transition-rows"]') !== null,
        hasContent: container.querySelector('[data-testid="thread-row"], [data-testid^="threads-terminal-"], [data-testid="empty-state"]') !== null,
      });
    };
    const render = () => act(() => root!.render(
      <Profiler id="phone" onRender={recordCommit}>
        <PhoneThreadsHomeHarness catalogState={fixture.catalogState} />
      </Profiler>,
    ));
    render();
    const row = container.querySelector<HTMLButtonElement>('[data-testid="thread-list-filters"]')!;
    expect(row.closest('[data-testid="home-list-header"]')).toBeNull();
    expect(container.textContent).toContain("Main thread");
    commits.length = 0;
    act(() => row.click());
    expect(commits[0]).toEqual({ selected: "true", loading: true, hasContent: false });
    expect(container.contains(row)).toBe(true);
    expect(row.getAttribute("aria-selected")).toBe("true");
    expect(row.textContent).toContain("0");
    expect(container.textContent).toContain("No terminals");
    fixture.terminalStatuses = ["starting", "running", "exited"];
    render();
    expect(row.textContent).toContain("2");
    expect(container.querySelectorAll('[data-testid^="threads-terminal-"]')).toHaveLength(3);
    expect(container.textContent).not.toContain("Main thread");
    commits.length = 0;
    act(() => row.click());
    expect(commits[0]).toEqual({ selected: "false", loading: true, hasContent: false });
    expect(container.contains(row)).toBe(true);
    expect(row.getAttribute("aria-selected")).toBe("false");
    expect(container.textContent).toContain("Main thread");
  });

  it.each(connectionStates)(
    "renders at most one connection/sync indicator in state: $name",
    async ({ state, threads, expectedHeaderLabel, expectedSyncingCount }) => {
      fixture.catalogState = state;

      await act(async () => {
        root!.render(<PhoneThreadsHomeHarness catalogState={state} threads={threads} />);
        await Promise.resolve();
      });

      // Advance past both SYNC_STATUS_DELAY_MS (800ms) and QUIET_RESUME_MS (5000ms) + fade-in.
      await act(async () => {
        vi.advanceTimersByTime(SYNC_STATUS_DELAY_MS + 300);
        await Promise.resolve();
      });
      await act(async () => {
        vi.advanceTimersByTime(QUIET_RESUME_MS + 300);
        await Promise.resolve();
      });

      const header = container.querySelector('[data-testid="workspace-tab-header"]')!;
      const listHeader = container.querySelector('[data-testid="home-list-header"]');
      expect(header).not.toBeNull();
      expect(container.querySelectorAll('[data-testid="thread-list-filters"]')).toHaveLength(1);

      // Total "Syncing…" labels on the entire Threads home screen must never exceed 1.
      const totalSyncing = countOccurrences(container, "Syncing…");
      expect(totalSyncing).toBe(expectedSyncingCount);
      expect(totalSyncing).toBeLessThanOrEqual(1);

      // The list header body must never render a second Syncing… chip under the avatar.
      if (listHeader !== null) {
        expect(countOccurrences(listHeader, "Syncing…")).toBe(0);
        expect(listHeader.querySelector('[aria-live="polite"]')).toBeNull();
      }

      // Header pill holds the single workspace connection/sync indicator when applicable.
      if (expectedHeaderLabel === null) {
        expect(header.querySelector('button[aria-label="Syncing…"]')).toBeNull();
        expect(countOccurrences(header, "Syncing…")).toBe(0);
      } else {
        const pill = header.querySelector(`button[aria-label="${expectedHeaderLabel}"]`);
        expect(pill, `expected header pill "${expectedHeaderLabel}"`).not.toBeNull();
      }
    },
  );
});

describe("Phone Threads home list and running bots", () => {
  let container: HTMLDivElement;
  let root: Root | null = null;
  let registry: AtomRegistry.AtomRegistry;
  const shellsAtom = environmentThreadShells.quietThreadShellsAtom as unknown as Atom.Writable<
    ReadonlyArray<EnvironmentThreadShell>
  >;
  const SESSION = ThreadId.make("goat-bot-session:conversation");

  function botCoding(id: string, running: boolean, childOfSession: boolean): EnvironmentThreadShell {
    const base = makeThreadShellFixture({ environmentId: ENV_ID, id: ThreadId.make(id), title: id });
    return {
      ...base,
      ...(childOfSession
        ? { lineage: { ...base.lineage, parentThreadId: SESSION, relationshipToParent: "subagent" as const } }
        : {}),
      source: {
        ...base.source,
        botWorkKind: "coding",
        activeRunId: running ? RunId.make(`run-${id}`) : null,
      },
    };
  }

  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    fixture.catalogState = makeWorkspaceState();
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    registry = AtomRegistry.make();
  });

  afterEach(() => {
    act(() => root?.unmount());
    root = null;
    container.remove();
    vi.useRealTimers();
  });

  const renderHome = (
    threads: ReadonlyArray<EnvironmentThreadShell>,
    onSelectThread?: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => void,
    list: Partial<ComponentProps<typeof HomeScreen>> = {},
  ) =>
    act(() =>
      root!.render(
        <RegistryContext.Provider value={registry}>
          <PhoneThreadsHomeHarness
            catalogState={fixture.catalogState}
            threads={threads}
            list={list}
            {...(onSelectThread ? { onSelectThread } : {})}
          />
        </RegistryContext.Provider>,
      ),
    );
  const foldHeader = () => container.querySelector<HTMLButtonElement>('button[aria-label^="Bots, "]');

  it("limits 1000 idle project threads on Home, grows by 20 and restores the preview", () => {
    const threads = Array.from({ length: 1000 }, (_, index) =>
      makeThreadShellFixture({
        environmentId: ENV_ID,
        projectId: PROJECT_ID,
        id: ThreadId.make(`idle-${index}`),
        title: `Idle ${index}`,
      }),
    );
    const rows = () => container.querySelectorAll('[data-testid="thread-row"]').length;
    const press = (label: string) => {
      const button = [...container.querySelectorAll("button")].find((row) => row.textContent === label);
      expect(button).toBeDefined();
      act(() => button!.click());
    };
    renderHome(threads);
    expect(rows()).toBe(10);
    press("Show more (990)");
    expect(rows()).toBe(30);
    press("Show more (970)");
    expect(rows()).toBe(50);
    press("Show less");
    expect(rows()).toBe(10);
  });

  it("pages every short member once, retries only the failure and keeps search out of browse", async () => {
    const local = { projectId: PROJECT_ID, before: "A10", remaining: 90, totalCount: 100 };
    const remote = { ...local, nodeId: "peer", before: "B10" };
    const first = Promise.withResolvers<ProjectPageAnswer>();
    const load = vi.fn<ConstructorParameters<typeof ProjectCardPager>[0]>()
      .mockImplementationOnce(() => first.promise)
      .mockResolvedValueOnce({ cards: [], pages: [{ ...remote, before: "B30", remaining: 70 }] })
      .mockResolvedValueOnce({ cards: [], pages: [{ ...local, before: "A30", remaining: 70 }] })
      .mockResolvedValue({ cards: [], pages: [] });
    const pager = new ProjectCardPager(load, noop);
    pager.replace([local, remote], undefined, "settled");
    using _pager = vi.spyOn(projectPages, "projectCardPagerFor").mockReturnValue(pager);
    const rows = (prefix: string, count: number) => Array.from({ length: count }, (_, i) => {
      const id = `${prefix}${i + 1}`;
      const qualify = (raw: string) => prefix === "B" ? encodeRemoteMachineThreadId("peer", raw) : raw;
      return makeThreadShellFixture({
        environmentId: ENV_ID,
        projectId: ProjectId.make(qualify(PROJECT_ID)),
        id: ThreadId.make(qualify(id)),
        title: id,
        latestUserMessageAt: new Date(Date.UTC(2026, 1, prefix === "A" ? 16 : 1) - i * 86400000).toISOString(),
        updatedAt: prefix === "B" ? "2026-12-01T00:00:00Z" : "2026-01-01T00:00:00Z",
      });
    });
    const show = (a: number, b: number, searchQuery = "") => renderHome(
      [...rows("A", a), ...rows("B", b)], undefined,
      { searchQuery, environments: [{ environmentId: ENV_ID, label: "Hub", connectionState: "connected" }] },
    );
    const shown = () => [...container.querySelectorAll('[data-testid="thread-row"]')].map(el => el.textContent);
    const button = (label: string) => {
      const el = container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
      if (!el) throw new Error(`Missing ${label}`);
      return el;
    };
    show(10, 10);
    expect(shown()).toEqual(rows("A", 10).map(row => row.title));
    act(() => button("Show more (190)").click());
    expect(button("Loading").disabled).toBe(true);
    expect(load.mock.calls.map(([request]) => request)).toEqual([
      { kind: "next", projectId: PROJECT_ID, before: "A10", sort: "settled" },
      { kind: "next", projectId: PROJECT_ID, before: "B10", nodeId: "peer", sort: "settled" },
    ]);
    await act(async () => first.reject(new Error("offline")));
    show(10, 30);
    await act(async () => button("Load failed · Retry").click());
    expect(load).toHaveBeenCalledTimes(3);
    expect(load.mock.calls[2]).toEqual(load.mock.calls[0]);
    show(30, 30);
    expect(shown()).toHaveLength(30);
    expect(shown()).toContain("A15");
    expect(shown()).not.toContain("B10");
    show(30, 30, "B30");
    expect(load).toHaveBeenLastCalledWith({ kind: "search", query: "B30" });
    expect(shown()).toContain("B30");
    expect(container.textContent).not.toContain("Show less");
    show(31, 30);
    expect(shown()).toHaveLength(30);
    expect(button("Show more (170)")).toBeDefined();
    act(() => button("Show less").click());
    expect(shown()).toHaveLength(10);
    act(() => button("Show more (190)").click());
    expect(shown()).toHaveLength(30);
    expect(load).toHaveBeenCalledTimes(4);
  });

  it("scopes title search to the selected remote project before applying the host limit", async () => {
    const page = { projectId: PROJECT_ID, before: "ten", remaining: 20, totalCount: 30 };
    const remote = { ...page, nodeId: "remote:1" };
    const load = vi.fn<ConstructorParameters<typeof ProjectCardPager>[0]>()
      .mockResolvedValue({ cards: [], pages: [] });
    const pager = new ProjectCardPager(load, noop);
    pager.replace([page, remote, { ...page, nodeId: "another" }], undefined, "settled");
    using _pager = vi.spyOn(projectPages, "projectCardPagerFor").mockReturnValue(pager);
    await act(async () => {
      renderHome([makeThread()], undefined, {
        selectedEnvironmentId: remoteMachineKey(ENV_ID, remote.nodeId),
        searchQuery: "release",
        environments: [{ environmentId: ENV_ID, label: "Hub", connectionState: "connected" }],
      });
    });
    expect(load).toHaveBeenCalledExactlyOnceWith({
      kind: "search", query: "release", scopes: [{ projectId: PROJECT_ID, nodeId: remote.nodeId }],
    });
  });

  it("continues a short title query independently of the project window", async () => {
    const load = vi.fn<ConstructorParameters<typeof ProjectCardPager>[0]>()
      .mockResolvedValueOnce({ cards: [], pages: [{ projectId: null, before: "hit20", remaining: 1, totalCount: 21 }] })
      .mockResolvedValueOnce({ cards: [], pages: [] });
    const pager = new ProjectCardPager(load, noop);
    pager.replace([{ projectId: PROJECT_ID, before: "ten", remaining: 990, totalCount: 1000 }]);
    using _pager = vi.spyOn(projectPages, "projectCardPagerFor").mockReturnValue(pager);
    await act(async () => {
      renderHome([makeThread()], undefined, {
        searchQuery: "Ma", environments: [{ environmentId: ENV_ID, label: "Hub", connectionState: "connected" }],
      });
    });
    const more = container.querySelector<HTMLButtonElement>('button[aria-label="Show more (1)"]');
    expect(more).toBeTruthy();
    await act(async () => more!.click());
    expect(load).toHaveBeenLastCalledWith({ kind: "search", query: "Ma", before: "hit20" });
    expect(pager.getSnapshot()[0]?.before).toBe("ten");
    expect(container.textContent).not.toContain("Show more");
  });

  it("requests only the selected machine, even with identical project ids", async () => {
    const page = { projectId: PROJECT_ID, before: "ten", remaining: 20, totalCount: 30 };
    const remote = { ...page, nodeId: "remote:1" };
    const load = vi.fn(async () => ({
      cards: [], pages: [{ ...remote, remaining: 0, before: null }],
    }));
    const pager = new ProjectCardPager(load, noop);
    pager.replace([page, remote, { ...page, nodeId: "another" }], undefined, "settled");
    using _pager = vi.spyOn(projectPages, "projectCardPagerFor").mockReturnValue(pager);
    const thread = makeThreadShellFixture({
      environmentId: ENV_ID,
      projectId: ProjectId.make(encodeRemoteMachineThreadId(remote.nodeId, PROJECT_ID)),
      id: ThreadId.make(encodeRemoteMachineThreadId(remote.nodeId, "t")),
      title: "Remote",
    });
    renderHome([makeThread(), thread], undefined, {
      selectedEnvironmentId: remoteMachineKey(ENV_ID, remote.nodeId),
      environments: [{ environmentId: ENV_ID, label: "Hub", connectionState: "connected" }],
    });
    expect(container.textContent).not.toContain("Main thread");
    expect(container.textContent).toContain("Remote");
    const more = container.querySelector<HTMLButtonElement>('button[aria-label="Show more (20)"]');
    expect(more).not.toBeNull();
    await act(async () => more!.click());
    expect(load).toHaveBeenCalledExactlyOnceWith({
      kind: "next", nodeId: remote.nodeId, projectId: PROJECT_ID, sort: "settled", before: "ten",
    });
    expect(container.textContent).not.toContain("Show more");
    expect(container.textContent).toContain("Show less");
  });

  it("waits for coverage before looking up a selected peer thread and retries title search independently", async () => {
    const load = vi.fn<ConstructorParameters<typeof ProjectCardPager>[0]>()
      .mockResolvedValueOnce({ cards: [], pages: [] })
      .mockRejectedValueOnce(new Error("search unavailable"))
      .mockResolvedValueOnce({ cards: [], pages: [] });
    const pager = new ProjectCardPager(load, noop);
    using _pager = vi.spyOn(projectPages, "projectCardPagerFor").mockReturnValue(pager);
    const selection = {
      selectedThreadKey: `${ENV_ID}:${encodeRemoteMachineThreadId("peer", "deep")}`,
      selectedPullRequestKey: null,
      presented: true,
    };
    const show = (searchQuery: string) => act(async () => root!.render(
      <RegistryContext.Provider value={registry}>
        <NativePrimaryColumnContext value={selection}>
          <PhoneThreadsHomeHarness
            catalogState={fixture.catalogState}
            list={{
              searchQuery,
              environments: [{ environmentId: ENV_ID, label: "Hub", connectionState: "connected" }],
            }}
          />
        </NativePrimaryColumnContext>
      </RegistryContext.Provider>,
    ));
    await show("");
    expect(load).not.toHaveBeenCalled();
    const page = { projectId: PROJECT_ID, nodeId: "peer", before: "ten", remaining: 30, totalCount: 40 };
    await act(async () => pager.replace([page], undefined, "settled"));
    expect(load).toHaveBeenCalledExactlyOnceWith({ kind: "lookup", nodeId: "peer", threadIds: ["deep"] });
    await show("needle");
    const retry = container.querySelector<HTMLButtonElement>('button[aria-label="Load failed · Retry"]');
    expect(retry).not.toBeNull();
    await act(async () => retry!.click());
    expect(load.mock.calls.slice(1)).toEqual([
      [{ kind: "search", query: "needle" }],
      [{ kind: "search", query: "needle" }],
    ]);
    expect(container.textContent).not.toContain("Load failed");
    expect(pager.getSnapshot()).toMatchObject([page]);
  });

  it("shows one folded line in the list header while a bot runs coding", () => {
    act(() => registry.set(shellsAtom, [botCoding("bot-coding", true, false)]));
    renderHome([makeThread()]);
    const listHeader = container.querySelector('[data-testid="home-list-header"]')!;
    expect(listHeader.textContent).toContain("Bots · 1 running");
    expect(container.querySelector('button[aria-label="bot-coding, GOAT, running"]')).toBeNull();
  });

  // Owner report 2026-12-10 (phone Threads screenshot): "Other machines" sat above Priority. Priority stays first;
  // other machines' live rows follow the list.
  it("lists other machines' live rows after the threads, never in the header above Priority", () => {
    renderHome([makeThread()]);
    const header = container.querySelector('[data-testid="home-list-header"]')!;
    const footer = container.querySelector('[data-testid="home-list-footer"]')!;
    expect(header.querySelector('[data-testid="live-heads-probe"]')).toBeNull();
    expect(footer.querySelector('[data-testid="live-heads-probe"]')).not.toBeNull();
  });

  it("shows the fold on an empty Threads home when the only running coding is a bot's child", () => {
    const child = botCoding("bot-child", true, true);
    const onSelectThread = vi.fn();
    act(() => registry.set(shellsAtom, [child]));
    // The navigation list leaves subagent children out, so Home has no row to list.
    renderHome([], onSelectThread);
    expect(container.querySelector('[data-testid="empty-state"]')).not.toBeNull();
    expect(foldHeader()?.getAttribute("aria-label")).toBe("Bots, 1 running");

    act(() => foldHeader()?.click());
    act(() => container.querySelector<HTMLButtonElement>('button[aria-label="bot-child, GOAT, running"]')?.click());
    expect(onSelectThread).toHaveBeenCalledWith(child);

    act(() => registry.set(shellsAtom, [botCoding("bot-child", false, true)]));
    act(() => vi.advanceTimersByTime(2500));
    expect(foldHeader()).toBeNull();
    expect(container.textContent).not.toContain("Bots ·");
    expect(onSelectThread).toHaveBeenCalledTimes(1);
  });
});

// A person pulls the thread list down to check the connected machines now. The spinner shows
// for that pull only, stays until the check ends (at least a short beat), and background sync
// keeps using the header indicator instead.
describe("Pull to refresh on the phone Threads home", () => {
  let container: HTMLDivElement;
  let root: Root | null = null;

  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root?.unmount());
    root = null;
    container.remove();
    vi.useRealTimers();
  });

  const spinner = () => container.querySelector('[data-testid="home-refresh-control"] [role="progressbar"]');
  const pull = () =>
    act(() =>
      container
        .querySelector<HTMLButtonElement>('[data-testid="home-refresh-control"] button')!
        .click(),
    );

  it("shows the spinner while the pull checks and hides it once the check ends", async () => {
    fixture.catalogState = makeWorkspaceState();
    let finish!: (outcome: PullRefreshOutcome) => void;
    const pullRun = vi.fn(() => new Promise<PullRefreshOutcome>((resolve) => (finish = resolve)));
    act(() => root!.render(<PhoneThreadsHomeHarness catalogState={fixture.catalogState} pullRun={pullRun} />));
    expect(container.querySelector('[data-testid="home-refresh-control"]')).not.toBeNull();
    expect(spinner()).toBeNull();

    pull();
    expect(spinner()?.textContent).toBe("Refreshing");
    // A second pull while the first runs joins it.
    pull();
    expect(pullRun).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(spinner()).not.toBeNull();

    await act(async () => {
      finish("live");
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(spinner()).toBeNull();
    // The rows stay on screen throughout.
    expect(container.textContent).toContain("Main thread");
  });

  it("keeps an instant answer on screen briefly so the spinner is seen to finish", async () => {
    fixture.catalogState = makeWorkspaceState();
    act(() =>
      root!.render(
        <PhoneThreadsHomeHarness
          catalogState={fixture.catalogState}
          pullRun={() => Promise.resolve("live")}
        />,
      ),
    );
    pull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(spinner()).not.toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(spinner()).toBeNull();
  });

  it("never shows the pull spinner for background sync", async () => {
    fixture.catalogState = makeWorkspaceState({
      hasReadyEnvironment: true,
      hasSyncingConnectedEnvironment: true,
      hasPendingShellSnapshot: true,
    });
    act(() =>
      root!.render(
        <PhoneThreadsHomeHarness
          catalogState={fixture.catalogState}
          pullRun={() => Promise.resolve("live")}
        />,
      ),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(SYNC_STATUS_DELAY_MS + QUIET_RESUME_MS + 600);
    });
    const header = container.querySelector('[data-testid="workspace-tab-header"]')!;
    expect(header.querySelector('button[aria-label="Syncing…"]')).not.toBeNull();
    expect(spinner()).toBeNull();
  });
});
