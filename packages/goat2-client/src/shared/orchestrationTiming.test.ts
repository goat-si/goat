import { describe, expect, it } from "vitest";

import { deriveActiveWorkStartedAt, deriveSubagentElapsedMs } from "./orchestrationTiming.ts";

describe("deriveActiveWorkStartedAt", () => {
  const requestedAt = "2026-09-06T23:33:00.000Z";
  const startedAt = "2026-09-06T23:33:05.000Z";
  const pending = { runId: "old", requestedAt, startedAt: null, completedAt: null };
  const settled = { ...pending, startedAt, completedAt: "2026-09-06T23:33:09.000Z" };

  it.each([null, "2026-09-06T23:34:00.000Z"])("ignores a superseded turn with send time %s", (sent) => {
    const session = { orchestrationStatus: "running", activeRunId: "new" } as const;
    expect(deriveActiveWorkStartedAt(pending, session, sent)).toBe(sent);
  });

  it("stops timing a turn that failed before its provider started", () => {
    const session = { orchestrationStatus: "error", activeRunId: null } as const;
    expect(deriveActiveWorkStartedAt({ ...pending, completedAt: startedAt }, session, null)).toBeNull();
  });

  it.each(["idle", "starting"] as const)("ignores a settled turn while %s", (orchestrationStatus) => {
    expect(deriveActiveWorkStartedAt(settled, { orchestrationStatus, activeRunId: null }, null)).toBeNull();
  });
});

describe("deriveSubagentElapsedMs", () => {
  const startedAt = "2026-09-21T12:00:00.000Z";
  const completedAt = "2026-09-21T12:00:10.000Z";
  const now = Date.parse("2026-09-21T13:00:00.000Z");
  it.each(["idle", "completed", "failed"] as const)(
    "does not count the age of %s work with unknown completion timing",
    (status) => {
      expect(deriveSubagentElapsedMs({ status, startedAt, completedAt: null }, now)).toBeNull();
      expect(deriveSubagentElapsedMs({ status, startedAt, completedAt }, now)).toBe(10_000);
    },
  );
  it("counts a resumed activation despite a stale previous completion timestamp", () => {
    expect(deriveSubagentElapsedMs({ status: "running", startedAt, completedAt }, now)).toBe(
      3_600_000,
    );
    expect(
      deriveSubagentElapsedMs({ status: "running", startedAt: null, completedAt: null }, now),
    ).toBeNull();
  });
});
