// @vitest-environment jsdom
import {
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  USAGE_CONTRACT_VERSION,
  type ServerProvider,
  type UsageSummary,
} from "@goat2/contracts";
import { makeWindow } from "@goat2/shared/usageFormat";
import { mergeUsage } from "@goat2/shared/usageMerge";
import { Profiler, act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { Goat2ScopedUsageLedgerResult } from "@goat2/client-runtime/goat2/usage-ledger";
import type { EnvironmentUsageStatus, UsageView } from "../../state/usage";
import {
  notReporting,
  reporting,
  scopedLedger,
  shiftDay,
  snapshotOf,
} from "./ledger/ledgerFixtures.test-support";
import { GOAT2_SNAPSHOT_PRICING_SOURCE } from "./snapshotUsage";

const ENV_ID = EnvironmentId.make("env-machine-1");

interface MockPresentation {
  readonly entry: {
    readonly target: {
      readonly _tag: string;
      readonly label: string;
    };
  };
  readonly serverConfig: {
    readonly providers: readonly ServerProvider[];
  } | null;
}

const mockState = vi.hoisted(() => ({
  header: [] as { label: string; onPress: () => void }[],
  korean: false,
  snapshots: [] as unknown[],
  feeds: new Map<string, unknown>(),
  tabParam: undefined as string | undefined,
  fleetVisible: false,
  presentations: new Map<EnvironmentId, MockPresentation>(),
  usageView: null as UsageView | null,
  limitsNow: Date.parse("2026-12-01T16:00:00.000Z"),
  presentationsAtom: { key: "presentationsAtom" },
  presentationsWithProvidersAtom: { key: "presentationsWithProvidersAtom" },
  scopedReads: [] as Array<{ readonly environmentId: string; readonly input: unknown }>,
  scopedAnswer: (_input: unknown): Goat2ScopedUsageLedgerResult => ({ status: "unsupported" }),
}));

vi.mock("@goat2/client/fleet-interest", () => ({
  getMobileFleetSnapshots: () => mockState.snapshots,
  subscribeMobileFleetSnapshots: () => () => {},
}));
vi.mock("../../state/fleetUsage", () => ({ useFleetUsageReadings: () => mockState.feeds }));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children, className }: { children?: ReactNode; className?: string }) => <div className={className}>{children}</div>,
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
    accessibilityRole,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    accessibilityRole?: string;
  }) => (
    <button
      type="button"
      role={accessibilityRole}
      aria-label={accessibilityLabel}
      onClick={onPress}
    >
      {children}
    </button>
  ),
  RefreshControl: () => null,
  Linking: {},
}));

vi.mock("react-native-reanimated", () => {
  const FadeInChain = {
    delay: () => FadeInChain,
    duration: () => FadeInChain,
    reduceMotion: () => FadeInChain,
  };
  return {
    default: {
      View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    },
    FadeIn: FadeInChain,
    ReduceMotion: { System: "system" },
  };
});

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ navigate: vi.fn() }),
  useRoute: () => ({ params: { tab: mockState.tabParam } }),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => {
    if (atom === mockState.presentationsAtom || atom === mockState.presentationsWithProvidersAtom) {
      return mockState.presentations;
    }
    return new Map();
  },
}));

vi.mock("../../state/presentation", () => ({
  environmentPresentations: {
    presentationsAtom: mockState.presentationsAtom,
    presentationsWithProvidersAtom: mockState.presentationsWithProvidersAtom,
  },
}));

vi.mock("../../state/usage", () => ({
  useUsage: () => {
    if (!mockState.usageView) {
      throw new Error("mockState.usageView must be configured before rendering");
    }
    return mockState.usageView;
  },
}));

vi.mock("../../state/scopedUsageLedger", () => ({
  useScopedUsageLedgerReader: () => async (environmentId: string, input: unknown) => {
    mockState.scopedReads.push({ environmentId, input });
    return mockState.scopedAnswer(input);
  },
}));

vi.mock("../../state/server", () => ({
  serverEnvironment: {
    updateSettings: {},
  },
}));

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => ({ _tag: "Success" })),
}));

vi.mock("../../lib/appState", () => ({
  useReduceMotionEnabled: () => false,
  useAppActive: () => true,
}));

vi.mock("../../lib/openExternalUrl", () => ({
  tryOpenExternalUrl: vi.fn(async () => true),
}));

vi.mock("../../lib/clock", () => ({
  useNowMinuteMs: () => mockState.limitsNow,
}));

vi.mock("../../lib/providerClients", () => ({
  getProviderClient: () => undefined,
}));

vi.mock("../../components/ui/Button", () => ({
  Button: ({ label, onPress }: { label: string; onPress?: () => void }) => (
    <button type="button" onClick={onPress}>
      {label}
    </button>
  ),
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="activity-indicator" />,
}));

vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, numberOfLines }: { children?: ReactNode; numberOfLines?: number }) => <span data-lines={numberOfLines}>{children}</span>,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../../components/ui/Menu", () => ({
  // Each action is a button named "menu:<id>" with no text, so the screen's own text stays as rendered.
  Menu: ({
    children,
    actions,
    onPressAction,
  }: {
    children?: ReactNode;
    actions?: ReadonlyArray<{ readonly id: string }>;
    onPressAction?: (event: { nativeEvent: { event: string } }) => void;
  }) => (
    <div>
      {children}
      {actions?.map((action) => (
        <button
          key={action.id}
          type="button"
          aria-label={`menu:${action.id}`}
          onClick={() => onPressAction?.({ nativeEvent: { event: action.id } })}
        />
      ))}
    </div>
  ),
}));

vi.mock("../../components/ProviderIcon", () => ({
  ProviderIcon: () => null,
}));

vi.mock("../../components/ui/SegmentedControl", () => ({
  SegmentedControl: <Value extends string | number>(props: {
    readonly options: ReadonlyArray<{
      readonly value: Value;
      readonly label: string;
      readonly accessibilityLabel?: string;
    }>;
    readonly selected: Value;
    readonly onSelect: (value: Value) => void;
    readonly role?: string;
  }) => (
    <div data-testid="segmented-control">
      {props.options.map((option) => (
        <button
          key={`${typeof option.value}:${option.value}`}
          type="button"
          role={props.role ?? "button"}
          aria-selected={option.value === props.selected}
          aria-label={option.accessibilityLabel ?? option.label}
          onClick={() => props.onSelect(option.value)}
        >
          {option.label}
        </button>
      ))}
    </div>
  ),
}));

vi.mock("../settings/components/SettingsScreen", () => ({
  SettingsScreen: ({ title, trailing, children }: { title: string; trailing?: ReactNode; children?: ReactNode }) => (
    <div>
      <h1>{title}</h1>{trailing}
      {children}
    </div>
  ),
}));

vi.mock("../settings/components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { title?: string; children?: ReactNode }) => (
    <section data-section={title}>
      {title ? <h2>{title}</h2> : null}
      {children}
    </section>
  ),
}));

vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: ({ options }: { options: {
    unstable_headerRightItems: () => { menu: { items: typeof mockState.header } }[];
  } }) => {
    mockState.header = options.unstable_headerRightItems()[0]?.menu.items ?? [];
    return null;
  },
}));

vi.mock("../layout/native-glass-header-items", () => ({
  withNativeGlassHeaderItem: (item: unknown) => item,
}));

vi.mock("./ChatGptUsageSummary", () => ({
  ChatGptUsageSummary: () => null,
}));

vi.mock("./UsageDailyChart", async (importOriginal) => {
  const { UsageDailyChart } = await importOriginal<typeof import("./UsageDailyChart")>();
  return { UsageDailyChart: (props: import("./UsageDailyChart").UsageDailyChartProps) => (
    <div
      data-testid="usage-daily-chart"
      data-kind={props.kind ?? "bar"}
      data-columns={props.days.length}
      data-first={props.days[0]}
    ><UsageDailyChart {...props} /></div>
  ) };
});

vi.mock("./UsageTokenHeatmap", () => ({
  UsageTokenHeatmap: (props: { readonly heatmap: { readonly activeDays: number; readonly weeks: number } }) => (
    <div
      data-testid="usage-token-heatmap"
      data-active-days={props.heatmap.activeDays}
      data-weeks={props.heatmap.weeks}
    />
  ),
}));

vi.mock("./UsageRouteSections", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./UsageRouteSections")>()),
  // The Reanimated Babel plugin injects a native require for ShareBar's `segment.value` in Node.
  CostSection: () => null,
}));

vi.mock("./UsageLimitsSection", () => ({
  useRefreshLimits: () => ({
    now: mockState.limitsNow,
    refreshing: false,
    failedLabels: [],
    refresh: vi.fn(async () => {}),
    refreshAfterEnable: vi.fn(async () => {}),
  }),
  ResetCredits: () => null,
}));

vi.mock("./usageProviders", () => ({
  PROVIDER_ORDER: ["codex", "claude"],
  PROVIDER_LABEL: {
    claude: "Claude",
    codex: "Codex",
    grok: "Grok",
    cursor: "Cursor",
    opencode: "OpenCode",
    antigravity: "Antigravity",
    pi: "Pi",
    omo: "Omo",
    muse: "Muse",
  },
  usageProviderKind: (driver: string) =>
    driver === "codex" ? "codex" : driver === "claudeAgent" ? "claude" : null,
  useProviderColors: () => ({
    claude: "#d97706",
    codex: "#0ea5e9",
    grok: "#64748b",
    cursor: "#22c55e",
    opencode: "#a855f7",
    antigravity: "#ec4899",
    pi: "#14b8a6",
    omo: "#eab308",
    muse: "#6366f1",
  }),
  useUsageMixColors: () => ({
    input: "#0ea5e9",
    cacheRead: "#22c55e",
    cacheWrite: "#f59e0b",
    output: "#a855f7",
    other: "#64748b",
    standard: "#0ea5e9",
    fast: "#f59e0b",
    ultrafast: "#ef4444",
  }),
}));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    mockState.korean && source === "{percent}% left" ? `${vars?.percent}% 남음` : vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));

vi.mock("./useFleetTabVisible", () => ({
  useFleetTabVisible: () => mockState.fleetVisible,
}));

import { UsageRouteScreen } from "./UsageRouteScreen";

function makeCodexProviderWithLimits(): ServerProvider {
  return {
    instanceId: ProviderInstanceId.make("codex"),
    driver: ProviderDriverKind.make("codex"),
    enabled: true,
    installed: true,
    version: "0.1.0",
    status: "ready",
    auth: {
      status: "authenticated",
      type: "chatgpt",
      label: "ChatGPT",
    },
    checkedAt: "2026-12-01T16:00:00.000Z",
    models: [],
    slashCommands: [],
    skills: [],
    usageLimits: {
      checkedAt: "2026-12-01T16:00:00.000Z",
      windows: [
        {
          id: "five-hour",
          kind: "session",
          label: "5-hour",
          usedPercent: 28,
          windowDurationMins: 300,
          resetsAt: "2026-12-01T19:00:00.000Z",
        },
      ],
    },
  };
}

function makeUsageSummary(pricingSource: string): UsageSummary {
  const window = makeWindow(30);
  return {
    contractVersion: USAGE_CONTRACT_VERSION,
    readAt: "2026-12-01T16:00:00.000Z",
    timeZone: window.timeZone,
    sinceDay: window.sinceDay,
    untilDay: window.untilDay,
    buckets: [
      {
        day: window.untilDay,
        provider: "codex",
        model: "gpt-5.4",
        totals: {
          uncachedInputTokens: 60_000,
          cachedInputTokens: 40_000,
          cacheCreationTokens: 0,
          outputTokens: 20_000,
          reasoningTokens: 5_000,
        },
        costUsd: 1.25,
        cacheSavingsUsd: 0.5,
        categoryCostUsd: {
          input: 0.5,
          cacheRead: 0.15,
          cacheWrite: 0,
          output: 0.6,
        },
        costSource: "modelPriced",
        records: 4,
        unpricedRecords: 0,
        unpricedTokens: 0,
        sessions: 2,
      },
    ],
    sources: [
      {
        fingerprint: {
          hostId: "host-1",
          provider: "codex",
          resolvedHomePath: "/home/user/.codex",
          volumeId: "dev:1",
        },
        status: "ok",
        scannedFiles: 2,
        skippedFiles: 0,
        malformedRecords: 0,
        distinctSessions: 2,
        message: null,
      },
    ],
    pricing: {
      status: "fresh",
      source: pricingSource,
      fetchedAt: "2026-12-01T16:00:00.000Z",
      knownModels: 1,
    },
    scanDurationMs: 12,
  };
}

function makeUsageView(options: {
  readonly summary: UsageSummary | null;
  readonly isPending?: boolean;
}): UsageView {
  const environment: EnvironmentUsageStatus = {
    environmentId: ENV_ID,
    label: "Mac Studio",
    isPending: options.isPending ?? false,
    isConnected: true,
    canReadDiagnostics: true,
    error: null,
    summary: options.summary,
    needsCursorKeychainAccess: false,
  };
  const merged = mergeUsage(
    options.summary === null
      ? []
      : [{ environmentId: ENV_ID, label: "Mac Studio", summary: options.summary }],
    USAGE_CONTRACT_VERSION,
  );
  return {
    merged,
    environments: [environment],
    selectedEnvironments: [environment],
    isPending: options.isPending ?? false,
    isPartial: false,
    refresh: vi.fn(async () => {}),
  };
}

function makeFilteredPeriodSummary(): UsageSummary {
  const summary = makeUsageSummary("goat2:usage-ledger");
  const { day: _day, ...periodModel } = summary.buckets[0]!;
  return {
    ...summary,
    buckets: [],
    periodModels: [periodModel],
    modelFilter: { include: [{ provider: "codex", model: "gpt-5.4" }] },
    sources: summary.sources.map((source) => ({
      ...source,
      status: "partial" as const,
      message: "Daily breakdown for this usage is not available from the host usage ledger.",
    })),
  };
}

function renderScreen(onCommit?: (host: HTMLDivElement) => void) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => {
    root.render(<Profiler id="usage" onRender={() => onCommit?.(container)}><UsageRouteScreen /></Profiler>);
  });
  return {
    container,
    cleanup() {
      act(() => {
        root.unmount();
      });
      vi.unstubAllGlobals();
    },
  };
}

function findButton(container: HTMLElement, label: string): HTMLButtonElement | undefined {
  return Array.from(container.querySelectorAll("button")).find(
    (button) => button.textContent?.trim() === label,
  );
}

describe("UsageRouteScreen", () => {
  beforeEach(() => {
    mockState.scopedReads = [];
    mockState.scopedAnswer = () => ({ status: "unsupported" });
    mockState.tabParam = undefined;
    mockState.fleetVisible = false;
    mockState.presentations = new Map([
      [
        ENV_ID,
        {
          entry: {
            target: {
              _tag: "Goat2PenConnectionTarget",
              label: "Mac Studio",
            },
          },
          serverConfig: {
            providers: [makeCodexProviderWithLimits()],
          },
        },
      ],
    ]);
    mockState.usageView = makeUsageView({
      summary: makeUsageSummary(GOAT2_SNAPSHOT_PRICING_SOURCE),
    });
  });

  it("opens a populated iOS token chart from Remaining", () => {
    mockState.usageView = makeUsageView({ summary: makeUsageSummary("goat2:usage-ledger") });
    const commits: boolean[] = [];
    const view = renderScreen((host) => {
      if (findButton(host, "Tokens & cost")?.getAttribute("aria-selected") === "true") {
        commits.push(Boolean(host.querySelector('[data-testid="usage-daily-chart"]')));
      }
    });
    try {
      act(() => findButton(view.container, "Tokens & cost")?.click());
      expect(commits[0]).toBe(false);
      expect(commits.at(-1)).toBe(true);
      expect(view.container.querySelector('[data-testid="usage-daily-chart"] button')).not.toBeNull();
    } finally {
      view.cleanup();
    }
  });

  it.each([false, true])("keeps quota text atomic and labels distinguishable at phone width (ko=%s)", (ko) => {
    mockState.korean = ko;
    const provider = makeCodexProviderWithLimits();
    const window = { ...provider.usageLimits!.windows[0]!, label: "Claude and GPT models · 5-hour",
      usedPercent: 0, resetsAt: new Date(mockState.limitsNow + 289 * 60_000).toISOString() };
    mockState.presentations.set(ENV_ID, {
      entry: { target: { _tag: "Goat2PenConnectionTarget", label: "Hub" } },
      serverConfig: { providers: [{ ...provider, auth: { ...provider.auth, email: ko ? "b•••@example.com" : "billing@example.com" },
        usageLimits: { ...provider.usageLimits!, windows: [window] } }] },
    });
    const view = renderScreen();
    view.container.style.width = "390px";
    try {
      expect(view.container.textContent).toContain("b•••@example.com");
      expect(view.container.innerHTML).not.toContain("billing@example.com");
      const texts = Array.from(view.container.querySelectorAll("span"));
      for (const value of [window.label, ko ? "100% 남음" : "100% left", "↻ 4h 49m"]) {
        const cell = texts.find((node) => node.textContent === value);
        expect(cell?.dataset.lines, value).toBe("1");
        expect(view.container.textContent?.split(value)).toHaveLength(2);
      }
      expect(view.container.querySelector(".w-full.overflow-hidden")).not.toBeNull();
    } finally {
      mockState.korean = false;
      view.cleanup();
    }
  });

  it("shows Pen peers without additional phone pairings and routes the selected peer through its hub", async () => {
    const peers = ["mini", "studio", "quiet"].map((name) => ({ nodeId: name, name: name.toUpperCase() }));
    mockState.snapshots = [{ environmentId: ENV_ID, localNodeId: "hub",
      machines: peers.map((machine) => ({ status: { machine, state: "online" } })) }];
    mockState.feeds.set(ENV_ID, new Map(peers.slice(0, 2).map((machine) => [machine.nodeId, {
      machine, state: "online", providers: [{ instanceId: "codex", driver: "codex",
        usage: { providerInstanceId: "codex", checkedAt: new Date(mockState.limitsNow).toISOString(),
          accountKey: "same-key", accountLabel: "p•••@example.com",
          windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 19 }] } }],
    }])));
    mockState.tabParam = "limits";
    const view = renderScreen();
    try {
      expect(findButton(view.container, "Fleet")).toBeDefined();
      expect(view.container.textContent).toContain("QUIET");
      expect(view.container.textContent?.split("81% left")).toHaveLength(3);
      expect(view.container.textContent?.split("p•••@example.com")).toHaveLength(3);
      const mini = mockState.header.find((item) => item.label === "MINI");
      expect(mini).toBeDefined();
      act(() => mini?.onPress());
      expect(view.container.textContent).toContain("MINI");
      expect(view.container.textContent).not.toContain("STUDIO");
      expect(view.container.textContent).not.toContain("72% left");
      act(() => findButton(view.container, "Tokens & cost")?.click());
      await settle();
      expect(mockState.scopedReads.at(-1)).toEqual({ environmentId: ENV_ID, input: { target: { machine: peers[0] } } });
      clickLabel(view.container, "menu:machine:quiet");
      await settle();
      expect(mockState.scopedReads.at(-1)?.input).toEqual({ target: { machine: peers[2] } });
      const fleet = mockState.header.find((item) => item.label === "All machines");
      expect(fleet).toBeDefined();
      act(() => fleet?.onPress());
      await settle();
      expect(mockState.scopedReads.at(-1)?.input).toEqual({ target: { fleet: true } });
      clickLabel(view.container, "menu:all");
      expect(view.container.textContent).toContain("Live thread snapshots");
    } finally {
      mockState.snapshots = [];
      mockState.feeds.clear();
      view.cleanup();
    }
  });

  it("opens on Remaining by default when Fleet is hidden and renders Codex limits", () => {
    const view = renderScreen();
    try {
      const tabButtons = Array.from(view.container.querySelectorAll('button[role="tab"]'));
      expect(tabButtons.map((button) => button.textContent?.trim())).toEqual([
        "Remaining",
        "Tokens & cost",
      ]);
      expect(tabButtons[0]?.getAttribute("aria-selected")).toBe("true");

      expect(view.container.textContent).toContain("Codex");
      expect(view.container.textContent).toContain("5-hour");
      expect(view.container.textContent).toContain("72% left");
    } finally {
      view.cleanup();
    }
  });

  it("hides period picker and ChartCard on Tokens & cost for GOAT 2 thread snapshots", () => {
    const view = renderScreen();
    try {
      const tokensCostTab = findButton(view.container, "Tokens & cost");
      expect(tokensCostTab).toBeDefined();
      act(() => {
        tokensCostTab?.click();
      });

      expect(view.container.textContent).toContain("Live thread snapshots");
      expect(findButton(view.container, "1D")).toBeUndefined();
      expect(findButton(view.container, "7D")).toBeUndefined();
      expect(findButton(view.container, "30D")).toBeUndefined();
      expect(findButton(view.container, "All")).toBeUndefined();

      expect(view.container.querySelector('[data-testid="usage-daily-chart"]')).toBeNull();
      expect(view.container.textContent).not.toContain("Raw token cost");
      expect(view.container.textContent).not.toContain("No activity in this window.");

      const tokensButton = findButton(view.container, "Tokens");
      const costButton = findButton(view.container, "Cost");
      expect(tokensButton?.getAttribute("aria-selected")).toBe("true");
      expect(costButton?.getAttribute("aria-selected")).toBe("false");

      expect(view.container.textContent).toContain("Providers");
      expect(view.container.textContent).toContain("Totals");
      expect(view.container.textContent).toContain("Across 2 threads");
      expect(view.container.textContent).not.toContain("per active day");
      expect(view.container.textContent).toContain("By model");
      expect(view.container.textContent).toContain("gpt-5.4");

      act(() => {
        costButton?.click();
      });
      expect(costButton?.getAttribute("aria-selected")).toBe("true");
      expect(view.container.textContent).not.toContain("Raw token cost");
    } finally {
      view.cleanup();
    }
  });

  it("shows Reading threads… and hides period picker while a GOAT 2 connection is pending", () => {
    mockState.tabParam = "usage";
    mockState.usageView = makeUsageView({ summary: null, isPending: true });

    const view = renderScreen();
    try {
      expect(view.container.textContent).toContain("Reading threads…");
      expect(view.container.textContent).not.toContain("Scanning provider transcripts…");
      expect(view.container.textContent).toContain("Live thread snapshots");
      expect(findButton(view.container, "30D")).toBeUndefined();
    } finally {
      view.cleanup();
    }
  });

  it("keeps period picker, ChartCard, and v1 copy for bundled transcript summaries", () => {
    mockState.tabParam = "usage";
    mockState.presentations = new Map([
      [
        ENV_ID,
        {
          entry: {
            target: {
              _tag: "ServerConnectionTarget",
              label: "Mac Studio",
            },
          },
          serverConfig: { providers: [] },
        },
      ],
    ]);
    mockState.usageView = makeUsageView({ summary: makeUsageSummary("bundled") });

    const view = renderScreen();
    try {
      expect(findButton(view.container, "1D")).toBeDefined();
      expect(findButton(view.container, "7D")).toBeDefined();
      expect(findButton(view.container, "30D")).toBeDefined();
      expect(findButton(view.container, "All")).toBeDefined();
      expect(view.container.textContent).not.toContain("Live thread snapshots");

      expect(view.container.querySelector('[data-testid="usage-daily-chart"]')).not.toBeNull();
      expect(view.container.textContent).toContain("per active day");

      const costButton = findButton(view.container, "Cost");
      expect(costButton).toBeDefined();
      act(() => {
        costButton?.click();
      });
      expect(view.container.textContent).toContain("Raw token cost");
    } finally {
      view.cleanup();
    }
  });

  it("renders 1D, 7D, 30D and All ranges, opens on 7D bars and switches 30D and All to the heatmap", () => {
    mockState.tabParam = "usage";
    mockState.usageView = makeUsageView({ summary: makeUsageSummary("goat2:usage-ledger") });

    const view = renderScreen();
    try {
      const btn1d = findButton(view.container, "1D");
      const btn7d = findButton(view.container, "7D");
      const btn30d = findButton(view.container, "30D");
      const btnAll = findButton(view.container, "All");
      expect(btn1d).toBeDefined();
      expect(btn30d).toBeDefined();
      expect(btnAll).toBeDefined();
      expect(btn7d?.getAttribute("aria-selected")).toBe("true");
      const chart = view.container.querySelector('[data-testid="usage-daily-chart"]');
      expect(chart?.getAttribute("data-kind")).toBe("bar");
      expect(chart?.getAttribute("data-columns")).toBe("7");
      expect(view.container.textContent).not.toContain("Live thread snapshots");

      act(() => {
        findButton(view.container, "Line")?.click();
      });
      expect(
        view.container.querySelector('[data-testid="usage-daily-chart"]')?.getAttribute("data-kind"),
      ).toBe("line");

      act(() => {
        btn30d?.click();
      });
      expect(findButton(view.container, "30D")?.getAttribute("aria-selected")).toBe("true");
      const heatmap = view.container.querySelector('[data-testid="usage-token-heatmap"]');
      expect(heatmap?.getAttribute("data-active-days")).toBe("1");
      expect(view.container.querySelector('[data-testid="usage-daily-chart"]')).toBeNull();

      act(() => {
        findButton(view.container, "All")?.click();
      });
      expect(
        Number(view.container.querySelector('[data-testid="usage-token-heatmap"]')?.getAttribute("data-weeks")),
      ).toBeGreaterThanOrEqual(53);

      // Line on a long range leaves the calendar for the chart, as on the web page.
      act(() => {
        findButton(view.container, "Bar")?.click();
      });
      expect(view.container.querySelector('[data-testid="usage-token-heatmap"]')).toBeNull();
      expect(view.container.querySelector('[data-testid="usage-daily-chart"]')).not.toBeNull();

      act(() => {
        findButton(view.container, "1D")?.click();
      });
      expect(findButton(view.container, "1D")?.getAttribute("aria-selected")).toBe("true");
    } finally {
      view.cleanup();
    }
  });

  it("shows the filtered model period total instead of an empty daily chart", () => {
    mockState.tabParam = "usage";
    mockState.usageView = makeUsageView({ summary: makeFilteredPeriodSummary() });
    const view = renderScreen();
    try {
      expect(view.container.querySelectorAll('[data-testid="usage-daily-chart"]')).toHaveLength(0);
      expect(view.container.textContent).toContain(
        "Daily usage by model isn't available yet. This shows the total for the period.",
      );
      expect(view.container.textContent).toContain("gpt-5.4, 7d");
      expect(view.container.textContent).toContain("120K tokens");
      expect(view.container.textContent).toContain("$1.25");
      expect(view.container.textContent).not.toContain("No activity in this window.");
      expect(view.container.textContent).not.toContain("0 per active day");
    } finally {
      view.cleanup();
    }
  });

  it("shows a filtered period total when the source message changes", () => {
    mockState.tabParam = "usage";
    const summary = makeFilteredPeriodSummary();
    mockState.usageView = makeUsageView({
      summary: {
        ...summary,
        sources: summary.sources.map((source) => ({ ...source, message: "Different wording." })),
      },
    });
    const view = renderScreen();
    try {
      expect(view.container.textContent).toContain("gpt-5.4, 7d");
      expect(view.container.textContent).toContain("120K tokens");
      expect(view.container.textContent).not.toContain("No activity in this window.");
    } finally {
      view.cleanup();
    }
  });

  it("keeps the empty state for zero totals and the chart for all models", () => {
    mockState.tabParam = "usage";
    const filtered = makeFilteredPeriodSummary();
    mockState.usageView = makeUsageView({ summary: { ...filtered, periodModels: [] } });
    const empty = renderScreen();
    try {
      expect(empty.container.textContent).toContain("No activity in this window.");
      expect(empty.container.textContent).not.toContain(
        "Daily usage by model isn't available yet.",
      );
    } finally {
      empty.cleanup();
    }

    mockState.usageView = makeUsageView({ summary: makeUsageSummary("goat2:usage-ledger") });
    const all = renderScreen();
    try {
      expect(all.container.querySelectorAll('[data-testid="usage-daily-chart"]')).toHaveLength(1);
      expect(all.container.textContent).not.toContain("Daily usage by model isn't available yet.");
    } finally {
      all.cleanup();
    }
  });

  it("keeps the real daily chart for a filtered model when only another breakdown is partial", () => {
    mockState.tabParam = "usage";
    const summary = makeUsageSummary("goat2:usage-ledger");
    mockState.usageView = makeUsageView({
      summary: {
        ...summary,
        modelFilter: { include: [{ provider: "codex", model: "gpt-5.4" }] },
        sources: summary.sources.map((source) => ({
          ...source,
          status: "partial" as const,
          message: "Hourly breakdown is unavailable.",
        })),
      },
    });
    const view = renderScreen();
    try {
      expect(view.container.querySelectorAll('[data-testid="usage-daily-chart"]')).toHaveLength(1);
      expect(view.container.textContent).not.toContain("Daily usage by model isn't available yet.");
    } finally {
      view.cleanup();
    }
  });
});

function clickLabel(container: HTMLElement, label: string) {
  const button = Array.from(container.querySelectorAll("button")).find(
    (candidate) => candidate.getAttribute("aria-label") === label,
  );
  if (!button) throw new Error(`no button labelled ${label}`);
  act(() => {
    button.click();
  });
}

async function settle() {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("UsageRouteScreen 1D for connected machines", () => {
  beforeEach(() => {
    mockState.tabParam = "usage";
    mockState.fleetVisible = false;
    mockState.scopedReads = [];
  });

  function twoServers(withLedgerServer: boolean): UsageView {
    const today = makeWindow(1).untilDay;
    const hourly = makeUsageSummary("bundled-v1");
    const hourlySummary: UsageSummary = {
      ...hourly,
      buckets: hourly.buckets.map((bucket) => ({ ...bucket, day: today, hourStart: `${today}T00:00:00.000Z` })),
    };
    const daily = makeUsageSummary("goat2:usage-ledger");
    const ledgerId = EnvironmentId.make("env-ledger");
    const ledgerSummary: UsageSummary = {
      ...daily,
      buckets: daily.buckets.map((bucket) => ({ ...bucket, day: today, provider: "claude" as const, sourcePath: undefined })),
      sources: daily.sources.map((source) => ({ ...source, fingerprint: { ...source.fingerprint, hostId: "host-2", provider: "claude" as const, resolvedHomePath: "/home/user/.claude" } })),
    };
    const view = makeUsageView({ summary: hourlySummary });
    const environments = withLedgerServer
      ? [
          ...view.environments,
          { ...view.environments[0]!, environmentId: ledgerId, label: "Mini", summary: ledgerSummary },
        ]
      : view.environments;
    const merged = mergeUsage(
      environments.flatMap((environment) =>
        environment.summary === null
          ? []
          : [{ environmentId: environment.environmentId, label: environment.label, summary: environment.summary }],
      ),
      USAGE_CONTRACT_VERSION,
    );
    return { ...view, merged, environments, selectedEnvironments: environments };
  }

  it("draws hours when every server reports them", () => {
    mockState.usageView = twoServers(false);
    const view = renderScreen();
    try {
      act(() => {
        findButton(view.container, "1D")?.click();
      });
      // 1D runs from local midnight, so the hour count depends on the time of day; the columns are hour starts.
      const chart = view.container.querySelector('[data-testid="usage-daily-chart"]');
      expect(Number(chart?.getAttribute("data-columns"))).toBeGreaterThanOrEqual(1);
      expect(chart?.getAttribute("data-first")).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:00:00\.000Z$/);
    } finally {
      view.cleanup();
    }
  });

  it("keeps the day as one column when another server reports days only", () => {
    mockState.usageView = twoServers(true);
    const view = renderScreen();
    try {
      act(() => {
        findButton(view.container, "1D")?.click();
      });
      const chart = view.container.querySelector('[data-testid="usage-daily-chart"]');
      expect(chart?.getAttribute("data-columns")).toBe("1");
      expect(chart?.getAttribute("data-first")).toBe(makeWindow(1).untilDay);
    } finally {
      view.cleanup();
    }
  });
});

describe("UsageRouteScreen machines (query_usage machine / fleet)", () => {
  const today = makeWindow(1).untilDay;
  const fleetSnapshot = snapshotOf({
    today,
    days: [
      { day: today, provider: "codex", tokens: 3_000_000, cost: 3 },
      { day: today, provider: "claude", tokens: 1_000_000, cost: 2 },
      { day: shiftDay(today, -1), provider: "codex", tokens: 500_000, cost: 0.5 },
    ],
    hours: [
      { hour: `${today}T09`, provider: "codex", tokens: 3_000_000, cost: 3 },
      { hour: `${today}T10`, provider: "claude", tokens: 1_000_000, cost: 2 },
    ],
  });
  const fleetAnswer = scopedLedger(
    fleetSnapshot,
    [
      reporting("studio", "Studio", 4_500_000, 5.5),
      notReporting("mini", "Mini", "unreachable"),
      notReporting("laptop", "Old laptop", "unsupported"),
    ],
    2,
  );

  beforeEach(() => {
    mockState.tabParam = "usage";
    mockState.fleetVisible = false;
    mockState.scopedReads = [];
    mockState.presentations = new Map([
      [ENV_ID, { entry: { target: { _tag: "Goat2PenConnectionTarget", label: "Mac Studio" } }, serverConfig: { providers: [] } }],
    ]);
    mockState.usageView = makeUsageView({ summary: makeUsageSummary("goat2:usage-ledger") });
  });

  it.each(["peer", "report"])("does not forward a %s machine to another relay after disconnect", async (source) => {
    const initial = mockState.usageView!;
    const other = { ...initial.environments[0]!, environmentId: EnvironmentId.make("other"), label: "Other" };
    const both = [...initial.environments, other];
    mockState.usageView = { ...initial, environments: both, selectedEnvironments: both };
    mockState.snapshots = source === "peer" ? [{
      environmentId: ENV_ID, localNodeId: "studio",
      machines: [{ status: { machine: { nodeId: "mini", name: "Mini" }, state: "online" } }],
    }] : [];
    mockState.scopedAnswer = () => ({ status: "ready", ledger: fleetAnswer });
    const view = renderScreen();
    try {
      if (source === "report") {
        clickLabel(view.container, "menu:fleet");
        await settle();
        clickLabel(view.container, "Show usage of: Mini");
      } else {
        clickLabel(view.container, "menu:peer:mini");
      }
      await settle();
      expect(mockState.scopedReads.at(-1)).toEqual({
        environmentId: ENV_ID, input: { target: { machine: { nodeId: "mini", name: "Mini" } } },
      });
      mockState.scopedReads = [];
      mockState.snapshots = [];
      mockState.usageView = { ...initial, environments: [other], selectedEnvironments: [other] };
      clickLabel(view.container, "Cost");
      await settle();
      expect(mockState.scopedReads).toEqual([]);
      expect(view.container.textContent).not.toContain("via Other");
    } finally {
      mockState.snapshots = [];
      view.cleanup();
    }
  });

  it("keeps a hidden peer out of both the ledger picker and breakdown", async () => {
    mockState.snapshots = [{ environmentId: ENV_ID, localNodeId: "studio", machines: [
      { status: { machine: { nodeId: "mini", name: "Mini" }, state: "online", hidden: true } },
    ] }];
    mockState.scopedAnswer = () => ({ status: "ready", ledger: fleetAnswer });
    const view = renderScreen();
    try {
      clickLabel(view.container, "menu:fleet");
      await settle();
      expect(view.container.querySelector('[aria-label="menu:machine:mini"]')).toBeNull();
      expect(view.container.textContent).not.toContain("Mini");
      expect(view.container.textContent).toContain("Old laptop");
    } finally {
      mockState.snapshots = [];
      view.cleanup();
    }
  });

  it("reads All machines through the connected host and lists each machine with its numbers or why it has none", async () => {
    mockState.scopedAnswer = (input) =>
      (input as { target: { fleet?: true } }).target.fleet ? { status: "ready", ledger: fleetAnswer } : { status: "failed" };
    const view = renderScreen();
    try {
      expect(view.container.textContent).toContain("Connected machines");
      expect(mockState.scopedReads).toEqual([]);
      clickLabel(view.container, "menu:fleet");
      await settle();
      expect(mockState.scopedReads).toEqual([{ environmentId: ENV_ID, input: { target: { fleet: true } } }]);
      const text = view.container.textContent ?? "";
      expect(text).toContain("Read through Mac Studio");
      expect(text).toContain("By machine");
      expect(text).toContain("Studio");
      expect(text).toContain("Didn't answer: it may be offline or asleep");
      expect(text).toContain("Runs an older build that doesn't share its usage");
      expect(text).toContain("Machines not asked: 2");
      // The merged ledger's own totals, not the connected machine's summary.
      expect(text).toContain("4.50M");
      // By machine is the last section: a long fleet list never pushes the chart, providers, totals or models away.
      const chart = view.container.querySelector('[data-testid="usage-daily-chart"], [data-testid="usage-token-heatmap"]');
      const walker = document.createTreeWalker(view.container, NodeFilter.SHOW_TEXT);
      let byMachineNode: Node | null = null;
      for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
        if (node.textContent?.includes("By machine")) {
          byMachineNode = node;
          break;
        }
      }
      expect(chart).not.toBeNull();
      expect(byMachineNode).not.toBeNull();
      expect(chart!.compareDocumentPosition(byMachineNode!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      const byMachine = text.indexOf("By machine");
      for (const title of ["Providers", "Totals", "Cost", "By model"]) {
        expect(text.lastIndexOf(title), title).toBeGreaterThanOrEqual(0);
        expect(text.lastIndexOf(title), title).toBeLessThan(byMachine);
      }
    } finally {
      view.cleanup();
    }
  });

  it("draws 1D of a scoped ledger as 24 hour columns", async () => {
    mockState.scopedAnswer = () => ({ status: "ready", ledger: fleetAnswer });
    const view = renderScreen();
    try {
      clickLabel(view.container, "menu:fleet");
      await settle();
      act(() => {
        findButton(view.container, "1D")?.click();
      });
      const chart = view.container.querySelector('[data-testid="usage-daily-chart"]');
      expect(chart?.getAttribute("data-columns")).toBe("24");
      expect(chart?.getAttribute("data-first")).toBe("00");
      expect(view.container.textContent).toContain("00:00");
    } finally {
      view.cleanup();
    }
  });

  it("opens a machine from By machine and says honestly when it did not answer", async () => {
    mockState.scopedAnswer = () => ({ status: "ready", ledger: fleetAnswer });
    const view = renderScreen();
    try {
      clickLabel(view.container, "menu:fleet");
      await settle();
      clickLabel(view.container, "Show usage of: Mini");
      await settle();
      expect(mockState.scopedReads.at(-1)?.input).toEqual({ target: { machine: { nodeId: "mini", name: "Mini" } } });
      expect(view.container.textContent).toContain("Mini didn't answer. It may be offline or asleep.");
      expect(findButton(view.container, "Try again")).toBeDefined();
      act(() => {
        findButton(view.container, "All machines")?.click();
      });
      await settle();
      expect(view.container.textContent).toContain("By machine");
    } finally {
      view.cleanup();
    }
  });

  it("names an older build instead of showing another machine's numbers", async () => {
    mockState.scopedAnswer = () => ({ status: "ready", ledger: fleetAnswer });
    const view = renderScreen();
    try {
      clickLabel(view.container, "menu:fleet");
      await settle();
      clickLabel(view.container, "Show usage of: Old laptop");
      await settle();
      expect(view.container.textContent).toContain(
        "Old laptop runs an older build that doesn't share its usage. Update GOAT there to see it.",
      );
      expect(view.container.querySelector('[data-testid="usage-daily-chart"]')).toBeNull();
    } finally {
      view.cleanup();
    }
  });

  it("explains a connected host that cannot read other machines", async () => {
    mockState.scopedAnswer = () => ({ status: "unsupported" });
    const view = renderScreen();
    try {
      clickLabel(view.container, "menu:fleet");
      await settle();
      expect(view.container.textContent).toContain(
        "Mac Studio runs an older build that can't read other machines' usage. Update GOAT there to see it.",
      );
      expect(view.container.textContent).not.toContain("By machine");
    } finally {
      view.cleanup();
    }
  });
});

