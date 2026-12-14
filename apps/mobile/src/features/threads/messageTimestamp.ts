// Formatters pin the default zone when built, and Hermes keeps Date's local offset until a cold
// start (react/react-native#59131), so formatting and day checks follow the zone Intl reports.
function buildFormatters(timeZone: string) {
  return {
    timeZone,
    time: new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit", timeZone }),
    date: new Intl.DateTimeFormat(undefined, { month: "numeric", day: "numeric", timeZone }),
    dateWithYear: new Intl.DateTimeFormat(undefined, {
      month: "numeric",
      day: "numeric",
      year: "numeric",
      timeZone,
    }),
    year: new Intl.DateTimeFormat(undefined, { year: "numeric", timeZone }),
  };
}

// Reading the zone builds a formatter (tens of µs), so feed rows share one read per second.
const ZONE_RECHECK_MS = 1_000;
const MAX_FORMATTED_TIMESTAMPS = 16_384;
let formatters: ReturnType<typeof buildFormatters> | null = null;
let zoneCheckedAt = 0;
let cachedNowDay: {
  readonly timeZone: string;
  readonly secBucket: number;
  readonly dateWithYear: string;
  readonly year: string;
} | null = null;

function currentFormatters() {
  const now = Date.now();
  if (formatters && Math.abs(now - zoneCheckedAt) < ZONE_RECHECK_MS) return formatters;
  zoneCheckedAt = now;
  const timeZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  if (!formatters || formatters.timeZone !== timeZone) formatters = buildFormatters(timeZone);
  return formatters;
}

/**
 * Formats today's date/year in the active IANA time zone via Intl (never Date local methods, which
 * Hermes pins at boot per react/react-native#59131), cached per integer wall-clock second so
 * midnight rollovers and DST shifts invalidate immediately on the next second boundary.
 */
function nowDayParts(f: ReturnType<typeof buildFormatters>, nowMs: number) {
  const secBucket = Math.floor(nowMs / 1_000);
  if (
    cachedNowDay !== null &&
    cachedNowDay.timeZone === f.timeZone &&
    cachedNowDay.secBucket === secBucket
  ) {
    return cachedNowDay;
  }
  const next = {
    timeZone: f.timeZone,
    secBucket,
    dateWithYear: f.dateWithYear.format(nowMs),
    year: f.year.format(nowMs),
  };
  if (Number.isFinite(secBucket)) cachedNowDay = next;
  return next;
}

function formatParsedWithParts(
  timestamp: number,
  f: ReturnType<typeof buildFormatters>,
  nowDay: { readonly dateWithYear: string; readonly year: string },
  timeFormatter?: Intl.DateTimeFormat,
): string {
  const time = (timeFormatter ?? f.time).format(timestamp);
  const dateWithYear = f.dateWithYear.format(timestamp);
  if (dateWithYear === nowDay.dateWithYear) return time;
  const sameYear = f.year.format(timestamp) === nowDay.year;
  return `${sameYear ? f.date.format(timestamp) : dateWithYear} ${time}`;
}

/** Time only for today's messages; older ones lead with the day and month. */
export function formatMessageTimestamp(
  input: string,
  nowMs: number = Date.now(),
  timeFormatter?: Intl.DateTimeFormat,
): string {
  const timestamp = Date.parse(input);
  if (Number.isNaN(timestamp)) return "";
  const f = currentFormatters();
  return formatParsedWithParts(timestamp, f, nowDayParts(f, nowMs), timeFormatter);
}

/** `is24Hour` overrides the locale's hour cycle with the system clock preference when known. */
export function createMessageTimeFormatter(is24Hour: boolean | undefined, locale?: string) {
  let cached: { timeZone: string; formatter: Intl.DateTimeFormat } | null = null;
  let cacheTimeZone: string | null = null;
  let cacheTodayKey: string | null = null;
  const formattedByInput = new Map<string, string>();
  return (input: string, nowMs?: number): string => {
    const f = currentFormatters();
    if (cached?.timeZone !== f.timeZone) {
      cached = {
        timeZone: f.timeZone,
        formatter: new Intl.DateTimeFormat(locale, {
          hour: "numeric",
          minute: "2-digit",
          timeZone: f.timeZone,
          ...(is24Hour === undefined ? {} : { hourCycle: is24Hour ? "h23" : "h12" }),
        }),
      };
    }
    if (nowMs !== undefined) {
      const timestamp = Date.parse(input);
      if (Number.isNaN(timestamp)) return "";
      return formatParsedWithParts(timestamp, f, nowDayParts(f, nowMs), cached.formatter);
    }
    const today = nowDayParts(f, Date.now());
    if (cacheTimeZone !== f.timeZone || cacheTodayKey !== today.dateWithYear) {
      formattedByInput.clear();
      cacheTimeZone = f.timeZone;
      cacheTodayKey = today.dateWithYear;
    }
    const hit = formattedByInput.get(input);
    if (hit !== undefined) return hit;
    const timestamp = Date.parse(input);
    const formatted = Number.isNaN(timestamp)
      ? ""
      : formatParsedWithParts(timestamp, f, today, cached.formatter);
    if (formattedByInput.size >= MAX_FORMATTED_TIMESTAMPS) {
      const oldest = formattedByInput.keys().next().value;
      if (oldest !== undefined) formattedByInput.delete(oldest);
    }
    formattedByInput.set(input, formatted);
    return formatted;
  };
}
