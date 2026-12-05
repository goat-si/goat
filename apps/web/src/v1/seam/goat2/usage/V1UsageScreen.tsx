// GOAT 2 Usage Dashboard: calm, focused Remaining (live rate limits) and Tokens & cost views
// backed by @goat2/usage-model over live W4-1 ProviderUsage + local CLI usage ledger + hostState.cards[*].contextUsage.
import { useEffect, useState } from "react";
import type { FleetMachineUsage, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { UsageModelPriceOverride, UsageProviderKind } from "@goat/contracts";
import { buildFleetLimits, type UsageLedgerRange, type UsageLedgerSnapshot } from "@goat2/usage-model";
import {
  readUsagePagePreferences,
  saveUsagePagePreferences,
} from "../../../components/usage/usagePagePreferences";
import { WorkspacePageContainer } from "../../../components/WorkspacePageContainer";
import { usePrimarySettings } from "../../../hooks/useSettings";
import { RemainingView } from "./RemainingView";
import { TokensCostView, type TokensMetric } from "./TokensCostView";
import { UsageHeader, type UsageTab } from "./UsageHeader";
import {
  aggregateLedgerBucket,
  aggregateThreadTokenUsage,
  availableUsageProvidersWithLedger,
  buildLedgerDailyChartSeries,
  buildQuotaView,
  driverToUsageProviderKind,
  PROVIDER_ORDER,
  isSafeOverrideKey,
  readLocalPriceOverrides,
  selectLedgerBucket,
  writeLocalPriceOverrides,
} from "./usageData";
import "./usage.css";

/** How often the page re-reads the clock while open, so reading ages and the five-minute grey stay true. */
export const USAGE_CLOCK_TICK_MS = 30_000;

function withFleetProviders(
  present: ReadonlyArray<UsageProviderKind>,
  fleetMachines: ReadonlyArray<FleetMachineUsage> | null,
): UsageProviderKind[] {
  const all = new Set<UsageProviderKind>(present);
  for (const machine of fleetMachines ?? []) {
    for (const provider of machine.providers) {
      const kind = driverToUsageProviderKind(provider.driver);
      if (kind !== null) all.add(kind);
    }
  }
  return PROVIDER_ORDER.filter((kind) => all.has(kind));
}

export interface V1UsageScreenProps {
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  /**
   * Every machine's provider limits (lane goat2_p6_fleet_usage), null where the host does not serve them: the
   * Remaining tab then shows one row per account across machines instead of this machine's instances.
   */
  readonly fleetMachines?: ReadonlyArray<FleetMachineUsage> | null;
  /** This machine's node id in fleetMachines, to mark it. */
  readonly localNodeId?: string | null;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly onRefreshProviders: () => Promise<void>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenProviderSettings?: (instanceId?: string) => void;
  readonly usageLedger?: UsageLedgerSnapshot | null;
  readonly onRefreshUsage?: () => Promise<void>;
  /** Optional deterministic clock (tests & screenshot specs). */
  readonly now?: number;
}

function resolveBrowserTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

function persistUsagePreferences(
  tab: UsageTab,
  tokensMetric: TokensMetric,
  hiddenProviders: ReadonlySet<UsageProviderKind>,
): void {
  const currentPrefs = readUsagePagePreferences();
  saveUsagePagePreferences({
    ...currentPrefs,
    metric: tab === "remaining" ? "limits" : tokensMetric,
    hiddenProviders: [...hiddenProviders],
  });
}

export function V1UsageScreen({
  entries,
  providersRefused,
  fleetMachines = null,
  localNodeId = null,
  cards,
  onRefreshProviders,
  onOpenThread,
  onOpenProviderSettings,
  usageLedger = null,
  onRefreshUsage,
  now: fixedNow,
}: V1UsageScreenProps) {
  const timestampFormat = usePrimarySettings((settings) => settings.timestampFormat);
  const [refreshTickNow, setRefreshTickNow] = useState<number>(() => fixedNow ?? Date.now());
  const now = fixedNow ?? refreshTickNow;
  // ratchet-allow react-effect-hooks -- age readings while the page is open: a fleet reading greys after five minutes
  // even when no new frame arrives (or the host is unreachable).
  useEffect(() => {
    if (fixedNow !== undefined) return;
    const timer = window.setInterval(() => setRefreshTickNow(Date.now()), USAGE_CLOCK_TICK_MS);
    return () => window.clearInterval(timer);
  }, [fixedNow]);

  const [tab, setTab] = useState<UsageTab>(() =>
    readUsagePagePreferences().metric === "limits" ? "remaining" : "tokens",
  );
  const [tokensMetric, setTokensMetric] = useState<TokensMetric>(() =>
    readUsagePagePreferences().metric === "cost" ? "cost" : "tokens",
  );
  const [range, setRange] = useState<UsageLedgerRange>("7d");
  const [hiddenProviders, setHiddenProviders] = useState<ReadonlySet<UsageProviderKind>>(
    () => new Set(readUsagePagePreferences().hiddenProviders ?? []),
  );
  const [priceOverrides, setPriceOverrides] = useState<Record<string, UsageModelPriceOverride>>(
    () => readLocalPriceOverrides(),
  );
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);

  const timeZone = resolveBrowserTimeZone();

  const handleTabChange = (nextTab: UsageTab) => {
    setTab(nextTab);
    persistUsagePreferences(nextTab, tokensMetric, hiddenProviders);
  };

  const handleTokensMetricChange = (nextMetric: TokensMetric) => {
    setTokensMetric(nextMetric);
    persistUsagePreferences(tab, nextMetric, hiddenProviders);
  };

  const handleToggleProvider = (kind: UsageProviderKind) => {
    const next = new Set(hiddenProviders);
    if (next.has(kind)) next.delete(kind);
    else next.add(kind);
    setHiddenProviders(next);
    persistUsagePreferences(tab, tokensMetric, next);
  };

  const handleClearProviderFilters = () => {
    const empty = new Set<UsageProviderKind>();
    setHiddenProviders(empty);
    persistUsagePreferences(tab, tokensMetric, empty);
  };

  const handleRefresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    setRefreshError(null);
    try {
      const tasks: Array<Promise<unknown>> = [onRefreshProviders()];
      if (onRefreshUsage) tasks.push(onRefreshUsage());
      const results = await Promise.allSettled(tasks);
      const firstRejected = results.find((r): r is PromiseRejectedResult => r.status === "rejected");
      if (firstRejected) {
        throw firstRejected.reason;
      }
      if (fixedNow === undefined) setRefreshTickNow(Date.now());
    } catch (error) {
      setRefreshError(
        error instanceof Error ? error.message : "Could not refresh provider limits.",
      );
    } finally {
      setRefreshing(false);
    }
  };

  const handleSaveOverride = (model: string, price: UsageModelPriceOverride) => {
    const trimmed = model.trim();
    if (!isSafeOverrideKey(trimmed)) return;
    const next: Record<string, UsageModelPriceOverride> = { ...priceOverrides };
    Object.defineProperty(next, trimmed, {
      value: price,
      enumerable: true,
      writable: true,
      configurable: true,
    });
    setPriceOverrides(next);
    writeLocalPriceOverrides(next);
  };

  const handleDeleteOverride = (model: string) => {
    const next: Record<string, UsageModelPriceOverride> = {};
    for (const [key, value] of Object.entries(priceOverrides)) {
      if (key === model || !isSafeOverrideKey(key)) continue;
      Object.defineProperty(next, key, {
        value,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    setPriceOverrides(next);
    writeLocalPriceOverrides(next);
  };

  const handleResetOverrides = () => {
    setPriceOverrides({});
    writeLocalPriceOverrides({});
  };

  const hasLedger = usageLedger !== null;
  // Providers only another machine reports still get a filter choice (and a reset when hidden).
  const presentProviders = withFleetProviders(
    availableUsageProvidersWithLedger(entries, cards, usageLedger),
    fleetMachines,
  );
  const hasActiveFilter = presentProviders.some((kind) => hiddenProviders.has(kind));
  const quotaView = buildQuotaView(entries ?? [], now, hiddenProviders);
  const fleetSections =
    fleetMachines === null
      ? null
      : buildFleetLimits(fleetMachines, now).filter((section) => {
          const kind = driverToUsageProviderKind(section.driver);
          return kind === null || !hiddenProviders.has(kind);
        });
  const fleetRowCount = fleetSections?.reduce((n, section) => n + section.rows.length, 0) ?? 0;
  const ledgerBucket = hasLedger ? selectLedgerBucket(usageLedger, range) : null;
  const breakdown = ledgerBucket
    ? aggregateLedgerBucket({
        bucket: ledgerBucket,
        cards,
        priceOverrides,
        hiddenProviders,
      })
    : aggregateThreadTokenUsage(cards, entries, priceOverrides, hiddenProviders);
  const chartSeries = ledgerBucket
    ? buildLedgerDailyChartSeries(
        ledgerBucket,
        hiddenProviders,
        range,
        now,
        fixedNow !== undefined ? "UTC" : timeZone,
      )
    : null;

  return (
    <div
      data-goat2-usage=""
      className="flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
    >
      <UsageHeader
        loading={entries === null}
        reportingCount={fleetSections === null ? quotaView.reportingCount : fleetRowCount}
        eligibleCount={fleetSections === null ? quotaView.eligibleCount : fleetRowCount + quotaView.quiet.length}
        totalTokens={breakdown.totalTokens}
        threadCount={breakdown.threadCount}
        countUnit={hasLedger ? "session" : "thread"}
        tab={tab}
        onTabChange={handleTabChange}
        presentProviders={presentProviders}
        hiddenProviders={hiddenProviders}
        onToggleProvider={handleToggleProvider}
        onClearProviderFilters={handleClearProviderFilters}
        refreshing={refreshing}
        onRefresh={() => void handleRefresh()}
      />

      <main className="min-h-0 flex-1 overflow-y-auto">
        <WorkspacePageContainer width="expanded" className="max-w-7xl gap-6">
          {refreshError ? (
            <div
              role="alert"
              className="rounded-lg border border-destructive/30 bg-destructive/8 px-4 py-2.5 text-xs text-destructive-foreground"
            >
              {refreshError}
            </div>
          ) : null}

          {tab === "remaining" ? (
            <RemainingView
              entries={entries}
              providersRefused={providersRefused}
              quotaView={quotaView}
              fleet={fleetSections === null ? null : { sections: fleetSections, localNodeId }}
              hasActiveFilter={hasActiveFilter}
              now={now}
              timestampFormat={timestampFormat}
              refreshing={refreshing}
              onRefresh={() => void handleRefresh()}
              onClearProviderFilters={handleClearProviderFilters}
              onOpenProviderSettings={onOpenProviderSettings}
            />
          ) : (
            <TokensCostView
              breakdown={breakdown}
              metric={tokensMetric}
              onMetricChange={handleTokensMetricChange}
              range={range}
              onRangeChange={setRange}
              chartSeries={chartSeries}
              ledgerGeneratedAt={usageLedger?.generatedAt ?? null}
              timestampFormat={timestampFormat}
              timeZone={fixedNow !== undefined ? "UTC" : timeZone}
              hiddenProviders={hiddenProviders}
              onClearProviderFilters={handleClearProviderFilters}
              priceOverrides={priceOverrides}
              onSaveOverride={handleSaveOverride}
              onDeleteOverride={handleDeleteOverride}
              onResetOverrides={handleResetOverrides}
              onOpenThread={onOpenThread}
            />
          )}
        </WorkspacePageContainer>
      </main>
    </div>
  );
}
