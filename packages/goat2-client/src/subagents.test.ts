import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import {
  applyChildReportedDraft,
  applyChildStartedDraft,
  isTerminalSubagentStatus,
  mergeNativeSubagentCandidate,
  resolveEffectiveChildTiming,
  type ChildSubagentDraft,
  type NativeSubagentCandidate,
  type SubagentTimePort,
} from "./subagents.ts";

const msPort: SubagentTimePort<number> = {
  parse: (value) => {
    if (value == null) return null;
    const ms = Date.parse(value);
    return Number.isFinite(ms) ? ms : null;
  },
  toEpochMs: (value) => value,
};

const makeCard = (overrides: Partial<ThreadCard> = {}): ThreadCard => ({
  id: "child-1",
  kind: "worker",
  title: "Child worker",
  projectId: "proj-1",
  botId: null,
  parent: { threadId: "parent-1", byItemId: "mcp:run-1:tool-1" },
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer",
  archivedAt: null,
  updatedAt: "2026-12-08T00:01:00.000Z",
  epoch: "ep-1",
  appliedSeq: 1,
  cardSeq: 1,
  ...overrides,
});

describe("child draft fold, timing reconciliation, and native merge", () => {
  it("folds child.started / child.reported with seq guards and restart clearing", () => {
    const drafts = new Map<string, ChildSubagentDraft<number>>();
    const reports = new Map<string, string>();

    expect(
      applyChildStartedDraft(drafts, reports, { seq: 10, childThreadId: "c1", runId: "r1", task: "first", at: 1000 }),
    ).toBe(true);
    expect(
      applyChildReportedDraft(drafts, reports, {
        seq: 12,
        childThreadId: "c1",
        runId: "r1",
        status: "completed",
        summary: "done",
        at: 2000,
      }),
    ).toBe(true);
    expect(reports.get("c1")).toBe("completed");

    // Stale or duplicate child.started is ignored and preserves report state
    expect(
      applyChildStartedDraft(drafts, reports, { seq: 10, childThreadId: "c1", runId: "r1", task: "dup", at: 1000 }),
    ).toBe(false);
    expect(
      applyChildStartedDraft(drafts, reports, { seq: 12, childThreadId: "c1", runId: "r1", task: "same-seq", at: 2000 }),
    ).toBe(false);
    expect(reports.get("c1")).toBe("completed");
    expect(drafts.get("c1")?.status).toBe("completed");

    // Newer child.started restarts draft and clears report map
    expect(
      applyChildStartedDraft(drafts, reports, { seq: 15, childThreadId: "c1", runId: null, task: "round 2", at: 3000 }),
    ).toBe(true);
    expect(reports.has("c1")).toBe(false);
    expect(drafts.get("c1")).toMatchObject({
      seq: 10,
      lastSeq: 15,
      runId: "r1",
      task: "round 2",
      status: "running",
      result: null,
      startedAt: 3000,
      completedAt: null,
    });

    // Older child.reported after restart is ignored
    expect(
      applyChildReportedDraft(drafts, reports, {
        seq: 14,
        childThreadId: "c1",
        runId: "r1",
        status: "failed",
        summary: "stale",
        at: 2500,
      }),
    ).toBe(false);
    expect(reports.has("c1")).toBe(false);
  });

  it("reconciles child timing across restart, fence, newer card failure, and settled idle fallback", () => {
    const restartedDraft: ChildSubagentDraft<number> = {
      seq: 1,
      lastSeq: 5,
      childThreadId: "c1",
      runId: "r2",
      task: "round 2",
      status: "running",
      result: null,
      startedAt: Date.parse("2026-12-08T00:05:00.000Z"),
      completedAt: null,
      updatedAt: Date.parse("2026-12-08T00:05:00.000Z"),
    };
    // Stale completed card older than restart keeps running
    const staleCard = makeCard({
      status: "idle",
      latestRunOutcome: "completed",
      latestRunCompletedAt: "2026-12-08T00:02:00.000Z",
      updatedAt: "2026-12-08T00:02:00.000Z",
    });
    expect(resolveEffectiveChildTiming(restartedDraft, staleCard, msPort).status).toBe("running");

    // Fenced card overrides even when older than restart
    const fencedCard = makeCard({
      fenced: { at: "2026-12-08T00:02:00.000Z", reason: "log_write_failed" },
      updatedAt: "2026-12-08T00:02:00.000Z",
      latestAnswerExcerpt: "partial",
    });
    expect(resolveEffectiveChildTiming(restartedDraft, fencedCard, msPort)).toMatchObject({
      status: "interrupted",
      result: "partial",
    });

    // Newer failed card overrides earlier completed draft
    const completedDraft: ChildSubagentDraft<number> = {
      ...restartedDraft,
      status: "completed",
      reportedStatus: "completed",
      completedAt: Date.parse("2026-12-08T00:06:00.000Z"),
      updatedAt: Date.parse("2026-12-08T00:06:00.000Z"),
    };
    const newerFailedCard = makeCard({
      status: "failed",
      updatedAt: "2026-12-08T00:07:00.000Z",
    });
    expect(resolveEffectiveChildTiming(completedDraft, newerFailedCard, msPort).status).toBe("failed");
  });

  it("merges native subagent candidates across completed and live reopen events", () => {
    const base: NativeSubagentCandidate<number> = {
      subagentId: "s1",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      runId: "r1",
      childThreadId: null,
      status: "completed",
      title: "Planner",
      prompt: "plan",
      model: "gpt-5",
      result: "ok",
      startedAt: 1000,
      completedAt: 2000,
      updatedAt: 2000,
      lastSeq: 5,
    };

    // Live item with older timestamp does not overwrite completed
    const staleLive: NativeSubagentCandidate<number> = {
      ...base,
      status: "running",
      title: null,
      prompt: "",
      model: null,
      result: null,
      startedAt: 1500,
      completedAt: null,
      updatedAt: 1500,
      lastSeq: 0,
    };
    expect(
      mergeNativeSubagentCandidate(base, staleLive, { isLive: true, activeRunId: "r1", toEpochMs: (x) => x }),
    ).toBe(base);

    // Live item with newer timestamp reopens completed -> running while keeping metadata and widest span
    const reopened = mergeNativeSubagentCandidate(
      base,
      { ...staleLive, updatedAt: 3000, startedAt: 2500 },
      { isLive: true, activeRunId: "r1", toEpochMs: (x) => x },
    );
    expect(reopened).toMatchObject({
      status: "running",
      title: "Planner",
      prompt: "plan",
      model: "gpt-5",
      startedAt: 1000,
      updatedAt: 3000,
      lastSeq: 5,
    });
  });

  it("preserves monotonic seq and report-map invariants over 500 seeded child event traces", () => {
    let seed = 0x517cc1b7;
    const nextInt = (max: number) => {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      return seed % max;
    };
    const statuses = ["completed", "failed", "interrupted", "interrupted_by_restart", "unknown"] as const;

    for (let t = 0; t < 500; t++) {
      const drafts = new Map<string, ChildSubagentDraft<number>>();
      const reports = new Map<string, string>();
      for (let step = 0; step < 25; step++) {
        const childThreadId = `c-${nextInt(3)}`;
        const seq = 1 + nextInt(20);
        const beforeSeq = drafts.get(childThreadId)?.lastSeq ?? -1;
        if (nextInt(2) === 0) {
          const applied = applyChildStartedDraft(drafts, reports, {
            seq,
            childThreadId,
            runId: nextInt(2) === 0 ? `r-${nextInt(2)}` : null,
            task: `task-${step}`,
            at: 1000 + step * 10,
          });
          const after = drafts.get(childThreadId)!;
          expect(after.lastSeq).toBeGreaterThanOrEqual(beforeSeq);
          if (applied) {
            expect(after.status).toBe("running");
            expect(reports.has(childThreadId)).toBe(false);
          }
        } else {
          const status = statuses[nextInt(statuses.length)]!;
          const applied = applyChildReportedDraft(drafts, reports, {
            seq,
            childThreadId,
            runId: `r-${nextInt(2)}`,
            status,
            summary: nextInt(2) === 0 ? `sum-${step}` : "",
            at: 1000 + step * 10,
          });
          const after = drafts.get(childThreadId)!;
          expect(after.lastSeq).toBeGreaterThanOrEqual(beforeSeq);
          if (applied) {
            expect(reports.get(childThreadId)).toBe(status);
            expect(isTerminalSubagentStatus(after.status)).toBe(true);
          }
        }
      }
    }
  });
});
