// GOAT 2 Usage Dashboard: calm, focused Remaining (live rate limits) and Tokens & cost views
// backed by @goat2/usage-model over live W4-1 ProviderUsage + local CLI usage ledger + hostState.cards[*].contextUsage.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/devices.ts";
import { useEffect, useEffectEvent, useState, useSyncExternalStore } from "react";
import { raise } from "../lib/raise.ts";
import { useWebT, webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import "../motion/microMotion.css";
import { useUsageScope } from "./usageScopeContext.tsx";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { UsageModelPriceOverride, UsageProviderKind } from "@goat2/contracts";
import { formatCount } from "./usageNumberFormat";
import type { UsageLedgerRange, UsageLedgerSnapshot } from "@goat2/usage-model";
import {
  readUsagePagePreferences,
  saveUsagePagePreferences,
} from "../components/usage/usagePagePreferences";
import { WorkspacePageContainer } from "../components/WorkspacePageContainer";
import { Button } from "../components/ui/button";
import { usePrimarySettings } from "../hooks/useSettings";
import { cn } from "../lib/utils";
import { AccountQuotaDistribution } from "./AccountQuotaDistribution";
import { RemainingView } from "./RemainingView";
import {
  TokensCostView,
  type TokensMetric,
  type UsageChartView,
  type UsageLongRangeView,
} from "./TokensCostView";
import type { UsageChartKind } from "./UsageDailyChart";
import { FleetLedgerMachines } from "./FleetLedgerMachines";
import { UsageHeader, type UsageTab } from "./UsageHeader";
import { refreshUsageLimits } from "./limitsRefresh";
import {
  aggregateLedgerBucket,
  availableUsageProvidersWithLedger,
  buildLedgerDailyChartSeries,
  buildLedgerHeatmap,
  buildLedgerHourlyChartSeries,
  buildQuotaView,
  isSafeOverrideKey,
  readLocalPriceOverrides,
  selectLedgerBucket,
  writeLocalPriceOverrides,
} from "./usageData";
import "./usage.css";
import "../i18n/groups/usageView.ts";

export interface V1UsageScreenProps {
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly onRefreshProviders: () => Promise<void>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenProviderSettings?: (instanceId?: string, machineId?: string) => void;
  readonly usageLedger?: UsageLedgerSnapshot | null;
  /** The host refused or failed the usage ledger feed; the page says so instead of showing other numbers. */
  readonly usageLedgerUnavailable?: boolean;
  readonly onRefreshUsage?: () => Promise<void>;
  /** Optional deterministic clock (tests & screenshot specs). */
  readonly now?: number;
}

/** The Usage page reads the limits of the host it is connected to (one refresh gate for it). */
const LIMITS_HOST_KEY = "local";

function resolveBrowserTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

// Nothing announces a time zone change; useSyncExternalStore still reads the zone on every render, as a plain call did.
const NO_TIME_ZONE_EVENTS = () => () => {};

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

// Outside the component: React Compiler does not compile try/finally or a throw inside try.
async function refreshUsage(
  { refreshing, fixedNow, onRefreshProviders, onRefreshUsage, setRefreshing, setRefreshError, setRefreshTickNow }: {
    readonly refreshing: boolean;
    readonly fixedNow: number | undefined;
    readonly onRefreshProviders: V1UsageScreenProps["onRefreshProviders"];
    readonly onRefreshUsage: V1UsageScreenProps["onRefreshUsage"];
    readonly setRefreshing: (refreshing: boolean) => void;
    readonly setRefreshError: (error: string | null) => void;
    readonly setRefreshTickNow: (now: number) => void;
  },
) {
  if (refreshing) return;
  setRefreshing(true);
  setRefreshError(null);
  try {
    const tasks: Array<Promise<unknown>> = [refreshUsageLimits(LIMITS_HOST_KEY, onRefreshProviders)];
    if (onRefreshUsage) tasks.push(onRefreshUsage());
    const results = await Promise.allSettled(tasks);
    const firstRejected = results.find((r): r is PromiseRejectedResult => r.status === "rejected");
    if (firstRejected) {
      raise(firstRejected.reason);
    }
  } catch (error) {
    setRefreshError(
      error instanceof Error ? error.message : webT("usageView.refreshFailed"),
    );
  } finally {
    // The clock advances whether the check worked or not (v1 UsagePage.tsx:252-270 @ 916b5ccc1b2), so a reading
    // that is still old after a failed check shows as no current reading.
    if (fixedNow === undefined) setRefreshTickNow(Date.now());
    setRefreshing(false);
  }
}

export function V1UsageScreen({
  entries,
  providersRefused,
  cards,
  onRefreshProviders,
  onOpenThread,
  onOpenProviderSettings,
  usageLedger = null,
  usageLedgerUnavailable = false,
  onRefreshUsage,
  now: fixedNow,
}: V1UsageScreenProps) {
  const t = useWebT();
  const usageScope = useUsageScope();
  const timestampFormat = usePrimarySettings((settings) => settings.timestampFormat);
  const [refreshTickNow, setRefreshTickNow] = useState<number>(() => fixedNow ?? Date.now());
  const now = fixedNow ?? refreshTickNow;

  const [localTab, setLocalTab] = useState<UsageTab>(() =>
    readUsagePagePreferences().metric === "limits" ? "remaining" : "tokens",
  );
  const tab: UsageTab = usageScope ? usageScope.tab : localTab;
  const [tokensMetric, setTokensMetric] = useState<TokensMetric>(() =>
    readUsagePagePreferences().metric === "cost" ? "cost" : "tokens",
  );
  const [range, setRange] = useState<UsageLedgerRange>("7d");
  const [chartKind, setChartKind] = useState<UsageChartKind>(() => readUsagePagePreferences().chartKind ?? "bar");
  const [longRangeView, setLongRangeView] = useState<UsageLongRangeView>(
    () => readUsagePagePreferences().longRangeView ?? "heatmap",
  );
  const [hiddenProviders, setHiddenProviders] = useState<ReadonlySet<UsageProviderKind>>(
    () => new Set(readUsagePagePreferences().hiddenProviders ?? []),
  );
  const [priceOverrides, setPriceOverrides] = useState<Record<string, UsageModelPriceOverride>>(
    () => readLocalPriceOverrides(),
  );
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);

  const timeZone = useSyncExternalStore(NO_TIME_ZONE_EVENTS, resolveBrowserTimeZone, resolveBrowserTimeZone);

  const handleTabChange = (nextTab: UsageTab) => {
    // Refresh clock on tab switch so both Remaining freshness and Tokens & cost day boundaries stay current.
    if (fixedNow === undefined) setRefreshTickNow(Date.now());
    if (usageScope) usageScope.onTabChange(nextTab);
    else setLocalTab(nextTab);
    persistUsagePreferences(nextTab, tokensMetric, hiddenProviders);
  };

  const handleTokensMetricChange = (nextMetric: TokensMetric) => {
    setTokensMetric(nextMetric);
    persistUsagePreferences(tab, nextMetric, hiddenProviders);
  };

  // Line or Bar is remembered for every range; picking either on 30D or All also leaves the calendar for the chart.
  const handleChartViewChange = (view: UsageChartView) => {
    const nextLongRange: UsageLongRangeView = view === "heatmap" ? "heatmap" : "chart";
    const nextKind: UsageChartKind = view === "heatmap" ? chartKind : view;
    if (range === "30d" || range === "all") setLongRangeView(nextLongRange);
    setChartKind(nextKind);
    saveUsagePagePreferences({
      ...readUsagePagePreferences(),
      chartKind: nextKind,
      ...(range === "30d" || range === "all" ? { longRangeView: nextLongRange } : {}),
    });
  };

  const handleToggleProvider = (kind: UsageProviderKind) => {
    if (usageScope) {
      usageScope.onSelectProvider(usageScope.selectedProvider === kind ? null : kind);
      return;
    }
    const next = new Set(hiddenProviders);
    if (next.has(kind)) next.delete(kind);
    else next.add(kind);
    setHiddenProviders(next);
    persistUsagePreferences(tab, tokensMetric, next);
  };

  const handleClearProviderFilters = () => {
    if (usageScope) {
      usageScope.onSelectProvider(null);
      return;
    }
    const empty = new Set<UsageProviderKind>();
    setHiddenProviders(empty);
    persistUsagePreferences(tab, tokensMetric, empty);
  };

  const handleRefresh = () =>
    refreshUsage({ refreshing, fixedNow, onRefreshProviders, onRefreshUsage, setRefreshing, setRefreshError, setRefreshTickNow });

  // Opening Remaining checks limits by itself, at most every 5 minutes (v1 UsagePage.tsx:252-270, :324-331 @
  // 916b5ccc1b2), so a reading older than 5 minutes, which counts as no reading, is replaced by a fresh one.
  const autoRefreshLimits = useEffectEvent(() => {
    void refreshUsageLimits(LIMITS_HOST_KEY, onRefreshProviders, true)
      .catch(() => undefined)
      .then(() => {
        if (fixedNow === undefined) setRefreshTickNow(Date.now());
      });
  });
  useEffect(() => {
    if (tab === "remaining") autoRefreshLimits();
  }, [tab]);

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

  // Another machine's ledger, or All machines merged, when the host read it (UsageMode); otherwise this host's own feed.
  const scoped = usageScope?.scopedLedger ?? null;
  const selectedRemote = usageScope?.selectedMachineIsRemote === true ? (usageScope.selectedMachine ?? null) : null;
  const scopedReport = scoped?.status === "ready" ? (scoped.ledger?.scope ?? null) : null;
  const remoteEntry =
    selectedRemote !== null
      ? (scopedReport?.machines.find((machine) => machine.machine.nodeId === selectedRemote.nodeId) ?? null)
      : null;
  const remoteReporting = remoteEntry?.status === "reporting";
  const fleetReport = selectedRemote === null && scopedReport !== null ? scopedReport : null;
  const activeLedger: UsageLedgerSnapshot | null =
    selectedRemote !== null
      ? remoteReporting
        ? (scoped?.ledger?.snapshot ?? null)
        : null
      : fleetReport !== null
        ? (scoped?.ledger?.snapshot ?? usageLedger)
        : usageLedger;
  const activeLedgerUnavailable = selectedRemote !== null ? false : usageLedgerUnavailable;
  const hasLedger = activeLedger !== null;
  const presentProviders = availableUsageProvidersWithLedger(entries, cards, activeLedger);
  const effectiveHiddenProviders: ReadonlySet<UsageProviderKind> =
    usageScope !== null
      ? usageScope.selectedProvider !== null
        ? new Set(
            [
              ...presentProviders,
              ...(usageScope.fleetView?.sidebarProviders.map((item) => item.kind) ?? []),
            ].filter((kind) => kind !== usageScope.selectedProvider),
          )
        : new Set<UsageProviderKind>()
      : hiddenProviders;
  const hasActiveFilter =
    usageScope !== null
      ? usageScope.selectedProvider !== null
      : presentProviders.some((kind) => effectiveHiddenProviders.has(kind));
  const quotaView = buildQuotaView(entries ?? [], now, effectiveHiddenProviders);
  const ledgerBucket = hasLedger ? selectLedgerBucket(activeLedger, range) : null;
  // Tokens and cost come from the CLI history only (GOAT 1 apps/server/src/usage/UsageService.ts:96-102 @
  // 916b5ccc1b2): GOAT-run turns are in that history already, so the cards' contextUsage is never summed as a
  // stand-in while the history loads (v1 apps/web/src/state/usage.ts:216, :243-254) or when it fails (:79).
  const tokenStatus = hasLedger ? "ready" : activeLedgerUnavailable ? "unavailable" : "loading";
  const breakdown = ledgerBucket
    ? aggregateLedgerBucket({
        bucket: ledgerBucket,
        cards,
        priceOverrides,
        hiddenProviders: effectiveHiddenProviders,
      })
    : null;
  const parsedLedgerGeneratedAt =
    activeLedger?.generatedAt !== undefined ? Date.parse(activeLedger.generatedAt) : Number.NaN;
  const chartNow =
    fixedNow !== undefined
      ? fixedNow
      : Number.isFinite(parsedLedgerGeneratedAt)
        ? parsedLedgerGeneratedAt
        : now;
  const chartSeries = ledgerBucket
    ? buildLedgerDailyChartSeries(
        ledgerBucket,
        effectiveHiddenProviders,
        range,
        chartNow,
        fixedNow !== undefined ? "UTC" : timeZone,
      )
    : null;
  const hourlySeries =
    range === "today" && activeLedger !== null
      ? buildLedgerHourlyChartSeries(activeLedger.today, effectiveHiddenProviders)
      : null;
  const heatmap =
    (range === "30d" || range === "all") && ledgerBucket !== null
      ? buildLedgerHeatmap(ledgerBucket, {
          range,
          metric: tokensMetric,
          hiddenProviders: effectiveHiddenProviders,
          nowMs: chartNow,
          timeZone: fixedNow !== undefined ? "UTC" : timeZone,
        })
      : null;

  const fleetNote =
    selectedRemote === null && usageScope?.scopedLedger !== undefined && scoped !== null && scoped.status !== "local"
      ? scoped.status === "loading"
        ? t("usage.fleet.readingMachines")
        : scoped.status === "unsupported"
          ? t("usage.fleet.fleetUnsupported")
          : scoped.status === "failed"
            ? t("usage.fleet.fleetFailed")
            : null
      : null;
  const machineBreakdown =
    fleetReport !== null ? (
      <FleetLedgerMachines
        report={fleetReport}
        range={range}
        metric={tokensMetric}
        onSelectMachine={usageScope ? (nodeId) => usageScope.onSelectMachine(nodeId) : undefined}
      />
    ) : null;
  // The one-line fleet status stays above the numbers it qualifies (they are this host's only until the fleet answers);
  // the machine list itself goes to the bottom of Tokens & cost.
  const fleetMachines = fleetReport === null ? 0 : fleetReport.machines.length + fleetReport.omittedMachines;
  const fleetReporting = fleetReport === null ? 0 : fleetReport.machines.filter((machine) => machine.status === "reporting").length;
  const fleetLedgerStatus =
    fleetReport === null && fleetNote !== null ? (
      <p role="status" data-usage-fleet-ledger-status={scoped?.status} className="text-xs text-muted-foreground">
        {fleetNote}
      </p>
    ) : fleetReport !== null && fleetReporting < fleetMachines ? (
      <p role="status" data-usage-fleet-ledger-status="partial" className="text-xs text-muted-foreground">
        {t("usage.fleet.totalCovers", { reported: formatCount(fleetReporting), total: formatCount(fleetMachines) })}
      </p>
    ) : null;

  const isFleetAllMachines =
    usageScope !== null &&
    usageScope.selectedMachineId === null &&
    usageScope.fleetView !== null;
  const selectedMachine = usageScope?.selectedMachine ?? null;

  const fleetHeaderSummary =
    isFleetAllMachines && tab === "remaining" && usageScope.fleetView
      ? (() => {
          const fv = usageScope.fleetView;
          const totalMachines = fv.reporting.totalMachines;
          const accountCount = fv.totalAccountCount;
          if (fv.reporting.reportingMachines === 0 && fv.reporting.loadingMachines > 0) {
            return t("usage.header.loading");
          }
          const summaryKey =
            accountCount === 1
              ? totalMachines === 1
                ? "usage.fleet.providerSummaryOneOne"
                : "usage.fleet.providerSummaryOneMany"
              : totalMachines === 1
                ? "usage.fleet.providerSummaryManyOne"
                : "usage.fleet.providerSummaryManyMany";
          return t(summaryKey, {
            accounts: formatCount(accountCount),
            machines: formatCount(totalMachines),
          });
        })()
      : null;

  return (
    <div
      data-goat2-usage=""
      className="flex h-full min-h-0 flex-1 flex-col overflow-hidden text-foreground"
    >
      <UsageHeader
        loading={entries === null && !isFleetAllMachines}
        reportingCount={quotaView.reportingCount}
        eligibleCount={quotaView.eligibleCount}
        totalTokens={breakdown?.totalTokens ?? 0}
        threadCount={breakdown?.threadCount ?? 0}
        countUnit="session"
        countTruncated={breakdown?.source === "ledger" ? breakdown.sessionCountTruncated === true : false}
        tokenStatus={tokenStatus}
        tab={tab}
        onTabChange={handleTabChange}
        presentProviders={presentProviders}
        hiddenProviders={effectiveHiddenProviders}
        onToggleProvider={handleToggleProvider}
        onClearProviderFilters={handleClearProviderFilters}
        refreshing={refreshing}
        onRefresh={() => void handleRefresh()}
        hideNavigationControls={usageScope?.hasSidebar === true}
        fleetSummary={fleetHeaderSummary}
        scopeLabel={selectedMachine ? selectedMachine.name : null}
      />

      <main className="min-h-0 flex-1 overflow-y-auto">
        <WorkspacePageContainer width="expanded" className="max-w-7xl gap-6">
          {selectedMachine && usageScope ? (
            <div
              data-usage-machine-scope={selectedMachine.nodeId}
              className="flex flex-wrap items-center justify-between gap-3 rounded-(--radius-control) bg-(--surface-card) px-4 py-2.5"
            >
              <div className="flex min-w-0 items-center gap-2.5 text-xs">
                <span
                  aria-hidden="true"
                  className={cn(
                    "size-2 shrink-0 rounded-full",
                    !selectedMachine.online && "bg-muted-foreground/50",
                  )}
                  style={selectedMachine.online ? { backgroundColor: "var(--signal-success)" } : undefined}
                />
                <span className="truncate font-medium text-foreground">{selectedMachine.name}</span>
                <span aria-hidden className="text-secondary-label">·</span>
                <span className="text-muted-foreground tabular-nums">
                  {selectedMachine.online
                    ? t(
                        selectedMachine.signedInAccountCount === 1
                          ? "usage.fleet.signedInAccountOne"
                          : "usage.fleet.signedInAccountOther",
                        { count: formatCount(selectedMachine.signedInAccountCount) },
                      )
                    : t("usage.sidebar.offline")}
                </span>
              </div>
              <Button
                size="xs"
                variant="outline"
                data-usage-return-all-machines=""
                onClick={() => usageScope.onSelectMachine(null)}
              >
                {t("usage.fleet.returnAllMachines")}
              </Button>
            </div>
          ) : null}

          {refreshError ? (
            <div
              role="alert"
              className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-destructive/30 bg-destructive/8 px-4 py-2.5 text-[length:max(12px,0.75rem)] text-destructive-foreground"
            >
              <span>{localizeHostError(refreshError)}</span>
              <Button size="xs" variant="outline" disabled={refreshing} onClick={() => void handleRefresh()}>
                {t("usage.fleet.retry")}
              </Button>
            </div>
          ) : null}

          {tab === "remaining" ? (
            <div key="remaining" data-usage-tab-panel="remaining" data-goat-view-enter="" className="flex flex-col gap-6">
              {isFleetAllMachines && usageScope.fleetView ? (
                <AccountQuotaDistribution
                  fleetView={usageScope.fleetView}
                  providersRefused={providersRefused}
                  hasActiveFilter={hasActiveFilter}
                  now={now}
                  timestampFormat={timestampFormat}
                  refreshing={refreshing}
                  onRefresh={() => void handleRefresh()}
                  onClearProviderFilters={handleClearProviderFilters}
                  onSelectMachine={(nodeId) => usageScope.onSelectMachine(nodeId)}
                  onOpenProviderSettings={onOpenProviderSettings}
                />
              ) : selectedMachine && !selectedMachine.online && usageScope ? (
                <div className="flex flex-col gap-4">
                  <div
                    role="status"
                    data-usage-machine-offline={selectedMachine.nodeId}
                    className="flex flex-wrap items-center justify-between gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 py-5 text-sm text-muted-foreground"
                  >
                    <span>{t("usage.fleet.machineOfflineDetail", { machine: selectedMachine.name })}</span>
                    <div className="flex items-center gap-2">
                      <Button size="xs" variant="outline" onClick={() => usageScope.onSelectMachine(null)}>
                        {t("usage.fleet.returnAllMachines")}
                      </Button>
                      {onOpenProviderSettings ? (
                        <Button size="xs" variant="outline" onClick={() => onOpenProviderSettings()}>
                          {t("usage.sidebar.configureProviders")}
                        </Button>
                      ) : null}
                    </div>
                  </div>
                  {/* P3-2: the host's fleet usage feed keeps an offline machine's last readings; each shows its age. */}
                  {quotaView.sections.length > 0 ? (
                    <RemainingView
                      entries={entries}
                      providersRefused={providersRefused}
                      quotaView={quotaView}
                      hasActiveFilter={hasActiveFilter}
                      now={now}
                      timestampFormat={timestampFormat}
                      refreshing={refreshing}
                      onRefresh={() => void handleRefresh()}
                      onClearProviderFilters={handleClearProviderFilters}
                      onOpenProviderSettings={onOpenProviderSettings}
                    />
                  ) : null}
                </div>
              ) : (
                <RemainingView
                  entries={entries}
                  providersRefused={providersRefused}
                  quotaView={quotaView}
                  hasActiveFilter={hasActiveFilter}
                  now={now}
                  timestampFormat={timestampFormat}
                  refreshing={refreshing}
                  onRefresh={() => void handleRefresh()}
                  onClearProviderFilters={handleClearProviderFilters}
                  onOpenProviderSettings={onOpenProviderSettings}
                />
              )}
            </div>
          ) : selectedRemote !== null && usageScope && !remoteReporting ? (
            <div
              role="status"
              data-usage-remote-tokens-notice={selectedRemote.nodeId}
              data-usage-remote-ledger-status={remoteEntry?.status ?? scoped?.status ?? "unsupported"}
              data-goat-view-enter=""
              className="flex flex-wrap items-center justify-between gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 py-5 text-sm text-muted-foreground"
            >
              <span>
                {scoped === null || scoped.status === "unsupported" || scoped.status === "local"
                  ? t("usage.fleet.remoteTokensNotice", { machine: selectedRemote.name })
                  : scoped.status === "loading"
                    ? t("usage.fleet.ledgerReading", { machine: selectedRemote.name })
                    : scoped.status === "failed"
                      ? t("usage.fleet.ledgerFailed", { machine: selectedRemote.name })
                      : remoteEntry?.status === "unsupported"
                        ? t("usage.fleet.ledgerUnsupported", { machine: selectedRemote.name })
                        : t("usage.fleet.ledgerUnreachable", { machine: selectedRemote.name })}
              </span>
              <div className="flex items-center gap-2">
                {scoped !== null && (scoped.status === "failed" || remoteEntry?.status === "unreachable") ? (
                  <Button size="xs" variant="outline" onClick={() => void scoped.refresh()}>
                    {t("usage.fleet.retry")}
                  </Button>
                ) : null}
                <Button size="xs" variant="outline" onClick={() => usageScope.onSelectMachine(null)}>
                  {t("usage.fleet.returnAllMachines")}
                </Button>
              </div>
            </div>
          ) : breakdown === null ? (
            tokenStatus === "unavailable" ? (
              <div
                role="alert"
                data-usage-ledger-status="unavailable"
                className="flex flex-wrap items-center justify-between gap-3 rounded-(--radius-card) bg-(--surface-card) px-4 py-4 text-sm text-muted-foreground"
              >
                <span>{t("usage.tokens.unavailable")}</span>
                <Button size="xs" variant="outline" disabled={refreshing} onClick={() => void handleRefresh()}>
                  {t("usage.fleet.retry")}
                </Button>
              </div>
            ) : (
              <div
                role="status"
                aria-busy="true"
                data-usage-ledger-status={tokenStatus}
                data-usage-tokens-skeleton=""
                className="flex flex-col"
              >
                <span className="sr-only">{t("usage.tokens.reading")}</span>
                {/* TokensCostView's own order: the two switches on the page floor, the total's card, the chart's card. */}
                <div data-goat-skeleton-delay="" aria-hidden="true" className="flex flex-col gap-6">
                  <div className="flex items-center gap-2">
                    <span className="h-7 w-28 rounded-(--radius-control) bg-(--segment-track)" />
                    <span className="h-7 w-52 rounded-(--radius-control) bg-(--segment-track)" />
                  </div>
                  <div className="flex h-[142px] flex-col gap-3 rounded-(--radius-card) bg-(--surface-card) p-4">
                    <span className="goat2-skeleton-bar h-8 w-24" />
                    <span className="goat2-skeleton-bar h-3 w-36" />
                    <span className="goat2-skeleton-bar h-3 w-80 max-w-full" />
                  </div>
                  <div className="mt-9 flex h-[282px] flex-col rounded-(--radius-card) bg-(--surface-card) p-4">
                    <span className="goat2-skeleton-bar h-3 w-40" />
                  </div>
                </div>
              </div>
            )
          ) : (
            <div key="tokens" data-usage-tab-panel="tokens" data-goat-view-enter="" className="flex flex-col gap-6">
              {activeLedgerUnavailable ? (
                // The last history answer stays on screen, marked as no longer current (v1 state/usage.ts:73-80, :218-246).
                <div role="status" data-usage-ledger-status="unavailable" className="text-xs text-muted-foreground">
                  {t("usage.tokens.unavailable")}
                </div>
              ) : null}
              {fleetLedgerStatus}
              <TokensCostView
                breakdown={breakdown}
                metric={tokensMetric}
                onMetricChange={handleTokensMetricChange}
                range={range}
                onRangeChange={setRange}
                chartSeries={chartSeries}
                hourlySeries={hourlySeries}
                heatmap={heatmap}
                chartKind={chartKind}
                longRangeView={longRangeView}
                onChartViewChange={handleChartViewChange}
                machineBreakdown={machineBreakdown}
                ledgerGeneratedAt={activeLedger?.generatedAt ?? null}
                timestampFormat={timestampFormat}
                timeZone={fixedNow !== undefined ? "UTC" : timeZone}
                hiddenProviders={effectiveHiddenProviders}
                onClearProviderFilters={handleClearProviderFilters}
                priceOverrides={priceOverrides}
                onSaveOverride={handleSaveOverride}
                onDeleteOverride={handleDeleteOverride}
                onResetOverrides={handleResetOverrides}
                onOpenThread={onOpenThread}
              />
            </div>
          )}
        </WorkspacePageContainer>
      </main>
    </div>
  );
}
