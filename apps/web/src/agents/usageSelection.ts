import { shownQuotaWindows } from "@goat2/client/antigravity-quota";
import type { ProviderWireUsage, UsageWindowKind } from "@goat2/contracts-rs";

export type UsageSelection = {
  state: "unknown" | "unavailable" | "value";
  stale: boolean;
  checkedAt: string | null;
  label: string | null;
  kind: UsageWindowKind | null;
  remainingPercent: number | null;
  low: boolean;
  exhausted: boolean | null;
  resetsAt: string | null;
};

const validTime = (value: string | undefined): string | null =>
  typeof value === "string" && Number.isFinite(Date.parse(value)) ? value : null;
const ASIDE_INSTANCE = /^aside(?:[-_:].+)?$/i;

/** Select a single reported window; several pools have no defined effective relationship. */
export function selectUsage(usage: ProviderWireUsage | null | undefined, modelId: string, now = Date.now(), driver?: string): UsageSelection {
  const checkedAt = validTime(usage?.checkedAt);
  const empty: UsageSelection = { state: "unknown", stale: usage?.status === "stale", checkedAt, label: null, kind: null, remainingPercent: null, low: false, exhausted: null, resetsAt: null };
  if (!usage) return empty;
  if (usage.status === "unavailable") return { ...empty, state: "unavailable" };
  if (usage.status !== undefined && usage.status !== "stale") return empty;
  if (!Array.isArray(usage.windows)) return empty;
  const ids = new Set<string>();
  for (const w of usage.windows) {
    if (!w || typeof w.id !== "string" || typeof w.kind !== "string" || typeof w.label !== "string" ||
      (w.modelIds !== undefined && (!Array.isArray(w.modelIds) || !w.modelIds.every((id) => typeof id === "string"))) ||
      (w.exhausted !== undefined && typeof w.exhausted !== "boolean") || ids.has(w.id)) return empty;
    ids.add(w.id);
  }
  const explicitDriver = typeof driver === "string" ? driver.trim() || undefined : undefined;
  const resolvedDriver = explicitDriver ?? (typeof usage.providerInstanceId === "string" && ASIDE_INSTANCE.test(usage.providerInstanceId.trim()) ? "aside" : undefined);
  const applicable = shownQuotaWindows(resolvedDriver, usage.windows).filter((w) => w.modelIds === undefined || w.modelIds.includes(modelId));
  if (applicable.length !== 1) return empty;
  const w = applicable[0];
  if (!w || !Number.isFinite(w.usedPercent) || w.usedPercent < 0 || w.usedPercent > 100) return empty;
  const resetsAt = validTime(w.resetsAt);
  const remainingPercent = 100 - w.usedPercent;
  return { state: "value", stale: empty.stale || (resetsAt !== null && Date.parse(resetsAt) <= now), checkedAt,
    label: w.label, kind: w.kind, remainingPercent, low: remainingPercent < 20,
    exhausted: w.exhausted ?? null, resetsAt };
}
