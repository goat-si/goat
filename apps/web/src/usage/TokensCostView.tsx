import { useWebT } from "../i18n/index.ts";
import { useState, type ReactNode } from "react";
import type {
  TimestampFormat,
  UsageModelPriceOverride,
  UsageProviderKind,
} from "@goat2/contracts";
import { formatCount, formatPercent, formatUsd } from "./usageNumberFormat";
import { formatTokens } from "@goat2/client/runtime/shared/formatTokens";
import type {
  LedgerChartSeries,
  LedgerHeatmap,
  LedgerSessionRow,
  LedgerTokenBreakdown,
  ProviderTokenShare,
  ThreadTokenBreakdown,
  TopThreadUsageRow,
  UsageLedgerRange,
} from "@goat2/usage-model";
import { ChevronRightIcon } from "~/components/solar";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon";
import { Badge } from "../components/ui/badge";
import { Button, InlineButton } from "../components/ui/button";
import { Toggle, ToggleGroup } from "../components/ui/toggle-group";
import { UsageShareBar } from "../components/usage/UsageShareBar";
import { costTypeSegments, tokenTypeSegments } from "../components/usage/usageBreakdown";
import { formatShortTimestamp } from "../timestampFormat";
import { ModelPricesDialog } from "./ModelPricesDialog";
import { UsageDailyChart, type UsageChartKind } from "./UsageDailyChart";
import { UsageTokenHeatmap } from "./UsageTokenHeatmap";
import { asV1DriverKind, providerColorForDriver } from "./usageData";

export type TokensMetric = "tokens" | "cost";
/** What the time-series section draws: the contribution calendar (30D, All) or the chart as lines or bars. */
export type UsageChartView = "heatmap" | UsageChartKind;
/** 30D and All open on the calendar or on the chart. */
export type UsageLongRangeView = "heatmap" | "chart";

export interface TokensCostViewProps {
  readonly breakdown: ThreadTokenBreakdown | LedgerTokenBreakdown;
  readonly metric: TokensMetric;
  readonly onMetricChange: (metric: TokensMetric) => void;
  readonly range?: UsageLedgerRange;
  readonly onRangeChange?: (range: UsageLedgerRange) => void;
  readonly chartSeries?: LedgerChartSeries | null;
  /** Today by hour; null when the host sent no hourly rows (the day then shows as one column). */
  readonly hourlySeries?: LedgerChartSeries | null;
  /** The contribution calendar of the 30D or All range. */
  readonly heatmap?: LedgerHeatmap | null;
  readonly chartKind?: UsageChartKind;
  readonly longRangeView?: UsageLongRangeView;
  readonly onChartViewChange?: (view: UsageChartView) => void;
  /** Shown last, after the chart, totals, models and sessions: the machines a fleet ledger covers. */
  readonly machineBreakdown?: ReactNode;
  readonly ledgerGeneratedAt?: string | null;
  readonly timestampFormat?: TimestampFormat;
  readonly timeZone?: string;
  readonly hiddenProviders: ReadonlySet<UsageProviderKind>;
  readonly onClearProviderFilters: () => void;
  readonly priceOverrides: Readonly<Record<string, UsageModelPriceOverride>>;
  readonly onSaveOverride: (model: string, price: UsageModelPriceOverride) => void;
  readonly onDeleteOverride: (model: string) => void;
  readonly onResetOverrides: () => void;
  readonly onOpenThread: (threadId: string) => void;
}

const DEFAULT_VISIBLE_THREADS = 5;

const RANGE_OPTIONS: ReadonlyArray<UsageLedgerRange> = ["today", "7d", "30d", "90d", "all"];

function isUsageLedgerRange(value: string | undefined): value is UsageLedgerRange {
  return (
    value === "today" || value === "7d" || value === "30d" || value === "90d" || value === "all"
  );
}

function isLedgerBreakdown(
  breakdown: ThreadTokenBreakdown | LedgerTokenBreakdown,
): breakdown is LedgerTokenBreakdown {
  return "source" in breakdown && breakdown.source === "ledger";
}

function isExternalCliSession(row: TopThreadUsageRow | LedgerSessionRow): boolean {
  return "isCliSession" in row && row.isCliSession === true;
}

function TotalMetricCell({
  label,
  value,
  sublabel,
}: {
  readonly label: string;
  readonly value: string;
  readonly sublabel?: string | undefined;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <span className="text-xs text-muted-foreground">{label}</span>
      <span className="text-base font-semibold tracking-tight text-foreground tabular-nums">
        {value}
      </span>
      {sublabel ? (
        <span className="truncate text-xs text-muted-foreground tabular-nums">
          {sublabel}
        </span>
      ) : null}
    </div>
  );
}

function ProviderShareRow({
  provider,
  metric,
  totalTokens,
  totalCostUsd,
}: {
  readonly provider: ProviderTokenShare;
  readonly metric: TokensMetric;
  readonly totalTokens: number;
  readonly totalCostUsd: number | null;
}) {
  const color = providerColorForDriver(provider.driver);
  const valueText =
    metric === "tokens"
      ? formatTokens(provider.tokens)
      : provider.costUsd !== null
        ? `${provider.hasEstimatedCost ? "~" : ""}${formatUsd(provider.costUsd)}`
        : "—";
  const share =
    metric === "tokens"
      ? totalTokens > 0
        ? provider.tokens / totalTokens
        : null
      : provider.costUsd !== null && totalCostUsd !== null && totalCostUsd > 0
        ? provider.costUsd / totalCostUsd
        : null;

  return (
    <li className="flex items-center justify-between gap-3 text-xs">
      <span className="flex min-w-0 items-center gap-2">
        <span
          aria-hidden
          className="size-2 shrink-0 rounded-full"
          style={{ backgroundColor: color }}
        />
        <span className="truncate text-foreground">{provider.label}</span>
      </span>
      <span className="flex shrink-0 items-baseline gap-2 tabular-nums">
        <span className="font-medium text-foreground">{valueText}</span>
        {share !== null ? (
          <span className="min-w-[2.5rem] text-right text-muted-foreground">
            {formatPercent(share, 0)}
          </span>
        ) : null}
      </span>
    </li>
  );
}

function TopThreadRow({
  row,
  onOpen,
}: {
  readonly row: TopThreadUsageRow | LedgerSessionRow;
  readonly onOpen: (threadId: string) => void;
}) {
  const t = useWebT();
  const externalCli = isExternalCliSession(row);
  const content = (
    <>
      <ProviderInstanceIcon
        driverKind={asV1DriverKind(row.driver)}
        displayName={row.providerLabel}
        indicatorBackground="var(--surface-card)"
        className="size-5 shrink-0"
        iconClassName="size-3.5 text-foreground/80"
      />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <span className="truncate text-sm font-semibold text-foreground">{row.title}</span>
          {externalCli ? (
            <Badge variant="outline" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
              {t("usage.tokens.cliSession")}
            </Badge>
          ) : row.archived ? (
            <Badge variant="outline" className="text-[length:max(12px,0.75rem)] sm:text-[length:max(12px,0.75rem)]">
              {t("settings.projects.archived")}
            </Badge>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
          <span>{row.providerLabel}</span>
          <span aria-hidden>·</span>
          <span className="truncate font-mono text-xs">{row.model}</span>
          {row.contextPercent !== null ? (
            <>
              <span aria-hidden>·</span>
              <span className="tabular-nums">{t("usage.tokens.context", { percent: Math.round(row.contextPercent) })}</span>
            </>
          ) : null}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-3 text-right">
        <div className="flex flex-col items-end">
          <span className="text-sm font-medium text-foreground tabular-nums">
            {formatTokens(row.totalTokens)}
          </span>
          {row.costUsd !== null ? (
            <span className="text-xs text-muted-foreground tabular-nums">
              {row.costEstimated ? "~" : ""}
              {formatUsd(row.costUsd)}
            </span>
          ) : null}
        </div>
        {externalCli ? null : (
          <ChevronRightIcon className="size-4 text-muted-foreground" aria-hidden />
        )}
      </div>
    </>
  );

  if (externalCli) {
    return (
      <li className="list-none">
        <div
          data-usage-session-row={row.threadId}
          className="flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left"
        >
          {content}
        </div>
      </li>
    );
  }

  return (
    <li className="list-none">
      <button
        type="button"
        data-usage-thread-row={row.threadId}
        onClick={() => onOpen(row.threadId)}
        className="flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left transition-colors hover:bg-accent/55 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        {content}
      </button>
    </li>
  );
}

export function TokensCostView({
  breakdown,
  metric,
  onMetricChange,
  range = "7d",
  onRangeChange,
  chartSeries = null,
  hourlySeries = null,
  heatmap = null,
  chartKind = "bar",
  longRangeView = "heatmap",
  onChartViewChange,
  machineBreakdown = null,
  ledgerGeneratedAt = null,
  timestampFormat = "locale",
  timeZone = "UTC",
  hiddenProviders,
  onClearProviderFilters,
  priceOverrides,
  onSaveOverride,
  onDeleteOverride,
  onResetOverrides,
  onOpenThread,
}: TokensCostViewProps) {
  const t = useWebT();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [prefillModel, setPrefillModel] = useState<string | null>(null);
  const [showAllThreads, setShowAllThreads] = useState(false);

  const ledger = isLedgerBreakdown(breakdown);
  const cacheWriteTokens = ledger ? breakdown.totalCacheWriteTokens : 0;
  const overrideCount = Object.keys(priceOverrides).length;
  const activeModels = [...new Set(breakdown.models.map((row) => row.model))];

  const openModelPrices = (model: string | null) => {
    setPrefillModel(model);
    setDialogOpen(true);
  };

  const sortedProviders = [...breakdown.providers].sort((left, right) => {
    if (metric === "cost") {
      const leftCost = left.costUsd ?? -1;
      const rightCost = right.costUsd ?? -1;
      if (rightCost !== leftCost) return rightCost - leftCost;
    }
    if (right.tokens !== left.tokens) return right.tokens - left.tokens;
    return left.label.localeCompare(right.label);
  });

  const segmentLabels = { Input: t("usage.tokens.input"), "Cache read": t("usage.tokens.cacheRead"), "Cache write": t("usage.tokens.cacheWrite"), Output: t("usage.tokens.output"), Other: t("common.memoryTreeGroupOther") } as Record<string, string>;
  const localizeSegments = (segments: ReturnType<typeof costTypeSegments>) => segments.map((segment) => ({ ...segment, label: segmentLabels[segment.label] ?? segment.label }));
  const tokenSegments = localizeSegments(tokenTypeSegments({
    uncachedInputTokens: breakdown.totalUncachedInputTokens,
    cachedInputTokens: breakdown.totalCachedInputTokens,
    cacheCreationTokens: cacheWriteTokens,
    outputTokens: breakdown.totalOutputTokens,
  }));
  const hasTokenSegments = tokenSegments.some((segment) => segment.value > 0);

  const costSegments = localizeSegments(costTypeSegments(breakdown.categoryCostUsd));
  const hasCostSegments =
    breakdown.totalCostUsd !== null &&
    breakdown.totalCostUsd > 0 &&
    costSegments.some((segment) => segment.value > 0);

  const cacheHitAside =
    breakdown.cacheHitRate !== null ? (
      <span className="text-xs text-muted-foreground tabular-nums">
        {t("usage.tokens.cacheHitPercent", { percent: formatPercent(breakdown.cacheHitRate) })}
      </span>
    ) : null;

  const maxModelTokens = breakdown.models.reduce(
    (max, row) => (row.totalTokens > max ? row.totalTokens : max),
    0,
  );

  const visibleThreads = showAllThreads
    ? breakdown.topThreads
    : breakdown.topThreads.slice(0, DEFAULT_VISIBLE_THREADS);

  const heroValue =
    metric === "tokens"
      ? formatTokens(breakdown.totalTokens)
      : breakdown.totalCostUsd !== null
        ? `${breakdown.hasEstimatedCost ? "~" : ""}${formatUsd(breakdown.totalCostUsd)}`
        : "—";

  const truncated = ledger && breakdown.sessionCountTruncated === true;
  const one = breakdown.threadCount === 1 && !truncated;
  const count = truncated
    ? `${formatCount(breakdown.threadCount)}+`
    : formatCount(breakdown.threadCount);
  const costKey = ledger
    ? breakdown.hasEstimatedCost ? (one ? "usage.tokens.estSessionOne" : "usage.tokens.estSessionOther") : (one ? "usage.tokens.reportSessionOne" : "usage.tokens.reportSessionOther")
    : breakdown.hasEstimatedCost ? (one ? "usage.tokens.estThreadOne" : "usage.tokens.estThreadOther") : (one ? "usage.tokens.reportThreadOne" : "usage.tokens.reportThreadOther");
  const heroSubtitle = metric === "tokens"
    ? t(ledger ? (one ? "usage.tokens.heroSessionOne" : "usage.tokens.heroSessionOther") : (one ? "usage.tokens.heroThreadOne" : "usage.tokens.heroThreadOther"), { count })
    : breakdown.totalCostUsd === null ? t("usage.tokens.setPrices") : t(costKey, { count });

  const longRange = range === "30d" || range === "all";
  const showHeatmap = ledger && longRange && longRangeView === "heatmap" && heatmap !== null;
  const hourly = range === "today" && hourlySeries !== null;
  const series = hourly ? hourlySeries : chartSeries;
  const hasSeries = series !== null && series.days.length > 0 && series.providers.length > 0;
  const chartView: UsageChartView = showHeatmap ? "heatmap" : chartKind;
  const viewOptions: ReadonlyArray<UsageChartView> =
    ledger && longRange && heatmap !== null ? ["heatmap", "line", "bar"] : ["line", "bar"];
  const chartHeading = showHeatmap
    ? metric === "cost" ? t("usage.heatmap.costTitle") : t("usage.heatmap.tokensTitle")
    : hourly
      ? metric === "cost" ? t("usage.chart.hourlyCost") : t("usage.chart.hourlyTokens")
      : metric === "cost" ? t("usage.tokens.dailyCost") : t("usage.tokens.dailyTokens");

  const scannedLabel =
    ledgerGeneratedAt !== null && Number.isFinite(Date.parse(ledgerGeneratedAt))
      ? formatShortTimestamp(ledgerGeneratedAt, timestampFormat)
      : null;

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <ToggleGroup
            aria-label={t("usage.tokens.metricAria")}
            variant="segmented"
            value={[metric]}
            onValueChange={(next) => {
              const picked = next[0];
              if (picked === "tokens" || picked === "cost") {
                onMetricChange(picked);
              }
            }}
          >
            <Toggle value="tokens">{t("usage.tokens.tokens")}</Toggle>
            <Toggle value="cost">{t("context.cost")}</Toggle>
          </ToggleGroup>

          {ledger && onRangeChange ? (
            <ToggleGroup
              aria-label={t("usage.tokens.rangeAria")}
              data-usage-range-selector=""
              variant="segmented"
              value={[range]}
              onValueChange={(next) => {
                const picked = next[0];
                if (isUsageLedgerRange(picked)) {
                  onRangeChange(picked);
                }
              }}
            >
              {RANGE_OPTIONS.map((option) => (
                <Toggle key={option} value={option}>
                  {t(({ today: "common.generalSnoozeWhenToday", "7d": "usage.tokens.range7", "30d": "usage.tokens.range30", "90d": "usage.tokens.range90", all: "fleet.filter.all" } as const)[option])}
                </Toggle>
              ))}
            </ToggleGroup>
          ) : null}
        </div>

        <Button
          size="xs"
          variant="ghost-muted"
          data-usage-model-prices-trigger=""
          onClick={() => openModelPrices(null)}
        >
          {overrideCount > 0 ? t(overrideCount === 1 ? "usage.tokens.modelPricesOne" : "usage.tokens.modelPricesOther", { count: formatCount(overrideCount) }) : t("usage.prices.title")}
        </Button>
      </div>

      {breakdown.totalTokens === 0 ? (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 py-6 text-sm text-muted-foreground"
        >
          <span>
            {ledger
              ? t("usage.tokens.emptyCli")
              : t("usage.tokens.emptyThreads")}
          </span>
          {hiddenProviders.size > 0 ? (
            <Button size="xs" variant="outline" onClick={onClearProviderFilters}>
              {t("pulls.resetFilters")}
            </Button>
          ) : null}
        </div>
      ) : (
        <>
          <section
            aria-label={t("usage.tokens.overview")}
            className="grid grid-cols-1 gap-6 rounded-(--radius-card) bg-(--surface-card) p-4 lg:grid-cols-[minmax(0,20rem)_minmax(0,1fr)] xl:grid-cols-[minmax(0,22rem)_minmax(0,1fr)] lg:items-start"
          >
            <div className="flex min-w-0 flex-col gap-4">
              <div className="flex flex-col gap-1">
                <span className="text-3xl font-semibold tracking-tight text-foreground tabular-nums">
                  {heroValue}
                </span>
                <span className="text-xs text-muted-foreground tabular-nums">{heroSubtitle}{metric === "cost" && breakdown.totalCostUsd !== null && breakdown.unpricedShare > 0 ? ` · ${t("usage.tokens.unpricedShare", { percent: formatPercent(breakdown.unpricedShare, 0) })}` : null}</span>
              </div>

              {sortedProviders.length > 0 ? (
                <ul aria-label={t("usage.tokens.byProvider")} className="flex flex-col gap-1.5">
                  {sortedProviders.map((provider) => (
                    <ProviderShareRow
                      key={provider.providerKind ?? provider.driver}
                      provider={provider}
                      metric={metric}
                      totalTokens={breakdown.totalTokens}
                      totalCostUsd={breakdown.totalCostUsd}
                    />
                  ))}
                </ul>
              ) : null}
            </div>

            <div className="min-w-0">
              {metric === "tokens" ? (
                hasTokenSegments ? (
                  <UsageShareBar
                    label={t("usage.tokens.byType")}
                    segments={tokenSegments}
                    format={formatTokens}
                    aside={cacheHitAside}
                  />
                ) : (
                  <div className="flex flex-col gap-1">
                    <h3 className="text-sm font-medium text-foreground">{t("usage.tokens.byType")}</h3>
                    <p className="text-xs text-muted-foreground">
                      {t("usage.tokens.noSplit")}
                    </p>
                  </div>
                )
              ) : hasCostSegments ? (
                <UsageShareBar
                  label={t("usage.tokens.byType")}
                  segments={costSegments}
                  format={formatUsd}
                  aside={cacheHitAside}
                />
              ) : (
                <div className="flex flex-col gap-1">
                  <div className="flex items-baseline justify-between gap-3">
                    <h3 className="text-sm font-medium text-foreground">{t("usage.tokens.byType")}</h3>
                    {cacheHitAside}
                  </div>
                  <p className="text-xs text-muted-foreground">
                    {t("usage.tokens.noPrices")}
                  </p>
                </div>
              )}
            </div>
          </section>

          {showHeatmap || hasSeries ? (
            <section
              aria-label={t("usage.tokens.dailyChart")}
              data-usage-daily-chart=""
              data-usage-chart-view={chartView}
              className="flex flex-col gap-2"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h2 className="px-1 text-xs font-medium text-muted-foreground">{chartHeading}</h2>
                {onChartViewChange ? (
                  <ToggleGroup
                    aria-label={t("usage.chart.viewAria")}
                    data-usage-chart-view-selector=""
                    variant="segmented"
                    value={[chartView]}
                    onValueChange={(next) => {
                      const picked = next[0];
                      if (picked === "heatmap" || picked === "line" || picked === "bar") onChartViewChange(picked);
                    }}
                  >
                    {viewOptions.map((option) => (
                      <Toggle key={option} value={option}>
                        {t(({ heatmap: "usage.chart.heatmap", line: "usage.chart.line", bar: "usage.chart.bar" } as const)[option])}
                      </Toggle>
                    ))}
                  </ToggleGroup>
                ) : null}
              </div>
              {showHeatmap ? (
                <UsageTokenHeatmap heatmap={heatmap} metric={metric} />
              ) : series !== null ? (
                <UsageDailyChart
                  providers={series.providers}
                  days={series.days}
                  daily={series.daily}
                  metric={metric}
                  kind={chartKind}
                  hourly={hourly}
                  onOpenModelPrices={() => openModelPrices(null)}
                />
              ) : null}
            </section>
          ) : null}

          <section
            aria-label={t("usage.tokens.totals")}
            className="grid grid-cols-2 gap-4 rounded-(--radius-card) bg-(--surface-card) p-4 sm:grid-cols-5"
          >
            <TotalMetricCell
              label={t("usage.tokens.processed")}
              value={formatTokens(breakdown.totalTokens)}
              sublabel={
                breakdown.totalReasoningTokens > 0
                  ? t("usage.tokens.reasoning", { count: formatTokens(breakdown.totalReasoningTokens) })
                  : undefined
              }
            />
            <TotalMetricCell
              label={t("usage.tokens.cachedInput")}
              value={formatTokens(breakdown.totalCachedInputTokens)}
              sublabel={
                cacheWriteTokens > 0 ? t("usage.tokens.cacheWriteCount", { count: formatTokens(cacheWriteTokens) }) : undefined
              }
            />
            <TotalMetricCell
              label={t("usage.tokens.uncachedInput")}
              value={formatTokens(breakdown.totalUncachedInputTokens)}
            />
            <TotalMetricCell label={t("usage.tokens.output")} value={formatTokens(breakdown.totalOutputTokens)} />
            <TotalMetricCell
              label={breakdown.hasEstimatedCost ? t("usage.tokens.estimatedCost") : t("usage.tokens.reportedCost")}
              value={
                breakdown.totalCostUsd !== null
                  ? `${breakdown.hasEstimatedCost ? "~" : ""}${formatUsd(breakdown.totalCostUsd)}`
                  : "—"
              }
              sublabel={
                breakdown.totalCacheSavingsUsd >= 0.005
                  ? t("usage.tokens.saved", { amount: formatUsd(breakdown.totalCacheSavingsUsd) })
                  : undefined
              }
            />
          </section>

          {breakdown.models.length > 0 ? (
            <section aria-label={t("usage.tokens.modelAria")} className="flex flex-col gap-2.5">
              <h2 className="px-1 text-xs font-medium text-muted-foreground">{t("usage.tokens.byModel")}</h2>
              <div className="overflow-x-auto rounded-(--radius-card) bg-(--surface-card) px-4 py-1.5">
                <table className="w-full border-collapse text-xs">
                  <thead>
                    <tr className="border-b border-border/60 text-left text-muted-foreground">
                      <th scope="col" className="py-2 pr-3 font-medium">{t("settings.projects.modelLabel")}</th>
                      <th scope="col" className="px-3 py-2 font-medium">{t("common.secretsScopesProvider")}</th>
                      <th scope="col" className="px-3 py-2 text-right font-medium">
                        {ledger ? t("usage.tokens.sessions") : t("nav.threads")}
                      </th>
                      <th scope="col" className="px-3 py-2 text-right font-medium">{t("usage.tokens.tokens")}</th>
                      <th scope="col" className="px-3 py-2 text-right font-medium">{t("usage.tokens.cacheHit")}</th>
                      <th scope="col" className="py-2 pl-3 text-right font-medium">{t("context.cost")}</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border/50">
                    {breakdown.models.map((row) => {
                      const peakRatio =
                        maxModelTokens > 0
                          ? Math.max(2, Math.round((row.totalTokens / maxModelTokens) * 100))
                          : 0;
                      const providerColor = providerColorForDriver(row.driver);
                      return (
                        <tr key={row.key}>
                          <td className="py-2.5 pr-3 font-mono text-xs text-foreground">
                            {row.model}
                          </td>
                          <td className="px-3 py-2.5 text-muted-foreground">
                            <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
                              <span
                                aria-hidden
                                className="size-1.5 shrink-0 rounded-full"
                                style={{ backgroundColor: providerColor }}
                              />
                              {row.providerLabel}
                            </span>
                          </td>
                          <td className="px-3 py-2.5 text-right tabular-nums text-muted-foreground">
                            {formatCount(row.threadCount)}
                          </td>
                          <td className="px-3 py-2.5 text-right tabular-nums">
                            <div className="ml-auto flex max-w-[7rem] flex-col items-end gap-1">
                              <span className="font-medium text-foreground">
                                {formatTokens(row.totalTokens)}
                              </span>
                              <div
                                aria-hidden
                                className="h-1 w-full overflow-hidden rounded-full bg-muted/70"
                              >
                                <div
                                  className="ml-auto h-full rounded-full bg-foreground/35"
                                  style={{ width: `${peakRatio}%` }}
                                />
                              </div>
                            </div>
                          </td>
                          <td className="px-3 py-2.5 text-right tabular-nums text-muted-foreground">
                            {row.cacheHitRate !== null ? formatPercent(row.cacheHitRate) : "—"}
                          </td>
                          <td className="py-2.5 pl-3 text-right tabular-nums">
                            {row.costUsd !== null ? (
                              <span className="text-foreground">
                                {row.costEstimated ? "~" : ""}
                                {formatUsd(row.costUsd)}
                              </span>
                            ) : (
                              <InlineButton
                                tone="muted"
                                data-usage-unpriced-model={row.model}
                                onClick={() => openModelPrices(row.model)}
                              >
                                {t("usage.tokens.unpriced")}
                              </InlineButton>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </section>
          ) : null}

          {breakdown.topThreads.length > 0 ? (
            <section
              aria-label={ledger ? t("usage.tokens.topSessions") : t("usage.tokens.topThreads")}
              className="flex flex-col gap-2"
            >
              <div className="flex items-baseline justify-between gap-2">
                <h2 className="px-1 text-xs font-medium text-muted-foreground">
                  {ledger ? t("usage.tokens.topSessions") : t("usage.tokens.topThreads")}
                </h2>
                {breakdown.topThreads.length > DEFAULT_VISIBLE_THREADS ? (
                  <Button
                    size="xs"
                    variant="ghost-muted"
                    onClick={() => setShowAllThreads((prev) => !prev)}
                  >
                    {showAllThreads
                      ? t("usage.tokens.showFewer")
                      : t("usage.tokens.showAll", { count: formatCount(breakdown.topThreads.length) })}
                  </Button>
                ) : null}
              </div>
              <ul
                aria-label={ledger ? t("usage.tokens.topSessionsAria") : t("usage.tokens.topThreadsAria")}
                className="flex flex-col gap-0.5 rounded-(--radius-card) bg-(--surface-card) p-1.5"
              >
                {visibleThreads.map((row) => (
                  <TopThreadRow key={row.threadId} row={row} onOpen={onOpenThread} />
                ))}
              </ul>
            </section>
          ) : null}

          {/* A fleet can list dozens of machines, so they go last and never push the chart below the fold. */}
          {machineBreakdown}
        </>
      )}

      <p data-usage-history-notice="" className="pt-2 text-xs text-muted-foreground/80">
        {ledger
          ? scannedLabel ? t("usage.tokens.ledgerScanned", { time: scannedLabel }) : t("usage.tokens.ledgerNotice")
          : t("usage.tokens.liveNotice")}
      </p>

      <ModelPricesDialog
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        initialModel={prefillModel}
        overrides={priceOverrides}
        suggestedModels={activeModels}
        onSave={onSaveOverride}
        onDelete={onDeleteOverride}
        onResetAll={onResetOverrides}
      />
    </div>
  );
}
