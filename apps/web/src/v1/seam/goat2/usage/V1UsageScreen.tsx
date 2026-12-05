// GOAT 2 Usage Dashboard: calm, focused Remaining (live rate limits) and Tokens & cost views
// backed by @goat2/usage-model over live W4-1 ProviderUsage + local CLI usage ledger + hostState.cards[*].contextUsage.
import { useEffect, useEffectEvent, useState } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { UsageModelPriceOverride, UsageProviderKind } from "@goat/contracts";
import type { UsageLedgerRange, UsageLedgerSnapshot } from "@goat2/usage-model";
import {
  readUsagePagePreferences,
  saveUsagePagePreferences,
} from "../../../components/usage/usagePagePreferences";
import { WorkspacePageContainer } from "../../../components/WorkspacePageContainer";
import { usePrimarySettings } from "../../../hooks/useSettings";
import { RemainingView } from "./RemainingView";
import { TokensCostView, type TokensMetric } from "./TokensCostView";
import { UsageHeader, type UsageTab } from "./UsageHeader";
import { refreshUsageLimits } from "./limitsRefresh";
import {
  aggregateLedgerBucket,
  availableUsageProvidersWithLedger,
  buildLedgerDailyChartSeries,
  buildQuotaView,
  isSafeOverrideKey,
  readLocalPriceOverrides,
  selectLedgerBucket,
  writeLocalPriceOverrides,
} from "./usageData";
import "./usage.css";

export interface V1UsageScreenProps {
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly onRefreshProviders: () => Promise<void>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenProviderSettings?: (instanceId?: string) => void;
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
  const timestampFormat = usePrimarySettings((settings) => settings.timestampFormat);
  const [refreshTickNow, setRefreshTickNow] = useState<number>(() => fixedNow ?? Date.now());
  const now = fixedNow ?? refreshTickNow;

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
    // Remaining judges reading age at the moment it is shown (v1 UsagePage.tsx:248-249 setLimitsNow on "limits").
    if (nextTab === "remaining" && fixedNow === undefined) setRefreshTickNow(Date.now());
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
      const tasks: Array<Promise<unknown>> = [refreshUsageLimits(LIMITS_HOST_KEY, onRefreshProviders)];
      if (onRefreshUsage) tasks.push(onRefreshUsage());
      const results = await Promise.allSettled(tasks);
      const firstRejected = results.find((r): r is PromiseRejectedResult => r.status === "rejected");
      if (firstRejected) {
        throw firstRejected.reason;
      }
    } catch (error) {
      setRefreshError(
        error instanceof Error ? error.message : "Could not refresh provider limits.",
      );
    } finally {
      // The clock advances whether the check worked or not (v1 UsagePage.tsx:252-270 @ 916b5ccc1b2), so a reading
      // that is still old after a failed check shows as no current reading.
      if (fixedNow === undefined) setRefreshTickNow(Date.now());
      setRefreshing(false);
    }
  };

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

  const hasLedger = usageLedger !== null;
  const presentProviders = availableUsageProvidersWithLedger(entries, cards, usageLedger);
  const hasActiveFilter = presentProviders.some((kind) => hiddenProviders.has(kind));
  const quotaView = buildQuotaView(entries ?? [], now, hiddenProviders);
  const ledgerBucket = hasLedger ? selectLedgerBucket(usageLedger, range) : null;
  // Tokens and cost come from the CLI history only (GOAT 1 apps/server/src/usage/UsageService.ts:96-102 @
  // 916b5ccc1b2): GOAT-run turns are in that history already, so the cards' contextUsage is never summed as a
  // stand-in while the history loads (v1 apps/web/src/state/usage.ts:216, :243-254) or when it fails (:79).
  const tokenStatus = hasLedger ? "ready" : usageLedgerUnavailable ? "unavailable" : "loading";
  const breakdown = ledgerBucket
    ? aggregateLedgerBucket({
        bucket: ledgerBucket,
        cards,
        priceOverrides,
        hiddenProviders,
      })
    : null;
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
        reportingCount={quotaView.reportingCount}
        eligibleCount={quotaView.eligibleCount}
        totalTokens={breakdown?.totalTokens ?? 0}
        threadCount={breakdown?.threadCount ?? 0}
        countUnit="session"
        tokenStatus={tokenStatus}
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
              hasActiveFilter={hasActiveFilter}
              now={now}
              timestampFormat={timestampFormat}
              refreshing={refreshing}
              onRefresh={() => void handleRefresh()}
              onClearProviderFilters={handleClearProviderFilters}
              onOpenProviderSettings={onOpenProviderSettings}
            />
          ) : breakdown === null ? (
            <div role="status" data-usage-ledger-status={tokenStatus} className="py-6 text-sm text-muted-foreground">
              {tokenStatus === "unavailable" ? t("usage.tokens.unavailable") : t("usage.tokens.reading")}
            </div>
          ) : (
            <>
            {usageLedgerUnavailable ? (
              // The last history answer stays on screen, marked as no longer current (v1 state/usage.ts:73-80, :218-246).
              <div role="status" data-usage-ledger-status="unavailable" className="text-xs text-muted-foreground">
                {t("usage.tokens.unavailable")}
              </div>
            ) : null}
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
            </>
          )}
        </WorkspacePageContainer>
      </main>
    </div>
  );
}
