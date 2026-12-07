// Web's queue is the host's fold (owner decision 2026-12-07, devlog 2026-12-08-goat2-client-s4-queue-unify): over
// seeded traces, deriveThread's queue rows, starts and active run are exactly what the shared @goat2/client fold
// (checked against crates/goat2-thread-store/src/fold.rs by its oracle digests) gives. The phone checks the same
// rows against the same function (client-runtime threadProjectionQueue.unify.test.ts), so Web and phone agree.
import { describe, expect, it } from "vitest";
import type { Fold, LogLine } from "@goat2/contracts-rs";
import { createQueueReplay, queueRows } from "@goat2/client";
import { generateQueueTrace, seedRange } from "@goat2/client/testing";
import { deriveThread } from "./deriveThread.ts";
import { emptyThread } from "./store.ts";

/** The view the web store holds for a trace: its lines and the fold of the newest checkpoint it received. */
function viewOf(trace: ReturnType<typeof generateQueueTrace>) {
  const view = emptyThread("t-trace", "s1");
  view.lines = trace.lines;
  const checkpoints = trace.lines.filter((l): l is Extract<LogLine, { type: "checkpoint" }> => l.type === "checkpoint");
  view.checkpointFold = checkpoints.at(-1)?.fold ?? trace.checkpointFold;
  return view;
}

describe("deriveThread queue = shared fold", () => {
  const line = (seq: number, body: Record<string, unknown>): LogLine =>
    ({ v: 1, seq, at: new Date(Date.UTC(2026, 11, 1, 0, 0, seq)).toISOString(), ...body }) as unknown as LogLine;

  it("shows the fold's own resend request, then the host's wording at the first time, and resolves it", () => {
    const held = [
      line(1, { type: "input.accepted", inputId: "a", from: { kind: "user" }, mode: "followup", text: "task", clientRequestId: "c-a" }),
      line(2, { type: "run.started", runId: "r1", inputIds: ["a"], generation: 1, engineRef: null }),
      line(3, { type: "run.finished", runId: "r1", outcome: "unknown" }),
    ];
    const view = emptyThread("t-resend", "s1");
    view.lines = held;
    const synthetic = deriveThread(view);
    expect(synthetic.openRequests.map((r) => [r.requestId, r.kind])).toEqual([["resend:r1", "resend"]]);
    expect(synthetic.queued).toEqual([]);
    const firstAsk = synthetic.entries.find((e) => e.kind === "ask");
    expect(firstAsk).toMatchObject({ requestId: "resend:r1", at: held[2]?.at });

    view.lines = [...held, line(4, { type: "request.opened", requestId: "resend:r1", runId: "r1", itemId: null, kind: "resend", summary: "Host lost track of this message" })];
    const explicit = deriveThread(view);
    expect(explicit.entries.filter((e) => e.kind === "ask")).toEqual([expect.objectContaining({ summary: "Host lost track of this message", at: held[2]?.at })]);
    expect(explicit.openRequests).toEqual([expect.objectContaining({ requestId: "resend:r1", summary: "Host lost track of this message", at: held[2]?.at })]);

    view.lines = [...view.lines, line(5, { type: "request.resolved", requestId: "resend:r1", outcome: "resend" })];
    const resent = deriveThread(view);
    expect(resent.openRequests).toEqual([]);
    expect(resent.queued.map((q) => q.inputId)).toEqual(["a"]);
  });

  it("shows a run's resend request reopened after an earlier one was answered as a new ask", () => {
    const view = emptyThread("t-reopen", "s1");
    view.lines = [
      line(1, { type: "input.accepted", inputId: "a", from: { kind: "user" }, mode: "followup", text: "task", clientRequestId: "c-a" }),
      line(2, { type: "run.started", runId: "r1", inputIds: ["a"], generation: 1, engineRef: null }),
      line(3, { type: "run.accepted", runId: "r1", engineTurnRef: { driver: "codex", id: "t1" } }),
      line(4, { type: "input.accepted", inputId: "s1", from: { kind: "user" }, mode: "steer", text: "s1", clientRequestId: "c-s1" }),
      line(5, { type: "input.steering", inputId: "s1", runId: "r1" }),
      line(6, { type: "input.delivered", inputId: "s1", runId: "r1", as: "steer", outcome: "unknown" }),
      line(7, { type: "request.resolved", requestId: "resend:r1", outcome: "dropped" }),
      line(8, { type: "input.accepted", inputId: "s2", from: { kind: "user" }, mode: "steer", text: "s2", clientRequestId: "c-s2" }),
      line(9, { type: "input.steering", inputId: "s2", runId: "r1" }),
      line(10, { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];
    const derived = deriveThread(view);
    const asks = derived.entries.filter((e) => e.kind === "ask");
    expect(asks.map((a) => [a.key, a.answer === null])).toEqual([["ask-resend:r1", false], ["ask-resend:r1-2", true]]);
    expect(derived.openRequests.map((r) => r.requestId)).toEqual(["resend:r1"]);
    expect(derived.queued).toEqual([]);
  });

  it("shows the shared fold's queue rows, starts and active run over 5,000 seeded traces", () => {
    const problems: string[] = [];
    for (const seed of seedRange(5000)) {
      const trace = generateQueueTrace(seed, 40);
      const replay = createQueueReplay(trace);
      for (const l of trace.lines) replay.apply(l);
      const fold: Fold = replay.finish().fold;
      const rows = queueRows(fold);
      const derived = deriveThread(viewOf(trace));
      const got = JSON.stringify([derived.queued.map((q) => q.inputId), derived.starting.map((q) => q.inputId), derived.activeRunId]);
      const want = JSON.stringify([rows.queued.map((q) => q.inputId), rows.starting.map((q) => q.inputId), fold.activeRunId]);
      if (got !== want) problems.push("seed " + seed + ": " + got + " != " + want);
    }
    expect(problems.slice(0, 5)).toEqual([]);
  }, 120_000);
});
