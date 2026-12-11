// P0 "A turn waits forever when the model never answers": the thread's providerWait as one notice
// above the composer (cause, attempt, next try; Retry and Change model once the host gave up).
// Same words as desktop (apps/web/src/v1/seam/goat2/composer/providerWait.ts).
import type { Goat2ProviderWait } from "@goat2/contracts";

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

/**
 * What the phone sees of the thread, to check a silence notice against: the host ends silence
 * with any event, so a running item or a thread change after `since` means the notice it holds
 * is stale (owner report 2026-12-05: "No response from the model" while the agent was working).
 * Same rule as desktop (apps/web/src/v1/seam/goat2/composer/providerWait.ts).
 */
export interface ThreadActivity {
  /** A tool or other item of the run is running (provider retry rows do not count). */
  readonly itemRunning?: boolean;
  /**
   * The thread's latest work the phone holds, ms or ISO: the newest message that reached it
   * (`latestUserMessageAt`: a person's, a child's report, the system's). Never `updatedAt`,
   * which a pin or rename also moves.
   */
  readonly lastActivityAt?: string | number | null;
}

/**
 * The host stamps `since` when it sees an event, a few milliseconds before that event's line is
 * written: only a change later than this after it is new activity.
 */
export const SILENCE_ACTIVITY_MARGIN_MS = 5_000;

function epochMs(at: string | number | null | undefined): number | null {
  if (at === null || at === undefined) return null;
  const ms = typeof at === "number" ? at : Date.parse(at);
  return Number.isNaN(ms) ? null : ms;
}

/** A silence notice the phone's own view of the thread contradicts. */
export function silenceContradicted(
  wait: Goat2ProviderWait | null | undefined,
  activity: ThreadActivity | undefined,
): boolean {
  if (wait?.state !== "silent" || !activity) return false;
  if (activity.itemRunning) return true;
  const since = epochMs(wait.since);
  const last = epochMs(activity.lastActivityAt);
  return since !== null && last !== null && last > since + SILENCE_ACTIVITY_MARGIN_MS;
}

export function presentProviderWait(
  wait: Goat2ProviderWait | null | undefined,
  formatTime: (iso: string) => string = formatWaitTime,
  activity?: ThreadActivity,
): ProviderWaitPresentation | null {
  if (!wait) return null;
  if (silenceContradicted(wait, activity)) return null;
  const cause = wait.failure?.class ?? "";
  const message = wait.failure?.message.trim() ?? "";
  switch (wait.state) {
    case "retrying": {
      const retry = wait.retry;
      const attempt = retry
        ? retry.maxAttempts !== null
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

