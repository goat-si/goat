import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "./i18n/index.ts";
import {
  formatDayAwareTimestamp,
  formatRelativeTimeLabel,
  formatShortTimestamp,
} from "./timestampFormat.ts";

const at = new Date(2026, 5, 4, 15, 33).toISOString();
const now = new Date(2026, 5, 4, 15, 45).getTime();
const DAY = 86_400_000;

afterEach(() => setWebLocaleForTest(null));

describe("times follow the interface language and the time format setting", () => {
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
});
