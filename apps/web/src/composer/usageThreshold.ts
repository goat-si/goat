import { webT, type WebLocale } from "../i18n/index";
import { uiDateTimeFormat } from "../uiDateTime.ts";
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

/** The date and time a usage limit resets, written as Date.toLocaleString does. */
export function formatUsageResetTime(epochMs: number, locale?: WebLocale): string {
  return uiDateTimeFormat(
    { year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric" },
    locale,
  ).format(epochMs);
}

export function deriveComposerUsageThreshold(
  usage: UsageSelection | null | undefined,
  locale?: WebLocale,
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
  const reset = resetsAt !== null ? formatUsageResetTime(parsedReset, locale) : null;
  const subject = usage.label ?? webT("composer.quotaProvider", undefined, locale);

  if (isExhausted || clampedRemaining <= 0) {
    return {
      level: "exhausted",
      usedPercent: 100,
      remainingPercent: 0,
      label: webT("composer.quotaReached", undefined, locale),
      detail: reset === null ? webT("composer.quotaExhausted", { subject }, locale) : webT("composer.quotaExhaustedReset", { subject, reset }, locale),
      resetsAt,
    };
  }

  const roundedUsed = Math.round(usedPercent);
  const roundedRemaining = Math.round(clampedRemaining);
  return {
    level: "warning",
    usedPercent: roundedUsed,
    remainingPercent: roundedRemaining,
    label: webT("composer.quotaPercent", { used: roundedUsed }, locale),
    detail: reset === null ? webT("composer.quotaWarning", { subject, used: roundedUsed, remaining: roundedRemaining }, locale) : webT("composer.quotaWarningReset", { subject, used: roundedUsed, remaining: roundedRemaining, reset }, locale),
    resetsAt,
  };
}
