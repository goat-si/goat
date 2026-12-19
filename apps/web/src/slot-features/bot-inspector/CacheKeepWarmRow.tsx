// B-13: explain an early cache-policy stop. Armed, normally ended and absent statuses stay quiet.
import type { CacheKeepWarmStatus } from "@goat2/contracts-rs";
import type { ReactNode } from "react";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";

const STOP_REASON_KEYS = {
  clock_regression_detected: "settings.bot.cacheKeepWarm.reason.clockRegression",
  sleep_or_clock_drift_skipped: "settings.bot.cacheKeepWarm.reason.sleepOrClockDrift",
  cache_ttl_expired: "settings.bot.cacheKeepWarm.reason.cacheTtlExpired",
  ping_was_cold: "settings.bot.cacheKeepWarm.reason.pingWasCold",
  busy_retry_exhausted: "settings.bot.cacheKeepWarm.reason.busyRetryExhausted",
  budget_exhausted: "settings.bot.cacheKeepWarm.reason.budgetExhausted",
  engine_unsupported: "settings.bot.cacheKeepWarm.reason.engineUnsupported",
  request_failed: "settings.bot.cacheKeepWarm.reason.requestFailed",
} as const satisfies Record<string, WebTranslationKey>;

export function CacheKeepWarmRow({ status }: { status: CacheKeepWarmStatus | null | undefined }): ReactNode {
  const t = useWebT();
  if (status?.state !== "stopped") return null;
  const reasonKey = status.stoppedReason
    ? STOP_REASON_KEYS[status.stoppedReason as keyof typeof STOP_REASON_KEYS]
    : undefined;
  return (
    <div role="status" data-cache-keepwarm-state="stopped" data-cache-keepwarm-reason={status.stoppedReason ?? "unknown"}
      className="bh-group-card flex flex-col gap-1 p-3" data-inspector-section="cache-keepwarm">
      <span className="bh-settings-row-label">{t("settings.bot.cacheKeepWarm.stoppedTitle")}</span>
      <span className="text-xs text-(--fg-muted)">{t(reasonKey ?? "settings.bot.cacheKeepWarm.reason.unknown")}</span>
    </div>
  );
}
