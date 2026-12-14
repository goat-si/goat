import { expect, it, vi } from "vite-plus/test";
import { createMessageTimeFormatter, formatMessageTimestamp } from "./messageTimestamp";

it("uses the system-selected 24-hour clock instead of the locale default", () => {
  const time = new Date(2026, 1, 3, 18, 5, 0);
  const clock = new Intl.DateTimeFormat("en-US", {
    hour: "numeric",
    minute: "2-digit",
    hourCycle: "h23",
  });
  expect(formatMessageTimestamp(time.toISOString(), time.getTime(), clock)).toBe("18:05");
});

it("updates a cached formatter when the system time zone changes", () => {
  const previous = process.env.TZ;
  vi.useFakeTimers({ now: 0 });
  const instant = "2026-11-07T04:45:43.877Z";
  try {
    process.env.TZ = "America/New_York";
    const clock = createMessageTimeFormatter(true, "en-US");
    expect(clock(instant, Date.parse(instant))).toBe("23:45");
    process.env.TZ = "Asia/Bangkok";
    vi.advanceTimersByTime(1000);
    expect(clock(instant, Date.parse(instant))).toBe("11:45");
  } finally {
    vi.useRealTimers();
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
});

it("caches same-day timestamp formatting and invalidates immediately at midnight rollover", () => {
  const previous = process.env.TZ;
  vi.useFakeTimers({ now: Date.parse("2026-11-08T23:59:59.600Z") });
  const parseSpy = vi.spyOn(Date, "parse");
  try {
    process.env.TZ = "UTC";
    const clock = createMessageTimeFormatter(true, "en-US");
    const earlierToday = "2026-11-08T10:15:00.000Z";
    const expectedDatePrefix = new Intl.DateTimeFormat(undefined, {
      month: "numeric",
      day: "numeric",
      timeZone: "UTC",
    }).format(Date.parse(earlierToday));
    expect(clock(earlierToday)).toBe("10:15");

    parseSpy.mockClear();
    for (let i = 0; i < 200; i += 1) {
      expect(clock(earlierToday)).toBe("10:15");
    }
    // Same-second cache hit: zero repeated Date.parse / Intl formatting calls for cached ISO timestamps.
    expect(parseSpy).not.toHaveBeenCalled();

    // Advance 500ms across midnight (23:59:59.600 -> 00:00:00.100, less than ZONE_RECHECK_MS = 1000ms):
    // must immediately roll over to show date + time.
    vi.advanceTimersByTime(500);
    const afterMidnight = `${expectedDatePrefix} 10:15`;
    expect(clock(earlierToday)).toBe(afterMidnight);

    // Explicit nowMs must bypass the default-clock cache without corrupting it.
    expect(clock(earlierToday, Date.parse("2026-11-08T12:00:00.000Z"))).toBe("10:15");
    expect(formatMessageTimestamp("invalid", Number.NaN)).toBe("");
    expect(clock("invalid", Number.NaN)).toBe("");
    parseSpy.mockClear();
    expect(clock(earlierToday)).toBe(afterMidnight);
    expect(parseSpy).not.toHaveBeenCalled();
  } finally {
    parseSpy.mockRestore();
    vi.useRealTimers();
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
});
