import { describe, expect, it } from "vitest";
import { isCompletedOneShot } from "./oneShotRoutine.ts";
import type { RoutineEntry } from "../../settings/routines/types.ts";

const NOW = Date.parse("2026-12-24T12:00:00Z");
const routine = (patch: Partial<RoutineEntry>): RoutineEntry => ({
  id: "r", title: "Remind me", prompt: "p", enabled: false, schedule: { type: "fixed_time", timeOfDay: "09:00" }, nextRunAt: null,
  lastRunAt: "2026-12-24T09:00:05Z", lastRunStatus: "succeeded", lastRunError: null, lastRunThreadId: null, runCount: 1, notificationPolicy: "all_runs",
  projectTitle: null, createdBy: "agent", createdByThreadId: null, createdByThreadTitle: null, createdAt: "2026-12-24T08:00:00Z", boundThreadId: "t",
  gateScript: null, expiresAt: "2026-12-24T10:00:00Z", ...patch,
});
const done = (patch: Partial<RoutineEntry>, timeZone: string | null = "UTC") => isCompletedOneShot(routine(patch), NOW, timeZone);

describe("isCompletedOneShot", () => {
  it("is a timed routine that ended after its one successful run", () => {
    expect(done({})).toBe(true);
    expect(done({ schedule: { type: "interval", everyMs: 3_600_000 }, expiresAt: "2026-12-24T09:30:00Z" })).toBe(true);
  });

  it.each([
    ["is paused, not ended", { expiresAt: null }],
    ["is still on", { enabled: true }],
    ["ends later", { expiresAt: "2026-12-24T13:00:00Z" }],
    ["failed", { lastRunStatus: "failed" }],
    ["is running", { lastRunStatus: "running" }],
    ["never ran", { lastRunStatus: "never", runCount: 0, lastRunAt: null }],
    ["ran more than once", { runCount: 2 }],
    ["has a pre-check, which also counts a run that did nothing", { gateScript: "test -f x" }],
    ["waits for requests", { schedule: { type: "webhook" } as RoutineEntry["schedule"] }],
  ] satisfies ReadonlyArray<readonly [string, Partial<RoutineEntry>]>)("keeps a routine that %s", (_, patch) => {
    expect(done(patch)).toBe(false);
  });

  it("keeps a daily routine that ran once and then missed its other days", () => {
    expect(done({ lastRunAt: "2026-12-20T09:00:05Z" })).toBe(false);
    expect(done({ schedule: { type: "interval", everyMs: 60_000 } })).toBe(false);
  });

  it("reads the due time in the host's time zone, and keeps the row when that zone is unknown", () => {
    // 18:00 in Seoul is 09:00 UTC, so the next run was due on the 25th, after the end.
    const seoul = { schedule: { type: "fixed_time", timeOfDay: "18:00" } } as const;
    expect(done(seoul, "Asia/Seoul")).toBe(true);
    expect(done({ schedule: { type: "fixed_time", timeOfDay: "09:30" } }, "UTC")).toBe(false);
    expect(done({}, null)).toBe(false);
    expect(done({}, "Not/AZone")).toBe(false);
  });

  it("is a one-time run weeks away, held back by a start", () => {
    // Asked for on Monday 28 December: "Monday, January 18, once".
    const january18 = routine({
      schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1] }, createdAt: "2026-12-28T01:00:00Z",
      startsAt: "2027-01-18T00:00:00Z", expiresAt: "2027-01-19T00:00:00Z", lastRunAt: "2027-01-18T09:00:05Z",
    });
    const at = (iso: string, patch: Partial<RoutineEntry> = {}) => isCompletedOneShot({ ...january18, ...patch }, Date.parse(iso), "UTC");
    expect(at("2027-01-19T00:00:00Z")).toBe(true);
    // Before its run it is on and has not run.
    expect(at("2027-01-05T00:00:00Z", { enabled: true, runCount: 0, lastRunStatus: "never", lastRunAt: null })).toBe(false);
    // An interval run by hand just before its start leaves nothing due by its own count, and still missed its run.
    expect(at("2027-01-19T00:00:00Z", {
      schedule: { type: "interval", everyMs: 3_600_000 }, expiresAt: "2027-01-18T00:30:00Z", lastRunAt: "2027-01-17T23:40:00Z",
    })).toBe(false);
    // A manual run on January 5 is not the run it was made for.
    expect(at("2027-01-19T00:00:00Z", { lastRunAt: "2027-01-05T10:00:00Z" })).toBe(false);
  });

  it("skips weekdays the routine does not run on", () => {
    // Thursday 24 December: only Thursdays, ended the next Wednesday.
    const now = Date.parse("2026-12-31T00:00:00Z");
    const weekly = routine({ schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [4] }, expiresAt: "2026-12-30T12:00:00Z" });
    expect(isCompletedOneShot(weekly, now, "UTC")).toBe(true);
    expect(isCompletedOneShot({ ...weekly, schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 4] } }, now, "UTC")).toBe(false);
  });
});
