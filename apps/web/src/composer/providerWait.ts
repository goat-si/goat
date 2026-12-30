import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import type { LogLine, ProviderWait } from "@goat2/contracts-rs";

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
export function formatWaitTime(iso: string, locale?: WebLocale): string {
  const at = new Date(iso);
  return Number.isNaN(at.getTime())
    ? iso
    : uiDateTimeFormat({ hour: "2-digit", minute: "2-digit", second: "2-digit" }, locale).format(at);
}

/** A running item or newer activity can invalidate a host silence notice before the client sees it clear. */
export interface ThreadActivity {
  /** A tool or other item of the run is running (provider retry rows do not count). */
  readonly itemRunning?: boolean;
  /** The latest change the client holds for the thread (card `updatedAt`, newest line `at`). */
  readonly lastActivityAt?: string | number | null;
}

/** Allow for the delay between the host stamping `since` and writing that same event to the log. */
export const SILENCE_ACTIVITY_MARGIN_MS = 5_000;

function epochMs(at: string | number | null | undefined): number | null {
  if (at === null || at === undefined) return null;
  const ms = typeof at === "number" ? at : Date.parse(at);
  return Number.isNaN(ms) ? null : ms;
}

export function silenceContradicted(
  wait: ProviderWait | null | undefined,
  activity: ThreadActivity | undefined,
): boolean {
  if (wait?.state !== "silent" || !activity) return false;
  if (activity.itemRunning) return true;
  const since = epochMs(wait.since);
  const last = epochMs(activity.lastActivityAt);
  return since !== null && last !== null && last > since + SILENCE_ACTIVITY_MARGIN_MS;
}

/** Lines that are no work of the thread: settings (pin, title), checkpoints, notifications. */
const QUIET_LINES: ReadonlySet<LogLine["type"]> = new Set(["thread.changed", "checkpoint", "user.notified"]);

/** The `at` of the newest line that is work of the thread (an item, an input, a run, a child). */
export function latestActivityAt(lines: ReadonlyArray<LogLine>): string | null {
  return lines.findLast((line) => !QUIET_LINES.has(line.type))?.at ?? null;
}

export function presentProviderWait(
  wait: ProviderWait | null | undefined,
  formatTime: (iso: string, locale?: WebLocale) => string = formatWaitTime,
  activity?: ThreadActivity,
  locale?: WebLocale,
): ProviderWaitPresentation | null {
  if (!wait) return null;
  if (silenceContradicted(wait, activity)) return null;
  const cause = wait.failure?.class ?? "";
  const message = wait.failure?.message.trim() ?? "";
  switch (wait.state) {
    case "retrying": {
      const retry = wait.retry;
      const attempt = retry
        ? retry.maxAttempts !== null && retry.maxAttempts !== undefined
          ? webT("composer.waitAttemptOf", { attempt: retry.attempt, max: retry.maxAttempts }, locale)
          : webT("composer.waitAttempt", { attempt: retry.attempt }, locale)
        : null;
      const detail = [
        attempt,
        wait.nextRetryAt ? webT("composer.waitNext", { time: formatTime(wait.nextRetryAt, locale) }, locale) : null,
        wait.givesUpAt ? webT("composer.waitGivesUp", { time: formatTime(wait.givesUpAt, locale) }, locale) : null,
        message || null,
      ]
        .filter((part): part is string => part !== null)
        .join(" · ");
      return {
        tone: "warning",
        title: webT(RETRYING_TITLES[cause] ?? "composer.waitRetrying", undefined, locale),
        detail,
        offerRecovery: false,
      };
    }
    case "silent":
      return {
        tone: "warning",
        title: webT("composer.waitSilent", undefined, locale),
        detail: webT("composer.waitSilentDetail", { time: formatTime(wait.since, locale) }, locale),
        offerRecovery: false,
      };
    case "exhausted":
      return {
        tone: "error",
        title: webT(EXHAUSTED_TITLES[cause] ?? "composer.waitExhausted", undefined, locale),
        detail: message,
        offerRecovery: true,
      };
    default:
      return null;
  }
}

