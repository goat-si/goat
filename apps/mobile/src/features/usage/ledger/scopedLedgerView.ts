import type { ScopedUsageLedger } from "@goat2/client";
import {
  buildLedgerHeatmap,
  buildLedgerHourlyChartSeries,
  buildUsageSummaryFromLedgerSnapshot,
  type Goat2UsageLedgerTarget,
  type LedgerHeatmap,
} from "@goat2/client-runtime/goat2/usage-ledger";
import { EnvironmentId, USAGE_CONTRACT_VERSION } from "@goat2/contracts";
import { enumerateDays } from "@goat2/shared/usageFormat";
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
/** Day columns All can draw: the 731 days a host keeps. */
const ALL_DAYS = 731;

function shiftDayKey(day: string, delta: number): string {
  return new Date(Date.parse(`${day}T00:00:00Z`) + delta * 86_400_000).toISOString().slice(0, 10);
}

function todayKey(nowMs: number, timeZone: string): string {
  try {
    return new Intl.DateTimeFormat("en-CA", { timeZone, year: "numeric", month: "2-digit", day: "2-digit" }).format(
      new Date(nowMs),
    );
  } catch {
    return new Date(nowMs).toISOString().slice(0, 10);
  }
}

const RANGE_DAYS: Record<Exclude<UsageRange, "all">, number> = { "1d": 1, "7d": 7, "30d": 30 };

type LedgerSnapshot = ScopedUsageLedger["snapshot"];
type LedgerBucket = LedgerSnapshot["today"];

/** The host's own window for a range (its days are keyed in its zone), as the web page picks it. */
export function ledgerBucketOf(snapshot: LedgerSnapshot, range: UsageRange): LedgerBucket {
  return range === "1d"
    ? snapshot.today
    : range === "7d"
      ? snapshot.week7d
      : range === "30d"
        ? snapshot.month30d
        : snapshot.all;
}

/** Projects one host window as the v1 summary the sections read, over that window's own rows. */
function projectWindow(snapshot: LedgerSnapshot, bucket: LedgerBucket, nowMs: number, label: string) {
  const summary = buildUsageSummaryFromLedgerSnapshot({
    snapshot: { ...snapshot, all: bucket },
    hostId: SCOPE_ENVIRONMENT,
    now: nowMs,
  });
  return mergeUsage([{ environmentId: SCOPE_ENVIRONMENT, label, summary }], USAGE_CONTRACT_VERSION);
}

/**
 * What the screen draws from a scoped ledger, in the host's own windows (never re-cut by the phone's dates, which
 * can sit on the other side of midnight). Totals, providers and models come from the window's model rows, so All
 * counts all time even past the 731 day rows a host keeps; the chart and calendar use the day rows. 1D reads today's
 * hourly rows; a merged fleet with any machine on an older build sends none, and the day then shows as one column
 * (never a partial hourly chart next to full totals).
 */
export function scopedLedgerUsage(input: {
  readonly ledger: ScopedUsageLedger;
  readonly range: UsageRange;
  readonly metric: "tokens" | "cost";
  readonly nowMs: number;
  readonly timeZone: string;
  readonly label: string;
}): ScopedLedgerUsage {
  const { snapshot } = input.ledger;
  const bucket = ledgerBucketOf(snapshot, input.range);
  // Without day rows the projection reads the window's model rows, which cover the whole window.
  const totals = projectWindow(snapshot, { ...bucket, byDay: [] }, input.nowMs, input.label);
  const days = projectWindow(snapshot, bucket, input.nowMs, input.label).daily;
  const merged: MergedUsage = { ...totals, daily: days, hourly: [] };
  const hours = input.range === "1d" ? buildLedgerHourlyChartSeries(snapshot.today) : null;
  const heatmapRange = input.range === "30d" || input.range === "all" ? input.range : null;
  const heatmapBucket = input.range === "30d" ? snapshot.month30d : snapshot.all;
  // Day columns end on the host's latest day, so a host ahead of the phone's midnight keeps its newest column.
  const lastDay = days.reduce((latest, day) => (day.day > latest ? day.day : latest), "");
  const untilDay = lastDay !== "" ? lastDay : todayKey(input.nowMs, input.timeZone);
  const span = input.range === "all" ? ALL_DAYS : RANGE_DAYS[input.range];
  const dayKeys = enumerateDays(shiftDayKey(untilDay, 1 - span), untilDay);
  return {
    merged,
    chartKeys: hours !== null ? hours.days : trimLeadingIdleDays(dayKeys, days, input.range === "all"),
    chartTotals: hours !== null ? hours.daily : days,
    hourly: hours !== null,
    heatmap:
      heatmapRange === null
        ? null
        : buildLedgerHeatmap(heatmapBucket, {
            range: heatmapRange,
            metric: input.metric,
            nowMs: input.nowMs,
            timeZone: input.timeZone,
          }),
  };
}
