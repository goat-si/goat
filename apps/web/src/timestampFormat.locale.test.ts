import { afterEach, describe, expect, it, vi } from "vitest";
import { localizeDurationText } from "./durationText.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import {
  formatChatTimestampTooltip,
  formatDayAwareTimestamp,
  formatElapsedDurationLabel,
  formatExpiresInLabel,
  formatRelativeTimeLabel,
  formatShortTimestamp,
  formatUpcomingTimestamp,
} from "./timestampFormat.ts";
import { uiDateTimeFormat } from "./uiDateTime.ts";

const at = new Date(2026, 5, 4, 15, 33).toISOString();
const now = new Date(2026, 5, 4, 15, 45).getTime();
const DAY = 86_400_000;
const spaces = (text: string) => text.replace(/\s/gu, " ");

afterEach(() => setWebLocaleForTest(null));

describe("times follow the interface language and the time format setting", () => {
  it("writes clock times, days and tooltips in Korean", () => {
    setWebLocaleForTest("ko");
    expect(formatShortTimestamp(at, "12-hour")).toBe("오후 3:33");
    expect(formatShortTimestamp(at, "24-hour")).toBe("15:33");
    expect(formatDayAwareTimestamp(at, "12-hour", now + DAY)).toBe("어제 오후 3:33");
    expect(formatDayAwareTimestamp(at, "24-hour", now + 3 * DAY)).toBe("6. 4. 15:33");
    expect(formatUpcomingTimestamp(at, "24-hour", now - DAY)).toBe("내일 15:33");
    expect(formatChatTimestampTooltip(at, "12-hour")).toBe("2026년 6월 4일 오후 3:33");
    expect(uiDateTimeFormat({ hour: "numeric", minute: "2-digit" }, "ko", "24-hour").format(new Date(at))).toBe("15:33");
  });

  it("writes durations and ages in Korean", () => {
    setWebLocaleForTest("ko");
    expect(localizeDurationText("12m 0s")).toBe("12분 0초");
    expect(localizeDurationText("1h 5m 4.9s")).toBe("1시간 5분 4.9초");
    expect(formatRelativeTimeLabel(at, now)).toBe("12분 전");
    expect(formatRelativeTimeLabel(at, now - 12 * 60_000)).toBe("방금");
    expect(formatElapsedDurationLabel(at, now)).toBe("12분");
    expect(formatExpiresInLabel(at, now - 90 * 60_000)).toBe("1시간 18분 후 만료");
  });

  it("takes the language of the render, so a memoized label follows a language change", () => {
    setWebLocaleForTest("en");
    expect(formatShortTimestamp(at, "12-hour", "ko")).toBe("오후 3:33");
    expect(formatRelativeTimeLabel(at, now, "ko")).toBe("12분 전");
  });

  it("builds no formatter for a time it has written before", () => {
    const write = () => ["en", "ko"].map((locale) => {
      setWebLocaleForTest(locale as "en" | "ko");
      return formatShortTimestamp(at, "12-hour") + formatDayAwareTimestamp(at, "12-hour", now + DAY);
    });
    const first = write();
    const formatter = vi.spyOn(Intl, "DateTimeFormat");
    try {
      expect(write()).toEqual(first);
      expect(formatter).not.toHaveBeenCalled();
    } finally {
      formatter.mockRestore();
    }
  });

  it("keeps English as it was", () => {
    setWebLocaleForTest("en");
    expect(spaces(formatShortTimestamp(at, "12-hour"))).toBe("3:33 PM");
    expect(spaces(formatChatTimestampTooltip(at, "12-hour"))).toBe("3:33 PM, 4th June 2026");
    expect(spaces(formatDayAwareTimestamp(at, "12-hour", now + DAY))).toBe("yesterday at 3:33 PM");
    expect(localizeDurationText("12m 0s")).toBe("12m 0s");
    expect(formatRelativeTimeLabel(at, now)).toBe("12m ago");
    expect(formatExpiresInLabel(at, now - 90 * 60_000)).toBe("Expires in 1h 18m");
  });
});
