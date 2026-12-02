import type {
  UsageLedgerAggregate,
  UsageLedgerBucket,
  UsageLedgerModelRow,
  UsageLedgerProvider,
  UsageLedgerProviderRow,
  UsageLedgerSessionRow,
  UsageLedgerSnapshot,
} from "@goat2/contracts-rs";

const DAY_MS = 24 * 60 * 60 * 1000;
const QUARTER_90D_MS = 90 * DAY_MS;
const ISO_DAY_RE = /^\d{4}-\d{2}-\d{2}$/;

function isFiniteNonNegative(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

function nonNegative(value: unknown): number {
  return isFiniteNonNegative(value) ? value : 0;
}

function safeAddFinite(sum: number, delta: number): number {
  if (!Number.isFinite(delta) || delta <= 0) return sum;
  const next = sum + delta;
  return Number.isFinite(next) ? next : sum;
}

function parseIsoDayUtcMs(day: string): number | null {
  if (!ISO_DAY_RE.test(day)) return null;
  const [yearStr, monthStr, dayStr] = day.split("-");
  const year = Number(yearStr);
  const month = Number(monthStr);
  const dayOfMonth = Number(dayStr);
  if (!Number.isInteger(year) || !Number.isInteger(month) || !Number.isInteger(dayOfMonth)) {
    return null;
  }
  const ms = Date.UTC(year, month - 1, dayOfMonth);
  const check = new Date(ms);
  if (
    check.getUTCFullYear() !== year ||
    check.getUTCMonth() !== month - 1 ||
    check.getUTCDate() !== dayOfMonth
  ) {
    return null;
  }
  return ms;
}

function mergeLedgerAggregates(
  aggregates: ReadonlyArray<UsageLedgerAggregate>,
): UsageLedgerAggregate {
  let eventCount = 0;
  let inputTokens = 0;
  let cacheReadTokens = 0;
  let cacheWriteTokens = 0;
  let outputTokens = 0;
  let reasoningTokens = 0;
  let totalTokens = 0;
  let estimatedCostUsd = 0;
  let reportedCostUsd = 0;
  let hasReportedCost = false;
  let effectiveCostUsd = 0;
  let pricedEventCount = 0;
  let unpricedEventCount = 0;

  for (const agg of aggregates) {
    eventCount = safeAddFinite(eventCount, nonNegative(agg.eventCount));
    inputTokens = safeAddFinite(inputTokens, nonNegative(agg.inputTokens));
    cacheReadTokens = safeAddFinite(cacheReadTokens, nonNegative(agg.cacheReadTokens));
    cacheWriteTokens = safeAddFinite(cacheWriteTokens, nonNegative(agg.cacheWriteTokens));
    outputTokens = safeAddFinite(outputTokens, nonNegative(agg.outputTokens));
    reasoningTokens = safeAddFinite(reasoningTokens, nonNegative(agg.reasoningTokens));
    totalTokens = safeAddFinite(totalTokens, nonNegative(agg.totalTokens));
    estimatedCostUsd = safeAddFinite(estimatedCostUsd, nonNegative(agg.estimatedCostUsd));
    if (isFiniteNonNegative(agg.reportedCostUsd)) {
      hasReportedCost = true;
      reportedCostUsd = safeAddFinite(reportedCostUsd, agg.reportedCostUsd);
    }
    effectiveCostUsd = safeAddFinite(effectiveCostUsd, nonNegative(agg.effectiveCostUsd));
    pricedEventCount = safeAddFinite(pricedEventCount, nonNegative(agg.pricedEventCount));
    unpricedEventCount = safeAddFinite(unpricedEventCount, nonNegative(agg.unpricedEventCount));
  }

  const totalInput = inputTokens + cacheReadTokens + cacheWriteTokens;
  const cacheHitRate =
    Number.isFinite(totalInput) && totalInput > 0 ? cacheReadTokens / totalInput : 0;

  return {
    eventCount,
    inputTokens,
    cacheReadTokens,
    cacheWriteTokens,
    outputTokens,
    reasoningTokens,
    totalTokens,
    cacheHitRate,
    estimatedCostUsd,
    ...(hasReportedCost ? { reportedCostUsd } : {}),
    effectiveCostUsd,
    pricedEventCount,
    unpricedEventCount,
  };
}

export function deriveQuarter90dBucket(
  snapshot: UsageLedgerSnapshot,
  nowMs?: number,
): UsageLedgerBucket {
  const generatedMs = Date.parse(snapshot.generatedAt);
  const refMs =
    nowMs !== undefined && Number.isFinite(nowMs)
      ? nowMs
      : Number.isFinite(generatedMs)
        ? generatedMs
        : Date.now();
  const cutoffMs = refMs - QUARTER_90D_MS;
  const cutoffDate = new Date(cutoffMs);
  const cutoffDayStartMs = Date.UTC(
    cutoffDate.getUTCFullYear(),
    cutoffDate.getUTCMonth(),
    cutoffDate.getUTCDate(),
  );

  const hasDayRows = snapshot.all.byDay.length > 0;
  const hasSessionRows = snapshot.all.bySession.length > 0;
  if (!hasDayRows && !hasSessionRows) {
    return {
      ...snapshot.month30d,
      window: "quarter90d",
    };
  }

  const byDay = snapshot.all.byDay.filter((row) => {
    const dayMs = parseIsoDayUtcMs(row.day);
    return dayMs !== null && dayMs >= cutoffDayStartMs;
  });

  const bySession = snapshot.all.bySession.filter((session) => {
    const rawTs = session.lastSeen ?? session.firstSeen;
    if (!rawTs) return false;
    const parsedTs = Date.parse(rawTs);
    return Number.isFinite(parsedTs) && parsedTs >= cutoffMs;
  });

  const providerSourceRows: ReadonlyArray<{
    readonly provider: UsageLedgerProvider;
    readonly aggregate: UsageLedgerAggregate;
  }> = hasDayRows ? byDay : bySession;

  const groupedByProvider = new Map<UsageLedgerProvider, UsageLedgerAggregate[]>();
  for (const row of providerSourceRows) {
    const list = groupedByProvider.get(row.provider);
    if (list) list.push(row.aggregate);
    else groupedByProvider.set(row.provider, [row.aggregate]);
  }

  const byProvider: UsageLedgerProviderRow[] = [];
  const providerDayTokens = new Map<UsageLedgerProvider, number>();
  for (const [provider, aggs] of groupedByProvider.entries()) {
    const merged = mergeLedgerAggregates(aggs);
    byProvider.push({ provider, aggregate: merged });
    providerDayTokens.set(provider, merged.totalTokens);
  }

  const totals = mergeLedgerAggregates(providerSourceRows.map((row) => row.aggregate));

  const sessionsByProvider = new Map<UsageLedgerProvider, UsageLedgerSessionRow[]>();
  for (const session of bySession) {
    const list = sessionsByProvider.get(session.provider);
    if (list) list.push(session);
    else sessionsByProvider.set(session.provider, [session]);
  }

  const byModel: UsageLedgerModelRow[] = [];
  for (const [provider, sessions] of sessionsByProvider.entries()) {
    const allSingleModel = sessions.every((s) => s.models.length <= 1);
    if (!allSingleModel) continue;
    const sessionTokens = sessions.reduce(
      (sum, s) => safeAddFinite(sum, nonNegative(s.aggregate.totalTokens)),
      0,
    );
    if (hasDayRows && sessionTokens !== (providerDayTokens.get(provider) ?? 0)) {
      continue;
    }
    const groupedByModel = new Map<string, UsageLedgerAggregate[]>();
    for (const session of sessions) {
      const model = session.models[0]?.trim() || "Unknown model";
      const list = groupedByModel.get(model);
      if (list) list.push(session.aggregate);
      else groupedByModel.set(model, [session.aggregate]);
    }
    for (const [model, aggs] of groupedByModel.entries()) {
      byModel.push({ provider, model, aggregate: mergeLedgerAggregates(aggs) });
    }
  }

  return {
    window: "quarter90d",
    totals,
    byProvider,
    byModel,
    byDay,
    bySession,
  };
}
