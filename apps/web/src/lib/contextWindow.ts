export {
  deriveLatestContextWindowSnapshot,
  latestProviderTurnTokenUsage,
  type ContextWindowSnapshot,
} from "@goat2/client/runtime/state/contextWindow";

// Live turn token counter ("0", "1.5k", "128k", "1m"); distinct from @goat2/client's
// model-badge formatContextWindowTokens (uppercase K/M, binary 1024 rounding, null on <= 0).
export function formatContextWindowTokens(value: number | null): string {
  if (value === null || !Number.isFinite(value)) {
    return "0";
  }
  if (value < 1_000) {
    return `${Math.round(value)}`;
  }
  if (value < 10_000) {
    return `${(value / 1_000).toFixed(1).replace(/\.0$/, "")}k`;
  }
  if (value < 999_500) {
    return `${Math.round(value / 1_000)}k`;
  }
  return `${(value / 1_000_000).toFixed(1).replace(/\.0$/, "")}m`;
}
