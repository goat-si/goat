import { describe, expect, it } from "vitest";
import {
  buildProactiveActionFrame,
  computeProactiveSnoozeUntilMs,
  DEFAULT_PROACTIVE_BOT_SETTINGS,
  extractProactiveStatusFromFrame,
  isQuietHoursActive,
  sha256HexUtf8,
} from "./proactive.ts";

describe("proactive client helpers", () => {
  it("computes standard FIPS 180-4 SHA-256 digests including UTF-8 and emoji", () => {
    const vectors: ReadonlyArray<readonly [string, string]> = [
      ["", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"],
      ["abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"],
      ["확인했습니다 👍", "a753246849adfb9abe6f8528d884ca9dd9f497965da556e23d6e4e0cc29aa45c"],
      ["a".repeat(200), "c2a908d98f5df987ade41b5fce213067efbcc21ef2240212a41e54b5e7c28ae5"],
    ];
    for (const [sample, expected] of vectors) {
      expect(sha256HexUtf8(sample)).toBe(expected);
    }
  });

  it("builds proactive_action frames and extracts proactive_changed snapshots", () => {
    const frame = buildProactiveActionFrame("req-1", "cid-1", { action: "get_status" });
    expect(frame.type).toBe("proactive_action");
    expect(frame.action.action).toBe("get_status");
    expect(DEFAULT_PROACTIVE_BOT_SETTINGS.enabled).toBe(true);

    const status = {
      enabled: true,
      paused: false,
      unreadBriefings: 1,
      pendingDrafts: 0,
      dailyTokensUsed: 0,
      dailyTokenBudget: 50_000,
      discordTokenConfigured: false,
    };
    expect(
      extractProactiveStatusFromFrame({
        type: "proactive_changed",
        subId: "cards",
        status,
      }),
    ).toEqual(status);
  });

  it("reads the quiet hours window like the host does, including the midnight wrap", () => {
    const at = (hour: number, minute = 0) => Date.UTC(2026, 11, 22, hour, minute);
    const quiet = { enabled: true, start: "22:00", end: "08:00", timezone: "UTC" };
    expect(isQuietHoursActive(quiet, at(23))).toBe(true);
    expect(isQuietHoursActive(quiet, at(7, 59))).toBe(true);
    expect(isQuietHoursActive(quiet, at(8))).toBe(false);
    expect(isQuietHoursActive(quiet, at(12))).toBe(false);
    expect(isQuietHoursActive({ ...quiet, timezone: "+09:00" }, at(14))).toBe(true);
    expect(isQuietHoursActive({ ...quiet, timezone: "Asia/Seoul" }, at(14))).toBe(true);
    expect(isQuietHoursActive({ ...quiet, timezone: "Asia/Seoul" }, at(1))).toBe(false);
    expect(isQuietHoursActive({ ...quiet, enabled: false }, at(23))).toBe(false);
    expect(isQuietHoursActive({ ...quiet, end: "22:00" }, at(23))).toBe(false);
    expect(isQuietHoursActive({ ...quiet, start: "25:00" }, at(23))).toBe(false);
    expect(isQuietHoursActive({ ...quiet, timezone: "Mars/Olympus" }, at(23))).toBe(false);
    expect(isQuietHoursActive(undefined, at(23))).toBe(false);
  });

  it("computes snooze deadlines deterministically", () => {
    const base = Date.UTC(2026, 11, 12, 10, 0, 0);
    expect(computeProactiveSnoozeUntilMs(base, "1h")).toBe(base + 3_600_000);
    expect(computeProactiveSnoozeUntilMs(base, "4h")).toBe(base + 14_400_000);
    expect(computeProactiveSnoozeUntilMs(base, "tomorrow_morning")).toBeGreaterThan(base);
  });
});
