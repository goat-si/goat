// Usage ledger validation shared by the web host client and the phone runtime: a ledger frame from the host is checked
// row by row before a Usage page reads it.
import type { UsageLedgerSnapshot } from "@goat2/contracts-rs";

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

/** A host usage ledger (subscribe_usage `usage` frame, query_usage answer) with every row the Usage page reads checked, or
 * null: a malformed ledger reads as "could not report usage", never a crash in the page. */
export function parseUsageLedgerSnapshot(value: unknown): UsageLedgerSnapshot | null {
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

/** The ledger in a query_usage command value (`usageLedger`, `snapshot`, `usage` or the value itself), or null. */
export function parseUsageLedgerCommandValue(value: unknown): UsageLedgerSnapshot | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const rec = value as Record<string, unknown>;
  return (
    parseUsageLedgerSnapshot(rec.usageLedger) ??
    parseUsageLedgerSnapshot(rec.snapshot) ??
    parseUsageLedgerSnapshot(rec.usage) ??
    parseUsageLedgerSnapshot(rec)
  );
}

