import { type TimestampFormat } from "@goat2/contracts/settings";
import { localizeDurationText } from "./durationText.ts";
import { getWebLocale, webT, type WebLocale } from "./i18n/index.ts";

function getTimestampFormatOptions(
  timestampFormat: TimestampFormat,
  includeSeconds: boolean,
): Intl.DateTimeFormatOptions {
  const baseOptions: Intl.DateTimeFormatOptions = {
    hour: "numeric",
    minute: "2-digit",
    ...(includeSeconds ? { second: "2-digit" } : {}),
  };

  if (timestampFormat === "locale") {
    return baseOptions;
  }

  return {
    ...baseOptions,
    hour12: timestampFormat === "12-hour",
  };
}

function resolveTimestampLocale(systemLocale: string | null | undefined): string | undefined {
  const tag = systemLocale?.trim();
  if (!tag) return undefined;

  try {
    // Reject structurally invalid tags; let ICU fall back for valid tags it lacks data for.
    Intl.DateTimeFormat.supportedLocalesOf([tag]);
    return tag;
  } catch {
    return undefined;
  }
}

function readHostSystemLocale(): string | null {
  if (typeof window === "undefined") return null;
  return window.goat2Desktop?.getSystemLocale?.() ?? window.desktopBridge?.getSystemLocale?.() ?? null;
}

export const timestampLocale = resolveTimestampLocale(readHostSystemLocale());

const languageOf = (tag: string) => tag.toLowerCase().split(/[-_]/u)[0];

/**
 * The locale dates and times are written in: the person's interface language, in the system's regional variant when the
 * system uses the same language (en-GB under English), else the language alone. Undefined is the runtime's own locale.
 * Renders pass their useWebLocale() so a memoized label follows a language change.
 */
export function uiTimeLocale(locale: WebLocale = getWebLocale()): string | undefined {
  const system = timestampLocale ?? Intl.DateTimeFormat().resolvedOptions().locale;
  return languageOf(system) === languageOf(locale) ? timestampLocale : locale;
}

const WEEKDAY_INDEXES = [0, 1, 2, 3, 4, 5, 6] as const;
type WeekdayIndex = (typeof WEEKDAY_INDEXES)[number];

type LocaleWithWeekInfo = Intl.Locale & {
  readonly weekInfo?: { readonly firstDay: number };
  getWeekInfo?: () => { readonly firstDay: number };
};

/**
 * First weekday of a locale as a `Date#getDay` index (0 is Sunday), or
 * `undefined` when the runtime has no week data, so callers keep their own
 * default.
 */
function resolveWeekStartsOn(locale: string | undefined): WeekdayIndex | undefined {
  try {
    const resolved: LocaleWithWeekInfo = new Intl.Locale(
      locale ?? Intl.DateTimeFormat().resolvedOptions().locale,
    );
    // Week info counts Monday as 1 and Sunday as 7.
    const firstDay = resolved.getWeekInfo?.().firstDay ?? resolved.weekInfo?.firstDay;
    return firstDay === undefined ? undefined : WEEKDAY_INDEXES[firstDay % 7];
  } catch {
    return undefined;
  }
}

export const weekStartsOn = resolveWeekStartsOn(timestampLocale);

// A formatter keeps the default zone it was built in, so default-zone formatters run in UTC
// on the wall-clock time, which Date reads from the current zone.
function wallClockAsUtc(date: Date): Date {
  return new Date(date.getTime() - date.getTimezoneOffset() * 60_000);
}

/** The 12- or 24-hour clock the system uses, kept when the interface language differs from the system's. */
function systemHourCycle(includeSeconds: boolean) {
  return new Intl.DateTimeFormat(timestampLocale, getTimestampFormatOptions("locale", includeSeconds)).resolvedOptions()
    .hourCycle;
}

const timestampFormatterCache = new Map<string, Intl.DateTimeFormat>();

function getTimestampFormatter(
  timestampFormat: TimestampFormat,
  includeSeconds: boolean,
  timeZone = "UTC",
  locale = uiTimeLocale(),
): Intl.DateTimeFormat {
  const cacheKey = `${timestampFormat}:${includeSeconds ? "seconds" : "minutes"}:${timeZone}:${locale ?? ""}`;
  const cachedFormatter = timestampFormatterCache.get(cacheKey);
  if (cachedFormatter) {
    return cachedFormatter;
  }

  const hourCycle =
    timestampFormat === "locale" && locale !== timestampLocale
      ? systemHourCycle(includeSeconds)
      : undefined;
  const formatter = new Intl.DateTimeFormat(locale, {
    ...getTimestampFormatOptions(timestampFormat, includeSeconds),
    ...(hourCycle === undefined ? {} : { hourCycle }),
    timeZone,
  });
  timestampFormatterCache.set(cacheKey, formatter);
  return formatter;
}

function formatTime(date: Date, timestampFormat: TimestampFormat, timeZone?: string, locale?: WebLocale): string {
  const timeLocale = uiTimeLocale(locale);
  return timeZone
    ? getTimestampFormatter(timestampFormat, false, timeZone, timeLocale).format(date)
    : getTimestampFormatter(timestampFormat, false, "UTC", timeLocale).format(wallClockAsUtc(date));
}

export function resolveHour12(timestampFormat: TimestampFormat): boolean {
  return getTimestampFormatter(timestampFormat, false).resolvedOptions().hour12 ?? false;
}

function parseTimestampDate(isoDate: string): Date | null {
  const date = new Date(isoDate);
  return Number.isNaN(date.getTime()) ? null : date;
}

export function formatTimestamp(isoDate: string, timestampFormat: TimestampFormat): string {
  const date = parseTimestampDate(isoDate);
  if (!date) return "";
  return getTimestampFormatter(timestampFormat, true).format(wallClockAsUtc(date));
}

// English only: the tooltip's ordinal suffix and day-before-month order below are English. Other languages take
// Intl's own long date.
const monthNameFormatter = new Intl.DateTimeFormat("en-US", { month: "long", timeZone: "UTC" });

function ordinalSuffix(day: number): string {
  const lastTwo = day % 100;
  if (lastTwo >= 11 && lastTwo <= 13) return "th";
  switch (day % 10) {
    case 1:
      return "st";
    case 2:
      return "nd";
    case 3:
      return "rd";
    default:
      return "th";
  }
}

export function formatChatTimestampTooltip(
  isoDate: string,
  timestampFormat: TimestampFormat,
  locale: WebLocale = getWebLocale(),
): string {
  const date = parseTimestampDate(isoDate);
  if (!date) return "";
  if (locale !== "en") {
    const { hour12, hourCycle } = getTimestampFormatter(timestampFormat, false, "UTC", uiTimeLocale(locale)).resolvedOptions();
    return new Intl.DateTimeFormat(uiTimeLocale(locale), {
      ...getTimestampFormatOptions("locale", false),
      ...(hourCycle ? { hourCycle } : { hour12 }),
      year: "numeric",
      month: "long",
      day: "numeric",
      timeZone: "UTC",
    }).format(wallClockAsUtc(date));
  }
  const time = formatTime(date, timestampFormat, undefined, locale);
  const day = date.getDate();
  const month = monthNameFormatter.format(wallClockAsUtc(date));
  const year = date.getFullYear();
  return `${time}, ${day}${ordinalSuffix(day)} ${month} ${year}`;
}

export function formatFullTimestamp(isoDate: string, timestampFormat: TimestampFormat, locale?: WebLocale): string {
  return new Date(isoDate).toLocaleString(
    uiTimeLocale(locale),
    timestampFormat === "locale" ? undefined : { hour12: timestampFormat === "12-hour" },
  );
}

export function formatShortTimestamp(
  isoDate: string,
  timestampFormat: TimestampFormat,
  locale?: string,
): string {
  const date = parseTimestampDate(isoDate);
  if (!date) return "";
  return getTimestampFormatter(timestampFormat, false, "UTC", locale).format(wallClockAsUtc(date));
}

export function formatTimeOfDay(timeOfDay: string, timestampFormat: TimestampFormat): string {
  const match = /^(\d{1,2}):(\d{2})$/.exec(timeOfDay);
  if (!match) return timeOfDay;
  return getTimestampFormatter(timestampFormat, false).format(
    Date.UTC(2000, 0, 1, Number(match[1]), Number(match[2])),
  );
}

const numericDateOptions: Intl.DateTimeFormatOptions = { month: "numeric", day: "numeric" };
const numericDateWithYearOptions: Intl.DateTimeFormatOptions = {
  ...numericDateOptions,
  year: "numeric",
};

interface CalendarDay {
  year: number;
  /** Days since the epoch, so differences are whole days across DST shifts. */
  index: number;
}

function calendarDay(date: Date, timeZone: string | undefined): CalendarDay {
  if (!timeZone) {
    const year = date.getFullYear();
    return { year, index: Date.UTC(year, date.getMonth(), date.getDate()) / 86_400_000 };
  }
  const parts = new Intl.DateTimeFormat("en-US", {
    timeZone,
    year: "numeric",
    month: "numeric",
    day: "numeric",
  }).formatToParts(date);
  const part = (type: Intl.DateTimeFormatPartTypes) =>
    Number(parts.find((entry) => entry.type === type)?.value);
  const year = part("year");
  return { year, index: Date.UTC(year, part("month") - 1, part("day")) / 86_400_000 };
}

const numericDateFormatterCache = new Map<string, Intl.DateTimeFormat>();

function formatNumericDate(date: Date, sameYear: boolean, timeZone: string | undefined, locale?: WebLocale): string {
  const timeLocale = uiTimeLocale(locale);
  const cacheKey = `${sameYear}:${timeZone ?? "UTC"}:${timeLocale ?? ""}`;
  let formatter = numericDateFormatterCache.get(cacheKey);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat(timeLocale, {
      ...(sameYear ? numericDateOptions : numericDateWithYearOptions),
      timeZone: timeZone ?? "UTC",
    });
    numericDateFormatterCache.set(cacheKey, formatter);
  }
  return formatter.format(timeZone ? date : wallClockAsUtc(date));
}

export function formatDayAwareTimestamp(
  isoDate: string,
  timestampFormat: TimestampFormat,
  nowMs: number = Date.now(),
  timeZone?: string,
  locale?: WebLocale,
): string {
  const date = parseTimestampDate(isoDate);
  if (!date) return "";
  const time = formatTime(date, timestampFormat, timeZone, locale);

  const today = calendarDay(new Date(nowMs), timeZone);
  const messageDay = calendarDay(date, timeZone);
  const dayDiff = today.index - messageDay.index;

  if (dayDiff <= 0) return time;
  if (dayDiff === 1) return webT("time.yesterdayAt", { time }, locale);
  return `${formatNumericDate(date, messageDay.year === today.year, timeZone, locale)} ${time}`;
}

/** `timeZone` overrides the system's current zone. */
export function formatUpcomingTimestamp(
  isoDate: string,
  timestampFormat: TimestampFormat,
  nowMs: number = Date.now(),
  timeZone?: string,
  locale?: WebLocale,
): string {
  const date = parseTimestampDate(isoDate);
  if (!date) return "";
  const time = formatTime(date, timestampFormat, timeZone, locale);

  const today = calendarDay(new Date(nowMs), timeZone);
  const targetDay = calendarDay(date, timeZone);
  const dayDiff = targetDay.index - today.index;

  if (dayDiff < 0) return formatDayAwareTimestamp(isoDate, timestampFormat, nowMs, timeZone, locale);
  if (dayDiff === 0) return time;
  if (dayDiff === 1) return webT("time.tomorrowAt", { time }, locale);
  return `${formatNumericDate(date, targetDay.year === today.year, timeZone, locale)} ${time}`;
}

type RelativeTimeParts = { value: string; suffix: string | null };
export type RelativeTimeState =
  | { status: "missing" }
  | { status: "invalid" }
  | { status: "relative"; value: string; suffix: string | null };

const MINUTE_MS = 60_000;
const HOUR_MS = 3_600_000;
const DAY_MS = 86_400_000;

function relativeTimeUnitMs(elapsedMs: number): number {
  if (elapsedMs < HOUR_MS) return MINUTE_MS;
  if (elapsedMs < DAY_MS) return HOUR_MS;
  return DAY_MS;
}

/** Elapsed time floored to formatRelativeTime precision; equal labels yield equal values. */
export function relativeTimeElapsedMs(isoDate: string, nowMs: number = Date.now()): number | null {
  const date = parseTimestampDate(isoDate);
  if (!date) return null;
  const elapsedMs = Math.max(0, nowMs - date.getTime());
  const unitMs = relativeTimeUnitMs(elapsedMs);
  return Math.floor(elapsedMs / unitMs) * unitMs;
}

export function msUntilRelativeTimeChange(
  isoDate: string,
  nowMs: number = Date.now(),
): number | null {
  const date = parseTimestampDate(isoDate);
  if (!date) return null;
  const elapsedMs = Math.max(0, nowMs - date.getTime());
  const unitMs = relativeTimeUnitMs(elapsedMs);
  const nextChangeMs = date.getTime() + (Math.floor(elapsedMs / unitMs) + 1) * unitMs;
  // Delays above 2^31-1 fire immediately; cap safely and let callers reschedule.
  return Math.min(nextChangeMs - nowMs, DAY_MS);
}

/** English keeps its value and suffix apart; other languages order them their own way, so they come as one value. */
export function formatRelativeElapsed(elapsedMs: number, locale: WebLocale = getWebLocale()): RelativeTimeParts {
  const parts = englishRelativeElapsed(elapsedMs);
  if (parts.suffix === null) return { value: webT("time.justNow", undefined, locale), suffix: null };
  if (locale === "en") return parts;
  return { value: webT("time.ago", { duration: localizeDurationText(parts.value, locale) }, locale), suffix: null };
}

function englishRelativeElapsed(elapsedMs: number): RelativeTimeParts {
  const seconds = Math.floor(elapsedMs / 1000);
  if (seconds < 60) return { value: "just now", suffix: null };
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return { value: `${minutes}m`, suffix: "ago" };
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return { value: `${hours}h`, suffix: "ago" };
  const days = Math.floor(hours / 24);
  return { value: `${days}d`, suffix: "ago" };
}

export function formatRelativeTime(
  isoDate: string,
  nowMs: number = Date.now(),
  locale?: WebLocale,
): RelativeTimeParts | null {
  const elapsedMs = relativeTimeElapsedMs(isoDate, nowMs);
  return elapsedMs === null ? null : formatRelativeElapsed(elapsedMs, locale);
}

export function formatRelativeTimeLabel(isoDate: string, nowMs: number = Date.now(), locale?: WebLocale) {
  const relative = formatRelativeTime(isoDate, nowMs, locale);
  if (!relative) return "";
  return relative.suffix ? `${relative.value} ${relative.suffix}` : relative.value;
}

export function formatElapsedDurationLabel(isoDate: string, nowMs: number = Date.now(), locale?: WebLocale): string {
  const date = parseTimestampDate(isoDate);
  if (!date) return "";
  const diffMs = nowMs - date.getTime();
  const seconds = Math.floor(diffMs / 1000);
  if (seconds < 5) return webT("time.justNow", undefined, locale);
  if (seconds < 60) return localizeDurationText(`${seconds}s`, locale);

  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return localizeDurationText(`${minutes}m`, locale);

  const hours = Math.floor(minutes / 60);
  if (hours < 24) return localizeDurationText(`${hours}h`, locale);

  return localizeDurationText(`${Math.floor(hours / 24)}d`, locale);
}

/** Pass nowMs to match a parent-driven render tick. */
export function formatExpiresInLabel(isoDate: string, nowMs: number = Date.now(), locale?: WebLocale): string {
  const date = parseTimestampDate(isoDate);
  if (!date) return "";
  const diffMs = date.getTime() - nowMs;
  if (diffMs <= 0) return webT("time.expired", undefined, locale);

  const totalSeconds = Math.floor(diffMs / 1000);
  if (totalSeconds < 5) return webT("time.expiresInAMoment", undefined, locale);
  const parts = [
    [Math.floor(totalSeconds / 86_400), "d"],
    [Math.floor((totalSeconds % 86_400) / 3_600), "h"],
    [Math.floor((totalSeconds % 3_600) / 60), "m"],
    [totalSeconds % 60, "s"],
  ] as const;
  const time = parts.flatMap(([count, unit]) => (count > 0 ? [`${count}${unit}`] : [])).join(" ");
  return webT("time.expiresIn", { time: localizeDurationText(time, locale) }, locale);
}
