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

const RETRYING_TITLES: Readonly<Record<string, string>> = {
  transport_error: "Reconnecting to the model",
  usage_limit: "The provider is rate limiting",
  permission_error: "The provider refused the request",
};

const EXHAUSTED_TITLES: Readonly<Record<string, string>> = {
  transport_error: "Lost the connection to the model",
  usage_limit: "Still rate limited by the provider",
  permission_error: "The provider refused the request",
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
          ? `Attempt ${retry.attempt} of ${retry.maxAttempts}`
          : `Attempt ${retry.attempt}`
        : null;
      const detail = [
        attempt,
        wait.nextRetryAt ? `next try at ${formatTime(wait.nextRetryAt)}` : null,
        wait.givesUpAt ? `gives up at ${formatTime(wait.givesUpAt)}` : null,
        message || null,
      ]
        .filter((part): part is string => part !== null)
        .join(" · ");
      return {
        tone: "warning",
        title: RETRYING_TITLES[cause] ?? "The provider is failing; retrying",
        detail,
        offerRecovery: false,
      };
    }
    case "silent":
      return {
        tone: "warning",
        title: "No response from the model",
        detail: `Nothing since ${formatTime(wait.since)}. Stop ends the turn.`,
        offerRecovery: false,
      };
    case "exhausted":
      return {
        tone: "error",
        title: EXHAUSTED_TITLES[cause] ?? "The provider did not recover",
        detail: message,
        offerRecovery: true,
      };
    default:
      return null;
  }
}

