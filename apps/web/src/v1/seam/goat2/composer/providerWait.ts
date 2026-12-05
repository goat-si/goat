import { webT, type WebTranslationKey } from "../../../../i18n/index.ts";
// P0 "A turn waits forever when the model never answers": the thread card's providerWait as one
// composer banner (cause, attempt, next try; Retry and Change model once the host gave up). The
// phone shows the same words (apps/mobile/src/features/threads/providerWait.ts).
import type { ProviderWait } from "@goat2/contracts-rs";

export interface ProviderWaitPresentation {
  readonly tone: "warning" | "error";
  readonly title: string;
  readonly detail: string;
  /** The host gave up: offer Retry (retry_thread sends the run's messages again) and Change model. */
  readonly offerRecovery: boolean;
}

const RETRYING_TITLES: Readonly<Record<string, WebTranslationKey>> = {
  transport_error: "composer.waitReconnecting",
  usage_limit: "composer.waitRateLimit",
  permission_error: "composer.waitRefused",
};

const EXHAUSTED_TITLES: Readonly<Record<string, WebTranslationKey>> = {
  transport_error: "composer.waitLost",
  usage_limit: "composer.waitStillLimited",
  permission_error: "composer.waitRefused",
};

/** Local wall-clock time of a host timestamp (the raw text when it does not parse). */
export function formatWaitTime(iso: string): string {
  const at = new Date(iso);
  return Number.isNaN(at.getTime())
    ? iso
    : at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

export function presentProviderWait(
  wait: ProviderWait | null | undefined,
  formatTime: (iso: string) => string = formatWaitTime,
): ProviderWaitPresentation | null {
  if (!wait) return null;
  const cause = wait.failure?.class ?? "";
  const message = wait.failure?.message.trim() ?? "";
  switch (wait.state) {
    case "retrying": {
      const retry = wait.retry;
      const attempt = retry
        ? retry.maxAttempts !== null && retry.maxAttempts !== undefined
          ? webT("composer.waitAttemptOf", { attempt: retry.attempt, max: retry.maxAttempts })
          : webT("composer.waitAttempt", { attempt: retry.attempt })
        : null;
      const detail = [
        attempt,
        wait.nextRetryAt ? webT("composer.waitNext", { time: formatTime(wait.nextRetryAt) }) : null,
        wait.givesUpAt ? webT("composer.waitGivesUp", { time: formatTime(wait.givesUpAt) }) : null,
        message || null,
      ]
        .filter((part): part is string => part !== null)
        .join(" · ");
      return {
        tone: "warning",
        title: webT(RETRYING_TITLES[cause] ?? "composer.waitRetrying"),
        detail,
        offerRecovery: false,
      };
    }
    case "silent":
      return {
        tone: "warning",
        title: webT("composer.waitSilent"),
        detail: webT("composer.waitSilentDetail", { time: formatTime(wait.since) }),
        offerRecovery: false,
      };
    case "exhausted":
      return {
        tone: "error",
        title: webT(EXHAUSTED_TITLES[cause] ?? "composer.waitExhausted"),
        detail: message,
        offerRecovery: true,
      };
    default:
      return null;
  }
}

