import { describe, expect, it } from "vitest";
import type { LogLine } from "../host/wire.ts";
import { resolveManualCompactionRun } from "./useManualCompaction.ts";

const line = (seq: number, value: Record<string, unknown>): LogLine => ({
  v: 1,
  seq,
  at: "2026-12-03T00:00:00Z",
  ...value,
}) as unknown as LogLine;

describe("resolveManualCompactionRun", () => {
  it("maps request ID to the distinct input ID, then only that input's run and finish", () => {
    const lines = [
      line(1, { type: "input.accepted", inputId: "in-other", from: { type: "human" }, mode: "followup", text: "other", clientRequestId: "other" }),
      line(2, { type: "run.started", runId: "run-other", inputIds: ["in-other"], generation: 1, engineRef: null }),
      line(3, { type: "input.accepted", inputId: "in-compact", from: { type: "human" }, mode: "followup", text: "/compact", clientRequestId: "request-compact" }),
      line(4, { type: "run.started", runId: "run-compact", inputIds: ["in-compact"], generation: 1, engineRef: null }),
      line(5, { type: "run.finished", runId: "run-other", outcome: "completed" }),
    ];
    expect(resolveManualCompactionRun(lines, "request-compact")).toEqual({
      inputId: "in-compact",
      runId: "run-compact",
      finished: null,
      failure: null,
    });
    const finished = line(6, { type: "run.finished", runId: "run-compact", outcome: "completed" });
    expect(resolveManualCompactionRun([...lines, finished], "request-compact").finished).toBe(finished);
  });

  it("does not confuse the request ID with an input ID or an unrelated active run", () => {
    expect(resolveManualCompactionRun([
      line(1, { type: "run.started", runId: "run-other", inputIds: ["request-compact"], generation: 1, engineRef: null }),
    ], "request-compact")).toEqual({ inputId: null, runId: null, finished: null, failure: null });
  });

  it("keeps accepted cold starts pending and surfaces cancellation", () => {
    const accepted = line(1, { type: "input.accepted", inputId: "in-compact", from: { type: "human" }, mode: "followup", text: "/compact", clientRequestId: "request-compact" });
    expect(resolveManualCompactionRun([accepted], "request-compact")).toEqual({ inputId: "in-compact", runId: null, finished: null, failure: null });
    const cancelled = line(2, { type: "input.changed", inputId: "in-compact", cancelled: true });
    expect(resolveManualCompactionRun([accepted, cancelled], "request-compact").failure).toBe("Compaction was cancelled.");
  });
});
