// The share of a usage window still left, as a whole percent clamped to 0-100. Same rule and output as GOAT 1's
// remainingPercent in packages/v1/shared/src/usageLimits.ts, kept local so the seam does not reach into packages/v1.
export function remainingPercent(window: { readonly usedPercent: number }): number {
  return Math.round(100 - Math.max(0, Math.min(100, window.usedPercent)));
}
