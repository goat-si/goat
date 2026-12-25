// Pure Hermes-safe Quiet Hours evaluator shared across Web/Desktop and Mobile.
import type { HostNotificationSettings, QuietHoursSettings } from "@goat2/contracts-rs";

/** Calm neutral placeholder replacing sensitive message/ask body text when `hidePreviews` is enabled. */
export const REDACTED_NOTIFICATION_PREVIEW = "New update from GOAT";

export const DEFAULT_HOST_NOTIFICATION_SETTINGS: Readonly<HostNotificationSettings> = {
  turnCompleteMode: "unfocused",
  phoneDelivery: "always",
  phoneOnlyWhenAway: false,
  awayAfterSecs: 60,
  heldEscalationSecs: 30,
  muteExemptNeedsYou: true,
  hidePreviews: false,
};

/** Whether phone alerts wait while the person uses this computer. A host before phoneDelivery follows the older member. */
export const phoneWaitsUntilAway = (s: HostNotificationSettings): boolean =>
  s.phoneDelivery === undefined ? s.phoneOnlyWhenAway !== false : s.phoneDelivery === "when_away";

/** Both members, so hosts and apps of either age read the same choice. */
export const withPhoneWaiting = (s: HostNotificationSettings, wait: boolean): HostNotificationSettings =>
  ({ ...s, phoneDelivery: wait ? "when_away" : "always", phoneOnlyWhenAway: wait });

/** Parses strict 24-hour HH:MM into minutes since midnight (0..1439). */
export function parseQuietHoursTime(raw: string): number | null {
  const m = /^(\d{2}):(\d{2})$/.exec(raw.trim());
  if (!m) return null;
  const hours = Number(m[1]);
  const mins = Number(m[2]);
  if (hours > 23 || mins > 59) return null;
  return hours * 60 + mins;
}

function parseFixedOffsetMinutes(raw: string): number | null {
  const m = /^([+-])(\d{2}):(\d{2})$/.exec(raw);
  if (!m) return null;
  const hours = Number(m[2]);
  const mins = Number(m[3]);
  if (hours > 23 || mins > 59) return null;
  const total = hours * 60 + mins;
  return m[1] === "-" ? -total : total;
}

function minutesInTimeZone(now: Date, rawTz?: string): number | null {
  const tz = rawTz?.trim() ?? "";
  if (!tz || tz.toLowerCase() === "local") {
    try {
      const localTz = Intl.DateTimeFormat().resolvedOptions().timeZone;
      if (localTz) return minutesInIanaZone(now, localTz);
    } catch {
      // Fall through to Date local getters.
    }
    return now.getHours() * 60 + now.getMinutes();
  }
  if (tz.toLowerCase() === "utc" || tz.toLowerCase() === "z") {
    return now.getUTCHours() * 60 + now.getUTCMinutes();
  }
  const fixed = parseFixedOffsetMinutes(tz);
  if (fixed !== null) {
    const shifted = new Date(now.getTime() + fixed * 60_000);
    return shifted.getUTCHours() * 60 + shifted.getUTCMinutes();
  }
  return minutesInIanaZone(now, tz);
}

function minutesInIanaZone(now: Date, timeZone: string): number | null {
  try {
    const fmt = new Intl.DateTimeFormat("en-US", {
      timeZone,
      hour12: false,
      hour: "2-digit",
      minute: "2-digit",
    });
    const parts = fmt.formatToParts(now);
    const hourRaw = parts.find((p) => p.type === "hour")?.value;
    const minuteRaw = parts.find((p) => p.type === "minute")?.value;
    if (!hourRaw || !minuteRaw) return null;
    const hour = Number(hourRaw) % 24;
    const minute = Number(minuteRaw);
    if (!Number.isFinite(hour) || !Number.isFinite(minute)) return null;
    return hour * 60 + minute;
  } catch {
    return null;
  }
}

/** True when `now` falls inside `quiet`. Fails open (false) on disabled, start == end, or bad tz/time. */
export function isQuietWindowActive(quiet: QuietHoursSettings | null | undefined, now: Date = new Date()): boolean {
  if (!quiet || !quiet.enabled) return false;
  const start = parseQuietHoursTime(quiet.start);
  const end = parseQuietHoursTime(quiet.end);
  if (start === null || end === null || start === end) return false;
  const mins = minutesInTimeZone(now, quiet.timezone);
  if (mins === null) return false;
  return start < end ? mins >= start && mins < end : mins >= start || mins < end;
}

/** True when a notification of `kind` is muted by host quiet hours at `now`. */
export function isMutedByQuietHours(
  settings: HostNotificationSettings | null | undefined,
  kind: "needs_you" | "bot_reply" | "turn_completed" | "turn_failed",
  now: Date = new Date(),
): boolean {
  if (!settings) return false;
  if (kind === "needs_you" && settings.muteExemptNeedsYou) return false;
  return isQuietWindowActive(settings.quietHours, now);
}
