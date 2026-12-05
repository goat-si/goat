import { getWebLocale, webT } from "../i18n/index";
// Silent-until-threshold composer usage derivation (U-17).
// Pure module shared between StatusBanners and composer chrome: stays silent below 80% used
// and surfaces calm warning/exhausted state at or above threshold with zero React/DOM dependencies.
import type { UsageSelection } from "../agents/usageSelection.ts";

export const COMPOSER_USAGE_THRESHOLD_PERCENT = 80;
export type ComposerUsageThresholdLevel = "warning" | "exhausted";

export interface ComposerUsageThresholdState {
  readonly level: ComposerUsageThresholdLevel;
  readonly usedPercent: number;
  readonly remainingPercent: number;
  readonly label: string;
  readonly detail: string;
  readonly resetsAt: string | null;
}

export function deriveComposerUsageThreshold(
  usage: UsageSelection | null | undefined,
): ComposerUsageThresholdState | null {
  if (!usage || usage.state !== "value" || usage.stale) return null;

  const isExhausted = usage.exhausted === true;
  const rawRemaining = usage.remainingPercent;
  const hasFiniteRemaining = rawRemaining !== null && Number.isFinite(rawRemaining);

  if (!isExhausted && !hasFiniteRemaining) return null;

  const clampedRemaining = hasFiniteRemaining ? Math.max(0, Math.min(100, rawRemaining)) : 0;
  const usedPercent = 100 - clampedRemaining;

  if (!isExhausted && usedPercent < COMPOSER_USAGE_THRESHOLD_PERCENT) return null;

  const parsedReset = usage.resetsAt ? Date.parse(usage.resetsAt) : Number.NaN;
  const resetsAt = usage.resetsAt && Number.isFinite(parsedReset) ? usage.resetsAt : null;
  const reset = resetsAt !== null ? new Date(parsedReset).toLocaleString(getWebLocale()) : null;
  const subject = usage.label ?? webT("composer.quotaProvider");

  if (isExhausted || clampedRemaining <= 0) {
    return {
      level: "exhausted",
      usedPercent: 100,
      remainingPercent: 0,
      label: webT("composer.quotaReached"),
      detail: reset === null ? webT("composer.quotaExhausted", { subject }) : webT("composer.quotaExhaustedReset", { subject, reset }),
      resetsAt,
    };
  }

  const roundedUsed = Math.round(usedPercent);
  const roundedRemaining = Math.round(clampedRemaining);
  return {
    level: "warning",
    usedPercent: roundedUsed,
    remainingPercent: roundedRemaining,
    label: webT("composer.quotaPercent", { used: roundedUsed }),
    detail: reset === null ? webT("composer.quotaWarning", { subject, used: roundedUsed, remaining: roundedRemaining }) : webT("composer.quotaWarningReset", { subject, used: roundedUsed, remaining: roundedRemaining, reset }),
    resetsAt,
  };
}
