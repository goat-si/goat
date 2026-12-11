// The demo host's scoped usage ledgers (query_usage with machine or fleet, host status remoteUsageLedger): other
// machines' ledgers by node id, answered with the scope report goat2-host sends, and the fleet merged row by row as
// goat2-host's usage_ledger/fleet.rs does (sums by window, day, hour, provider, model and session).
import type {
  MachineRef,
  UsageLedgerAggregate,
  UsageLedgerBucket,
  UsageLedgerMachineReport,
  UsageLedgerScopeReport,
  UsageLedgerSnapshot,
} from "@goat2/contracts-rs";

/** One machine's ledger, or why it has none. */
export type FakeMachineLedger = UsageLedgerSnapshot | "unreachable" | "unsupported";

function addAggregates(a: UsageLedgerAggregate, b: UsageLedgerAggregate): UsageLedgerAggregate {
  const input = a.inputTokens + b.inputTokens;
  const read = a.cacheReadTokens + b.cacheReadTokens;
  const write = a.cacheWriteTokens + b.cacheWriteTokens;
  const reported = a.reportedCostUsd === undefined && b.reportedCostUsd === undefined ? undefined : (a.reportedCostUsd ?? 0) + (b.reportedCostUsd ?? 0);
  return {
    eventCount: a.eventCount + b.eventCount,
    inputTokens: input,
    cacheReadTokens: read,
    cacheWriteTokens: write,
    outputTokens: a.outputTokens + b.outputTokens,
    reasoningTokens: a.reasoningTokens + b.reasoningTokens,
    totalTokens: a.totalTokens + b.totalTokens,
    cacheHitRate: input + read + write === 0 ? 0 : read / (input + read + write),
    estimatedCostUsd: a.estimatedCostUsd + b.estimatedCostUsd,
    ...(reported !== undefined ? { reportedCostUsd: reported } : {}),
    effectiveCostUsd: a.effectiveCostUsd + b.effectiveCostUsd,
    pricedEventCount: a.pricedEventCount + b.pricedEventCount,
    unpricedEventCount: a.unpricedEventCount + b.unpricedEventCount,
  };
}

function mergeRows<T extends { readonly aggregate: UsageLedgerAggregate }>(rows: readonly T[], key: (row: T) => string, merge?: (into: T, row: T) => T): T[] {
  const byKey = new Map<string, T>();
  for (const row of rows) {
    const k = key(row);
    const prev = byKey.get(k);
    if (prev === undefined) byKey.set(k, row);
    else {
      const merged = { ...prev, aggregate: addAggregates(prev.aggregate, row.aggregate) };
      byKey.set(k, merge ? merge(merged, row) : merged);
    }
  }
  return [...byKey.values()];
}

function mergeBuckets(buckets: readonly UsageLedgerBucket[], window: UsageLedgerBucket["window"]): UsageLedgerBucket {
  const zero = buckets[0]?.totals;
  const totals = buckets.slice(1).reduce((sum, bucket) => addAggregates(sum, bucket.totals), zero ?? emptyAggregate());
  const byHour = buckets.flatMap((bucket) => bucket.byHour ?? []);
  return {
    window,
    totals,
    byProvider: mergeRows(buckets.flatMap((b) => b.byProvider), (r) => r.provider),
    byModel: mergeRows(buckets.flatMap((b) => b.byModel), (r) => r.provider + "\u0000" + r.model),
    byDay: mergeRows(buckets.flatMap((b) => b.byDay), (r) => r.day + "\u0000" + r.provider, (into, row) => {
      const { sessionCount, ...rest } = into;
      return sessionCount !== undefined && row.sessionCount !== undefined ? { ...rest, sessionCount: sessionCount + row.sessionCount } : rest;
    }).sort((a, b) => a.day.localeCompare(b.day)),
    bySession: buckets.flatMap((b) => b.bySession).slice(0, 50),
    ...(byHour.length > 0
      ? { byHour: mergeRows(byHour, (r) => r.hour + "\u0000" + r.provider, (into, row) => ({ ...into, sessionCount: into.sessionCount + row.sessionCount })) }
      : {}),
  };
}

function emptyAggregate(): UsageLedgerAggregate {
  return { eventCount: 0, inputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0, reasoningTokens: 0, totalTokens: 0, cacheHitRate: 0, estimatedCostUsd: 0, effectiveCostUsd: 0, pricedEventCount: 0, unpricedEventCount: 0 };
}

function report(machine: MachineRef, ledger: FakeMachineLedger): UsageLedgerMachineReport {
  if (ledger === "unreachable") return { machine, status: "unreachable", detail: "remote host usage request timed out" };
  if (ledger === "unsupported") return { machine, status: "unsupported", detail: "remote host does not advertise usage capability" };
  return {
    machine,
    status: "reporting",
    generatedAt: ledger.generatedAt,
    totals: {
      today: ledger.today.totals,
      week7d: ledger.week7d.totals,
      month30d: ledger.month30d.totals,
      ...(ledger.quarter90d ? { quarter90d: ledger.quarter90d.totals } : {}),
      all: ledger.all.totals,
    },
  };
}

/** The answer of a scoped query_usage: one machine's ledger, or the fleet's merged, with the report. */
export function fakeScopedLedger(
  generatedAt: string,
  machines: ReadonlyArray<readonly [MachineRef, FakeMachineLedger]>,
): { usageLedger: UsageLedgerSnapshot; usageLedgerScope: UsageLedgerScopeReport } {
  const reporting = machines.flatMap(([, ledger]) => (typeof ledger === "string" ? [] : [ledger]));
  const only = reporting.length === 1 ? reporting[0] : undefined;
  const merged: UsageLedgerSnapshot =
    only ?? {
      generatedAt,
      today: mergeBuckets(reporting.map((l) => l.today), "today"),
      week7d: mergeBuckets(reporting.map((l) => l.week7d), "week7d"),
      month30d: mergeBuckets(reporting.map((l) => l.month30d), "month30d"),
      quarter90d: mergeBuckets(reporting.flatMap((l) => (l.quarter90d ? [l.quarter90d] : [])), "quarter90d"),
      all: mergeBuckets(reporting.map((l) => l.all), "all"),
    };
  return {
    usageLedger: merged,
    usageLedgerScope: { machines: machines.map(([machine, ledger]) => report(machine, ledger)), omittedMachines: 0 },
  };
}
