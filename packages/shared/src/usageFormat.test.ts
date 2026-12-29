// @effect-diagnostics globalDate:off -- A fixed instant keeps calendar-window assertions deterministic.
import { describe, expect, it, vi } from "vite-plus/test";
import type { UsageSource } from "@goat2/contracts";

import { formatHourShort, makeWindow, usageSourceMessages } from "./usageFormat.ts";

function malformedSource(count: number, overrides: Partial<UsageSource> = {}): UsageSource {
  return {
    fingerprint: {
      hostId: "demo-host",
      provider: "codex",
      resolvedHomePath: "/demo/codex",
      volumeId: "demo-volume",
    },
    status: "partial",
    scannedFiles: 1,
    skippedFiles: 0,
    malformedRecords: count,
    distinctSessions: 1,
    message: `${count} malformed or inconsistent usage record(s) were skipped; usage may be incomplete.`,
    ...overrides,
  };
}

describe("cross-platform usage source dedup and timezone edge cases", () => {
  it("deduplicates shared Windows and WSL malformed counts without collapsing distinct volumes or providers", () => {
    const windows = malformedSource(3, {
      fingerprint: {
        hostId: "MainPC",
        provider: "claude",
        resolvedHomePath: "C:\\Users\\user\\.claude\\projects",
        volumeId: "1280555009:3659174697951285",
        physicalSourceId: "physical-claude-projects",
      },
    });
    const wsl = malformedSource(3, {
      fingerprint: {
        ...windows.fingerprint,
        resolvedHomePath: "/mnt/c/Users/user/.claude/projects",
        volumeId: "112:3659174697951287",
      },
    });
    for (const sources of [[windows, wsl], [wsl, windows]]) {
      expect(usageSourceMessages(sources)).toEqual([
        "3 malformed or inconsistent usage record(s) were skipped; usage may be incomplete.",
      ]);
    }
    expect(
      usageSourceMessages([
        windows,
        { ...wsl, fingerprint: { ...wsl.fingerprint, provider: "codex" as const } },
      ]),
    ).toEqual([
      "6 malformed or inconsistent usage record(s) were skipped; usage may be incomplete.",
    ]);
  });

  it("disambiguates DST fall-back hours and degrades an unknown resolved timezone to UTC", () => {
    expect(formatHourShort("2026-11-01T05:37:00.000Z", "America/New_York")).toBe("1 AM EDT");
    expect(formatHourShort("2026-11-01T06:37:00.000Z", "America/New_York")).toBe("1 AM EST");
    expect(() => formatHourShort("2026-08-11T12:37:00.000Z", "Etc/Unknown")).toThrow(RangeError);

    const resolved = new Intl.DateTimeFormat().resolvedOptions();
    const spy = vi
      .spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions")
      .mockReturnValue({ ...resolved, timeZone: "Etc/Unknown" });
    try {
      expect(makeWindow(1, new Date("2026-08-11T12:37:42.123Z"), "hour").timeZone).toBe("UTC");
    } finally {
      spy.mockRestore();
    }
  });
});
