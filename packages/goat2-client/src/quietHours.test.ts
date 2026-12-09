import { describe, expect, it } from "vitest";
import { DEFAULT_HOST_NOTIFICATION_SETTINGS, isMutedByQuietHours, isQuietWindowActive } from "./quietHours.ts";

describe("quietHours", () => {
  it("handles midnight wrap, IANA DST, fixed offsets, and muteExemptNeedsYou", () => {
    const settings = {
      ...DEFAULT_HOST_NOTIFICATION_SETTINGS,
      quietHours: { enabled: true, start: "22:00", end: "08:00", timezone: "UTC" },
      muteExemptNeedsYou: true,
    };
    const late = new Date("2026-12-10T23:30:00Z");
    expect(isMutedByQuietHours(settings, "bot_reply", late)).toBe(true);
    expect(isMutedByQuietHours(settings, "turn_completed", late)).toBe(true);
    expect(isMutedByQuietHours(settings, "turn_failed", late)).toBe(true);
    expect(isMutedByQuietHours(settings, "needs_you", late)).toBe(false);
    expect(isMutedByQuietHours({ ...settings, muteExemptNeedsYou: false }, "needs_you", late)).toBe(true);

    expect(isQuietWindowActive(settings.quietHours, new Date("2026-12-11T00:00:00Z"))).toBe(true);
    expect(isQuietWindowActive(settings.quietHours, new Date("2026-12-11T07:59:00Z"))).toBe(true);
    expect(isQuietWindowActive(settings.quietHours, new Date("2026-12-11T08:00:00Z"))).toBe(false);

    // Fixed offset +09:00: 14:00 UTC == 23:00 KST -> inside quiet hours.
    expect(
      isQuietWindowActive({ enabled: true, start: "22:00", end: "08:00", timezone: "+09:00" }, new Date("2026-12-10T14:00:00Z")),
    ).toBe(true);

    // IANA DST (America/New_York): winter 03:30Z = 22:30 EST (inside); summer 12:30Z = 08:30 EDT (outside).
    const ny = { enabled: true, start: "22:00", end: "08:00", timezone: "America/New_York" };
    expect(isQuietWindowActive(ny, new Date("2026-01-15T03:30:00Z"))).toBe(true);
    expect(isQuietWindowActive(ny, new Date("2026-07-15T12:30:00Z"))).toBe(false);
  });

  it("fails open on start == end, bad time, or unknown timezone", () => {
    const now = new Date("2026-12-10T23:00:00Z");
    expect(isQuietWindowActive({ enabled: true, start: "22:00", end: "22:00", timezone: "UTC" }, now)).toBe(false);
    expect(isQuietWindowActive({ enabled: true, start: "25:00", end: "08:00", timezone: "UTC" }, now)).toBe(false);
    expect(isQuietWindowActive({ enabled: true, start: "22:00", end: "08:00", timezone: "Mars/Olympus" }, now)).toBe(false);
  });
});
