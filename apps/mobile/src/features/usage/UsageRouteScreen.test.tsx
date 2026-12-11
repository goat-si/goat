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
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { EnvironmentUsageStatus, UsageView } from "../../state/usage";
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
  tabParam: undefined as string | undefined,
  fleetVisible: false,
  presentations: new Map<EnvironmentId, MockPresentation>(),
  usageView: null as UsageView | null,
  limitsNow: Date.parse("2026-12-01T16:00:00.000Z"),
  presentationsAtom: { key: "presentationsAtom" },
  presentationsWithProvidersAtom: { key: "presentationsWithProvidersAtom" },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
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
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../../components/ui/Menu", () => ({
  Menu: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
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
  SettingsScreen: ({ title, children }: { title: string; children?: ReactNode }) => (
    <div>
      <h1>{title}</h1>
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
  NativeStackScreenOptions: () => null,
}));

vi.mock("../layout/native-glass-header-items", () => ({
  withNativeGlassHeaderItem: (item: unknown) => item,
}));

vi.mock("./ChatGptUsageSummary", () => ({
  ChatGptUsageSummary: () => null,
}));

vi.mock("./UsageDailyChart", () => ({
  UsageDailyChart: () => <div data-testid="usage-daily-chart" />,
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
    vars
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

function renderScreen() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => {
    root.render(<UsageRouteScreen />);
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
      expect(findButton(view.container, "24h")).toBeUndefined();
      expect(findButton(view.container, "7d")).toBeUndefined();
      expect(findButton(view.container, "30d")).toBeUndefined();
      expect(findButton(view.container, "90d")).toBeUndefined();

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
      expect(findButton(view.container, "30d")).toBeUndefined();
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
      expect(findButton(view.container, "24h")).toBeDefined();
      expect(findButton(view.container, "7d")).toBeDefined();
      expect(findButton(view.container, "30d")).toBeDefined();
      expect(findButton(view.container, "90d")).toBeDefined();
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

  it("renders 24h, 7d, 30d, and 90d window selectors and ChartCard for usage-ledger summaries", () => {
    mockState.tabParam = "usage";
    mockState.usageView = makeUsageView({ summary: makeUsageSummary("goat2:usage-ledger") });

    const view = renderScreen();
    try {
      const btn24h = findButton(view.container, "24h");
      const btn7d = findButton(view.container, "7d");
      const btn30d = findButton(view.container, "30d");
      const btn90d = findButton(view.container, "90d");
      expect(btn24h).toBeDefined();
      expect(btn7d).toBeDefined();
      expect(btn30d).toBeDefined();
      expect(btn90d).toBeDefined();
      expect(btn30d?.getAttribute("aria-selected")).toBe("true");
      expect(view.container.querySelector('[data-testid="usage-daily-chart"]')).not.toBeNull();
      expect(view.container.textContent).not.toContain("Live thread snapshots");

      act(() => {
        btn24h?.click();
      });
      expect(findButton(view.container, "24h")?.getAttribute("aria-selected")).toBe("true");

      act(() => {
        btn90d?.click();
      });
      expect(findButton(view.container, "90d")?.getAttribute("aria-selected")).toBe("true");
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
      expect(view.container.textContent).toContain("gpt-5.4, 30d");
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
      expect(view.container.textContent).toContain("gpt-5.4, 30d");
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
