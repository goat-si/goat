// Usage ledger frame validation for HostClient (split out of client.ts).
import type { UsageLedgerSnapshot } from "../wire.ts";

const USAGE_LEDGER_AGGREGATE_NUMBERS = [
  "eventCount", "inputTokens", "cacheReadTokens", "cacheWriteTokens", "outputTokens", "reasoningTokens", "totalTokens",
  "cacheHitRate", "estimatedCostUsd", "effectiveCostUsd", "pricedEventCount", "unpricedEventCount",
] as const;

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function isUsageLedgerAggregateLike(value: unknown): boolean {
  if (!isPlainRecord(value)) return false;
  if (!USAGE_LEDGER_AGGREGATE_NUMBERS.every((key) => typeof value[key] === "number" && Number.isFinite(value[key]))) return false;
  return value.reportedCostUsd === undefined || (typeof value.reportedCostUsd === "number" && Number.isFinite(value.reportedCostUsd));
}

function isUsageLedgerRowList(value: unknown, row: (rec: Record<string, unknown>) => boolean): boolean {
  return Array.isArray(value) && value.every((item) => isPlainRecord(item) && typeof item.provider === "string" && isUsageLedgerAggregateLike(item.aggregate) && row(item));
}

/** Every row the Usage page reads is checked, so a malformed frame reads as "could not report usage", never a crash. */
function isUsageLedgerBucketLike(value: unknown): boolean {
  if (!isPlainRecord(value)) return false;
  return (
    typeof value.window === "string" &&
    isUsageLedgerAggregateLike(value.totals) &&
    isUsageLedgerRowList(value.byProvider, () => true) &&
    isUsageLedgerRowList(value.byModel, (rec) => typeof rec.model === "string") &&
    isUsageLedgerRowList(value.byDay, (rec) => typeof rec.day === "string") &&
    isUsageLedgerRowList(
      value.bySession,
      (rec) =>
        typeof rec.sessionId === "string" &&
        Array.isArray(rec.models) &&
        rec.models.every((model) => typeof model === "string") &&
        (rec.firstSeen === undefined || typeof rec.firstSeen === "string") &&
        (rec.lastSeen === undefined || typeof rec.lastSeen === "string"),
    )
  );
}

export function extractUsageLedgerSnapshot(value: unknown): UsageLedgerSnapshot | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const rec = value as Record<string, unknown>;
  if (
    typeof rec.generatedAt !== "string" ||
    !isUsageLedgerBucketLike(rec.today) ||
    !isUsageLedgerBucketLike(rec.week7d) ||
    !isUsageLedgerBucketLike(rec.month30d) ||
    (rec.quarter90d !== undefined && !isUsageLedgerBucketLike(rec.quarter90d)) ||
    !isUsageLedgerBucketLike(rec.all)
  ) {
    return null;
  }
  return value as UsageLedgerSnapshot;
}

export function extractUsageLedgerFromCommandValue(value: unknown): UsageLedgerSnapshot | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const rec = value as Record<string, unknown>;
  return (
    extractUsageLedgerSnapshot(rec.usageLedger) ??
    extractUsageLedgerSnapshot(rec.snapshot) ??
    extractUsageLedgerSnapshot(rec.usage) ??
    extractUsageLedgerSnapshot(rec)
  );
}
