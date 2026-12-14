// What a phone's Usage > Tokens & cost draws from a GOAT 2 CLI usage ledger: the v1 summary projection its sections
// read, the hourly series of today (1D), and the contribution calendar of 30D and All, shared with the web page's
// model (@goat2/usage-model) so both clients count and grade the same way.
import {
  buildLedgerHeatmap,
  buildLedgerHeatmapWithResolver,
  buildLedgerHourlyChartSeries,
  type LedgerHeatmap,
} from "@goat2/usage-model";
import type { UsageLedgerAggregate, UsageLedgerBucket } from "@goat2/contracts-rs";

export { mapProviderUsageWindowToV1 } from "@goat2/usage-model";
export { GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD, type Goat2FleetUsageUpdate } from "./usageMethods.ts";
export { buildUsageSummaryFromLedgerSnapshot } from "./usageMethods.ts";
export {
  GOAT2_SCOPED_USAGE_LEDGER_METHOD,
  type Goat2ScopedUsageLedgerInput,
  type Goat2ScopedUsageLedgerResult,
  type Goat2UsageLedgerTarget,
} from "./scopedUsageLedger.ts";
export { buildLedgerHeatmap, buildLedgerHourlyChartSeries };
export type { HeatmapDay, HeatmapGrade, HeatmapMonthMarker, LedgerHeatmap } from "@goat2/usage-model";

export interface DayTotal {
  readonly day: string;
  readonly totalTokens: number;
  readonly costUsd: number;
}

const ZERO_AGGREGATE: UsageLedgerAggregate = {
  eventCount: 0,
  inputTokens: 0,
  cacheReadTokens: 0,
  cacheWriteTokens: 0,
  outputTokens: 0,
  reasoningTokens: 0,
  totalTokens: 0,
  cacheHitRate: 0,
  estimatedCostUsd: 0,
  effectiveCostUsd: 0,
  pricedEventCount: 0,
  unpricedEventCount: 0,
};

/**
 * The calendar of per-day totals that did not come from one ledger (several connected machines' summaries merged):
 * the same grid, quartile grades and month labels as {@link buildLedgerHeatmap}. Sessions per day are unknown here.
 */
export function buildDayTotalsHeatmap(
  days: ReadonlyArray<DayTotal>,
  options: { readonly range: "30d" | "all"; readonly metric: "tokens" | "cost"; readonly nowMs: number; readonly timeZone: string },
): LedgerHeatmap {
  const bucket: UsageLedgerBucket = {
    window: "all",
    totals: ZERO_AGGREGATE,
    byProvider: [],
    byModel: [],
    byDay: days.map((entry) => ({
      day: entry.day,
      provider: "codex",
      aggregate: { ...ZERO_AGGREGATE, totalTokens: entry.totalTokens, effectiveCostUsd: entry.costUsd },
    })),
    bySession: [],
  };
  // One row per day: the provider only feeds the hidden-provider filter, which this calendar does not apply.
  return buildLedgerHeatmapWithResolver(bucket, () => "codex", options);
}
