import type { ScopedUsageLedger } from "@goat2/client";
import {
  buildLedgerHeatmap,
  buildLedgerHourlyChartSeries,
  buildUsageSummaryFromLedgerSnapshot,
  type Goat2UsageLedgerTarget,
  type LedgerHeatmap,
} from "@goat2/client-runtime/goat2/usage-ledger";
import { EnvironmentId, USAGE_CONTRACT_VERSION, type UsageSummaryInput } from "@goat2/contracts";
import { mergeUsage, type DailyTotals, type MergedUsage } from "@goat2/shared/usageMerge";

import { trimLeadingIdleDays } from "../usageChartData";
import type { UsageRange } from "./usageRange";

/** The wire types of a scoped answer (@goat2/contracts-rs), read through @goat2/client's ScopedUsageLedger. */
export type UsageLedgerScopeReport = ScopedUsageLedger["scope"];
export type UsageLedgerMachineReport = UsageLedgerScopeReport["machines"][number];
export type MachineRef = UsageLedgerMachineReport["machine"];
export type UsageLedgerAggregate = NonNullable<UsageLedgerMachineReport["totals"]>["today"];

/**
 * Whose usage Tokens & cost shows: the machines this phone connects to (each read on its own and added up), every
 * machine a connected host reaches (its fleet, merged by that host), or one machine read through that host.
 */
export type UsageScope =
  | { readonly kind: "connected" }
  | { readonly kind: "fleet" }
  | { readonly kind: "machine"; readonly machine: MachineRef };

export const CONNECTED_SCOPE: UsageScope = { kind: "connected" };

export function usageScopeTarget(scope: UsageScope): Goat2UsageLedgerTarget | null {
  if (scope.kind === "connected") return null;
  return scope.kind === "fleet" ? { fleet: true } : { machine: scope.machine };
}

/** The machine's own totals for the range, from the scope report (reporting machines only). */
export function machineRangeTotals(
  report: UsageLedgerMachineReport,
  range: UsageRange,
): UsageLedgerAggregate | null {
  const totals = report.totals;
  if (report.status !== "reporting" || totals === undefined) return null;
  return range === "1d"
    ? totals.today
    : range === "7d"
      ? totals.week7d
      : range === "30d"
        ? totals.month30d
        : totals.all;
}

/** The report entry of the selected machine, or null when the answer does not list it. */
export function machineReportOf(
  ledger: ScopedUsageLedger,
  nodeId: string,
): UsageLedgerMachineReport | null {
  return ledger.scope.machines.find((entry) => entry.machine.nodeId === nodeId) ?? null;
}

export interface ScopedLedgerUsage {
  /** Totals, providers and models in the shape the connected-machines view reads. */
  readonly merged: MergedUsage;
  /** The chart's columns: 24 hours ("00".."23") on 1D when the ledger has hourly rows, else days. */
  readonly chartKeys: readonly string[];
  readonly chartTotals: readonly DailyTotals[];
  readonly hourly: boolean;
  /** The contribution calendar of 30D and All. */
  readonly heatmap: LedgerHeatmap | null;
}

const SCOPE_ENVIRONMENT = EnvironmentId.make("usage-ledger-scope");

/**
 * What the screen draws from a scoped ledger. 1D reads today's hourly rows; a merged fleet with any machine on an
 * older build sends none, and the day then shows as one column (never a partial hourly chart next to full totals).
 */
export function scopedLedgerUsage(input: {
  readonly ledger: ScopedUsageLedger;
  readonly range: UsageRange;
  readonly window: UsageSummaryInput;
  readonly days: readonly string[];
  readonly metric: "tokens" | "cost";
  readonly nowMs: number;
  readonly label: string;
}): ScopedLedgerUsage {
  const { snapshot } = input.ledger;
  const summary = buildUsageSummaryFromLedgerSnapshot({
    snapshot,
    hostId: SCOPE_ENVIRONMENT,
    now: input.nowMs,
    timeZone: input.window.timeZone,
    sinceDay: input.window.sinceDay,
    untilDay: input.window.untilDay,
    resolution: "day",
  });
  const merged = mergeUsage(
    [{ environmentId: SCOPE_ENVIRONMENT, label: input.label, summary }],
    USAGE_CONTRACT_VERSION,
  );
  const hours = input.range === "1d" ? buildLedgerHourlyChartSeries(snapshot.today) : null;
  const heatmapRange = input.range === "30d" || input.range === "all" ? input.range : null;
  const heatmapBucket = input.range === "30d" ? snapshot.month30d : snapshot.all;
  return {
    merged,
    chartKeys: hours !== null ? hours.days : trimLeadingIdleDays(input.days, merged.daily, input.range === "all"),
    chartTotals: hours !== null ? hours.daily : merged.daily,
    hourly: hours !== null,
    heatmap:
      heatmapRange === null
        ? null
        : buildLedgerHeatmap(heatmapBucket, {
            range: heatmapRange,
            metric: input.metric,
            nowMs: input.nowMs,
            timeZone: input.window.timeZone,
          }),
  };
}
