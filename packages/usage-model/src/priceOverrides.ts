import type { UsageModelPriceOverride } from "@goat2/contracts";

const FORBIDDEN_RECORD_KEYS: ReadonlySet<string> = new Set([
  "__proto__",
  "constructor",
  "prototype",
]);

function isFiniteNonNegative(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

export function isSafeOverrideKey(model: string): boolean {
  const trimmed = model.trim();
  return trimmed.length > 0 && !FORBIDDEN_RECORD_KEYS.has(trimmed);
}

function parseSingleOverride(value: unknown): UsageModelPriceOverride | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const rec = value as Record<string, unknown>;
  if (
    !isFiniteNonNegative(rec.inputCostPerMillionTokens) ||
    !isFiniteNonNegative(rec.outputCostPerMillionTokens)
  ) {
    return null;
  }
  if (
    rec.cacheReadCostPerMillionTokens !== undefined &&
    !isFiniteNonNegative(rec.cacheReadCostPerMillionTokens)
  ) {
    return null;
  }
  if (
    rec.cacheWriteCostPerMillionTokens !== undefined &&
    !isFiniteNonNegative(rec.cacheWriteCostPerMillionTokens)
  ) {
    return null;
  }

  return {
    inputCostPerMillionTokens: rec.inputCostPerMillionTokens,
    outputCostPerMillionTokens: rec.outputCostPerMillionTokens,
    ...(rec.cacheReadCostPerMillionTokens !== undefined
      ? { cacheReadCostPerMillionTokens: rec.cacheReadCostPerMillionTokens }
      : {}),
    ...(rec.cacheWriteCostPerMillionTokens !== undefined
      ? { cacheWriteCostPerMillionTokens: rec.cacheWriteCostPerMillionTokens }
      : {}),
  };
}

export function parsePriceOverrides(raw: unknown): Record<string, UsageModelPriceOverride> {
  let parsed: unknown = raw;
  if (typeof raw === "string") {
    if (raw.trim().length === 0) return {};
    try {
      parsed = JSON.parse(raw);
    } catch {
      return {};
    }
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};

  const out: Record<string, UsageModelPriceOverride> = {};
  for (const [model, value] of Object.entries(parsed as Record<string, unknown>)) {
    const trimmed = model.trim();
    if (!isSafeOverrideKey(trimmed)) continue;
    const entry = parseSingleOverride(value);
    if (entry === null) continue;
    Object.defineProperty(out, trimmed, {
      value: entry,
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
  return out;
}

export function sanitizePriceOverrides(
  overrides: Readonly<Record<string, UsageModelPriceOverride>>,
): Record<string, UsageModelPriceOverride> {
  return parsePriceOverrides(overrides);
}
