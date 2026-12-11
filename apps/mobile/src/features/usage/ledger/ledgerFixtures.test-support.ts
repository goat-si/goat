// Scoped usage ledger answers for the Usage screen tests (query_usage with machine or fleet, #5272 wire shape).
import type { ScopedUsageLedger } from "@goat2/client";

type Bucket = ScopedUsageLedger["snapshot"]["today"];
type Aggregate = Bucket["totals"];
type MachineReport = ScopedUsageLedger["scope"]["machines"][number];

export function aggregate(totalTokens: number, costUsd: number): Aggregate {
  return {
    eventCount: totalTokens > 0 ? 1 : 0,
    inputTokens: Math.round(totalTokens * 0.6),
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: totalTokens - Math.round(totalTokens * 0.6),
    reasoningTokens: 0,
    totalTokens,
    cacheHitRate: 0,
    estimatedCostUsd: costUsd,
    effectiveCostUsd: costUsd,
    pricedEventCount: totalTokens > 0 ? 1 : 0,
    unpricedEventCount: 0,
  };
}

export interface DayRow {
  readonly day: string;
  readonly provider: string;
  readonly tokens: number;
  readonly cost: number;
}

export function bucket(
  window: Bucket["window"],
  days: readonly DayRow[],
  hours?: ReadonlyArray<{ readonly hour: string; readonly provider: string; readonly tokens: number; readonly cost: number }>,
): Bucket {
  const tokens = days.reduce((sum, row) => sum + row.tokens, 0);
  const cost = days.reduce((sum, row) => sum + row.cost, 0);
  const providers = [...new Set(days.map((row) => row.provider))];
  const byProvider = providers.map((provider) => {
    const rows = days.filter((row) => row.provider === provider);
    return {
      provider,
      aggregate: aggregate(
        rows.reduce((sum, row) => sum + row.tokens, 0),
        rows.reduce((sum, row) => sum + row.cost, 0),
      ),
    };
  });
  return {
    window,
    totals: aggregate(tokens, cost),
    byProvider,
    byModel: byProvider.map((row) => ({
      provider: row.provider,
      model: row.provider === "claude" ? "claude-opus" : "gpt-5.5",
      aggregate: row.aggregate,
    })),
    byDay: days.map((row) => ({ day: row.day, provider: row.provider, sessionCount: 1, aggregate: aggregate(row.tokens, row.cost) })),
    bySession: [],
    ...(hours === undefined
      ? {}
      : {
          byHour: hours.map((row) => ({
            hour: row.hour,
            provider: row.provider,
            sessionCount: 1,
            aggregate: aggregate(row.tokens, row.cost),
          })),
        }),
  } as Bucket;
}

/** A ledger whose today is `today` (YYYY-MM-DD); `hours` absent mimics a fleet with an older machine. */
export function snapshotOf(input: {
  readonly today: string;
  readonly days: readonly DayRow[];
  readonly hours?: ReadonlyArray<{ readonly hour: string; readonly provider: string; readonly tokens: number; readonly cost: number }>;
}): ScopedUsageLedger["snapshot"] {
  const todayRows = input.days.filter((row) => row.day === input.today);
  return {
    generatedAt: `${input.today}T09:00:00Z`,
    today: bucket("today", todayRows, input.hours),
    week7d: bucket("week7d", input.days.filter((row) => row.day > shiftDay(input.today, -7))),
    month30d: bucket("month30d", input.days.filter((row) => row.day > shiftDay(input.today, -30))),
    all: bucket("all", input.days),
  } as ScopedUsageLedger["snapshot"];
}

export function shiftDay(day: string, delta: number): string {
  const ms = Date.parse(`${day}T00:00:00Z`) + delta * 86_400_000;
  return new Date(ms).toISOString().slice(0, 10);
}

export function reporting(nodeId: string, name: string, tokens: number, cost: number): MachineReport {
  const totals = aggregate(tokens, cost);
  return {
    machine: { nodeId, name },
    status: "reporting",
    generatedAt: "2026-12-11T09:00:00Z",
    totals: { today: totals, week7d: totals, month30d: totals, all: totals },
  };
}

export function notReporting(nodeId: string, name: string, status: "unreachable" | "unsupported"): MachineReport {
  return { machine: { nodeId, name }, status };
}

export function scopedLedger(
  snapshot: ScopedUsageLedger["snapshot"],
  machines: readonly MachineReport[],
  omittedMachines = 0,
): ScopedUsageLedger {
  return { snapshot, scope: { machines: [...machines], omittedMachines } };
}
