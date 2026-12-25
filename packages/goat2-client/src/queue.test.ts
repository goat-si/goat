import { describe, expect, it } from "vitest";
import type { Fold, LogLine } from "@goat2/contracts-rs";
import { applyQueueFoldLine, createQueueReplay, emptyFold, pendingQueuedInputs, queueRows } from "./queueFold.ts";
import {
  applyQueueTrackerLine,
  collectPendingQueuedInputIds,
  createQueueTracker,
  seedQueueTrackerFromFold,
  type QueueInputDraft,
  type QueueTracker,
} from "./queueTracker.ts";
import { ORACLE_STEPS, oracleFixedTraces, oracleLines, traceDigest, type OracleDigests } from "./testing/foldOracle.ts";
import oracle from "./testing/foldOracleDigests.json" with { type: "json" };
import { generateQueueTrace, seedRange } from "./testing/queueTraces.ts";

interface Draft extends QueueInputDraft<string> {
  readonly inputId: string;
}
const factory = {
  fromQueuedInput: (q: { readonly inputId: string; readonly text: string; readonly source: { readonly kind: string } }): Draft => ({
    inputId: q.inputId, text: q.text, isChildWake: false, cancelled: false, held: false, runId: null, readAt: null,
  }),
  fromAcceptedLine: (line: { readonly inputId: string; readonly text: string; readonly from: { readonly kind: string } }): Draft => ({
    inputId: line.inputId, text: line.text, isChildWake: false, cancelled: false, held: false, runId: null, readAt: null,
  }),
};
const parseTime = (value: string): string | null => (Number.isNaN(Date.parse(value)) ? null : new Date(value).toISOString());

let seq = 0;
const line = (body: Record<string, unknown>): LogLine =>
  ({ v: 1, seq: ++seq, at: new Date(Date.UTC(2026, 11, 1, 0, 0, seq)).toISOString(), ...body }) as unknown as LogLine;
const accepted = (inputId: string, extra: Record<string, unknown> = {}) =>
  line({ type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: inputId, clientRequestId: "req-" + inputId, ...extra });
const started = (runId: string, inputIds: string[]) => line({ type: "run.started", runId, inputIds, generation: 1, engineRef: null });
const finished = (runId: string, outcome: string) => line({ type: "run.finished", runId, outcome });
const delivered = (inputId: string, runId: string, as: string, outcome: string) =>
  line({ type: "input.delivered", inputId, runId, as, outcome });
const answer = (runId: string) => line({ type: "item.completed", runId, item: { id: "m-" + runId, type: "assistant_message", text: "ok" } });

const fold = (lines: readonly LogLine[]): Fold => lines.reduce(applyQueueFoldLine, emptyFold());
const ids = (list: ReadonlyArray<{ readonly inputId: string }> | undefined) => (list ?? []).map((q) => q.inputId);

/** Replays lines like the phone's projection does through the tracker. */
function replay(lines: readonly LogLine[]): { tracker: QueueTracker; inputs: Map<string, Draft>; pending: string[] } {
  const tracker = createQueueTracker();
  const inputs = new Map<string, Draft>();
  for (const l of lines) applyQueueTrackerLine(tracker, l, inputs, l.at, factory, parseTime);
  return { tracker, inputs, pending: collectPendingQueuedInputIds(tracker, inputs, new Set()) };
}

describe("queue fold against fold.rs", () => {
  it("matches the host's fold.rs after every line of 5,000 seeded traces (committed oracle digests)", () => {
    const committed = oracle as OracleDigests;
    expect(committed.steps).toBe(ORACLE_STEPS);
    expect(committed.digests.length).toBe(5000);
    const mismatched: number[] = [];
    committed.digests.forEach((expected, index) => {
      const seed = index + 1;
      const folds: Fold[] = [];
      let f = emptyFold();
      for (const l of oracleLines(seed)) folds.push((f = applyQueueFoldLine(f, l)));
      if (traceDigest(folds) !== expected) mismatched.push(seed);
    });
    // On a mismatch: packages/goat2-client/oracle/run.sh rebuilds the oracle; the first seeds named here reproduce it.
    expect(mismatched.slice(0, 10)).toEqual([]);
  }, 60_000);

  it("matches fold.rs on line times it accepts or rejects and on the resend summary clamp (fixed oracle traces)", () => {
    const committed = oracle as OracleDigests;
    const traces = oracleFixedTraces();
    expect(committed.fixedDigests.length).toBe(traces.length);
    const got = traces.map((lines) => {
      const folds: Fold[] = [];
      let f = emptyFold();
      for (const l of lines) folds.push((f = applyQueueFoldLine(f, l)));
      return traceDigest(folds);
    });
    expect(got).toEqual(committed.fixedDigests);
  });

  it("keeps a run's inputs queued when it finished completed without reaching the engine, or holds them behind resend", () => {
    const kept = fold([accepted("a"), started("r1", ["a"]), finished("r1", "completed")]);
    expect(ids(kept.queuedInputs)).toEqual(["a"]);
    expect(kept.heldInputs).toEqual([]);
    expect(kept.lastRunOutcome).toBe("completed");
    const held = fold([
      accepted("a"), started("r1", ["a"]),
      line({ type: "request.opened", requestId: "resend:r1", runId: "r1", itemId: null, kind: "resend", summary: "s" }),
      finished("r1", "completed"),
    ]);
    expect(held.queuedInputs).toEqual([]);
    expect(held.heldInputs.map((h) => [h.requestId, ids(h.inputs)])).toEqual([["resend:r1", ["a"]]]);
    const reached = fold([accepted("a"), started("r1", ["a"]), answer("r1"), finished("r1", "completed")]);
    expect(reached.queuedInputs).toEqual([]);
  });

  it("names the newest turn that finished, not one still running or an older one ending late", () => {
    const first = [accepted("a"), started("r1", ["a"])];
    expect(fold(first)).not.toHaveProperty("lastSettledTurnId");
    const next = [...first, finished("r1", "completed"), accepted("b"), started("r2", ["b"])];
    expect(fold(next).lastSettledTurnId).toBe("r1");
    expect(fold([...next, finished("r2", "failed")]).lastSettledTurnId).toBe("r2");
    expect(fold([...next, finished("r2", "failed"), finished("r1", "completed")]).lastSettledTurnId).toBe("r2");
  });

  it("settles a pending steer on refused or unknown only when the delivery is a steer", () => {
    const base = [accepted("a"), started("r1", []), accepted("s", { mode: "steer" }), line({ type: "input.steering", inputId: "s", runId: "r1" })];
    expect(ids(fold([...base, delivered("s", "r1", "turn", "refused")]).pendingSteers)).toEqual(["s"]);
    expect(fold([...base, delivered("s", "r1", "steer", "refused")]).pendingSteers).toBeUndefined();
    const unknownTurn = fold([...base, delivered("s", "r1", "turn", "unknown")]);
    expect(ids(unknownTurn.pendingSteers)).toEqual(["s"]);
    expect(unknownTurn.heldInputs).toEqual([]);
    const unknownSteer = fold([...base, delivered("s", "r1", "steer", "unknown")]);
    expect(unknownSteer.pendingSteers).toBeUndefined();
    expect(unknownSteer.heldInputs.map((h) => ids(h.inputs))).toEqual([["s"]]);
    const unknownLine = delivered("s", "r1", "steer", "unknown");
    const opened = fold([...base, unknownLine]).openRequests;
    expect(opened.map((r) => [r.requestId, r.runId, r.kind, r.openedAt])).toEqual([["resend:r1", "r1", "resend", unknownLine.at]]);
  });

  it("holds an accepted steer the engine never confirmed when its delivery turns unknown", () => {
    const f = fold([
      started("r1", []), accepted("s", { mode: "steer" }), line({ type: "input.steering", inputId: "s", runId: "r1" }),
      delivered("s", "r1", "steer", "accepted"), delivered("s", "r1", "steer", "unknown"),
    ]);
    expect(f.steeredInputs).toBeUndefined();
    expect(f.heldInputs.map((h) => ids(h.inputs))).toEqual([["s"]]);
  });

  it("only takes a cancelled input out of the queue: the active run still carries it", () => {
    const f = fold([accepted("a"), started("r1", ["a"]), line({ type: "input.changed", inputId: "a", cancelled: true })]);
    expect(f.queuedInputs).toEqual([]);
    expect(f.activeRunInputIds).toEqual(["a"]);
  });

  it("moves only an entry it finds: a steer or delivery for an input in no list changes nothing", () => {
    const before = fold([accepted("a"), started("r1", [])]);
    const after = [
      line({ type: "input.steering", inputId: "ghost", runId: "r1" }),
      delivered("ghost", "r1", "steer", "accepted"),
      delivered("ghost", "r1", "steer", "declined"),
    ].reduce(applyQueueFoldLine, before);
    expect(ids(after.queuedInputs)).toEqual(["a"]);
    expect(after.pendingSteers).toBeUndefined();
    expect(after.steeredInputs).toBeUndefined();
  });

  it("opens the resend request itself for an unknown run with nothing to hold", () => {
    const f = fold([started("r1", []), finished("r1", "unknown")]);
    expect(f.openRequests.map((r) => [r.requestId, r.runId, r.kind])).toEqual([["resend:r1", "r1", "resend"]]);
    expect(f.heldInputs).toEqual([{ requestId: "resend:r1", runId: "r1", inputs: [] }]);
  });

  it("keeps a reopened request in place with its first openedAt unless it resumes a message after a restart", () => {
    const open = (extra: Record<string, unknown>) =>
      line({ type: "request.opened", requestId: "q1", runId: null, itemId: null, kind: "approval", summary: "first", ...extra });
    const first = fold([open({}), line({ type: "request.opened", requestId: "q2", runId: null, itemId: null, kind: "approval", summary: "x" })]);
    const openedAt = first.openRequests[0]?.openedAt;
    const ignored = applyQueueFoldLine(first, open({ summary: "second" }));
    expect(ignored.openRequests.map((r) => [r.requestId, r.summary])).toEqual([["q1", "first"], ["q2", "x"]]);
    const resumed = applyQueueFoldLine(first, open({ summary: "resumed", responseMode: "message", resumedAfterRestart: true }));
    expect(resumed.openRequests.map((r) => [r.requestId, r.summary, r.openedAt])).toEqual([["q1", "resumed", openedAt], ["q2", "x", first.openRequests[1]?.openedAt]]);
  });

  it("counts inputs, runs and items and leaves a malformed run start time unknown", () => {
    const f = fold([accepted("a"), accepted("a"), started("r1", ["a"]), answer("r1")]);
    expect(f.counters).toEqual({ inputs: 2, runs: 1, items: 1 });
    expect(f.activeRunStartedAt).toBeDefined();
    const bad = applyQueueFoldLine(emptyFold(), { ...started("r2", []), at: "yesterday" } as LogLine);
    expect(bad.activeRunId).toBe("r2");
    expect(bad.activeRunStartedAt).toBeUndefined();
  });

  it("restores a checkpoint line's fold (the client replays from it; the store ignores its own checkpoints)", () => {
    const snapshot = fold([accepted("x"), started("r9", ["x"])]);
    const f = fold([accepted("a"), line({ type: "checkpoint", fold: snapshot })]);
    expect(f).toBe(snapshot);
  });
});

describe("queue rows and replay", () => {
  it("keeps admitted starts in the host's pending queue but draws them as the next run's start, never as queue rows", () => {
    const f = fold([accepted("a"), started("r1", ["a"]), accepted("b"), accepted("c", { startsRun: true })]);
    expect(ids(pendingQueuedInputs(f))).toEqual(["b", "c"]);
    expect(ids(queueRows(f).queued)).toEqual(["b"]);
    expect(ids(queueRows(f).starting)).toEqual(["c"]);
  });

  it("seeds a caught-up fold at its seq and folds only the later lines", () => {
    const lines = [accepted("a"), accepted("b"), started("r1", ["a"]), delivered("a", "r1", "turn", "accepted")];
    const snapshot = fold(lines.slice(0, 2));
    const r = createQueueReplay({ checkpointFold: snapshot, checkpointFoldSeq: lines[1]?.seq ?? 0, lines: lines.slice(2) });
    const steps = lines.slice(2).map((l) => r.apply(l));
    expect(steps[0]?.seeded).toBe(snapshot);
    expect(steps[1]?.seeded).toBeNull();
    expect(ids(r.finish().fold.queuedInputs)).toEqual(["b"]);
  });
});

describe("queue tracker drafts", () => {
  it("writes each move of an input into its draft: carried, delivered, back in the queue, held, dropped", () => {
    const { inputs, pending } = replay([
      accepted("a"), accepted("b"), accepted("c"),
      started("r1", ["a"]),
      delivered("a", "r1", "turn", "accepted"),
      delivered("b", "r1", "turn", "unknown"),
      delivered("c", "r1", "turn", "refused"),
    ]);
    expect(pending).toEqual([]);
    expect(inputs.get("a")).toMatchObject({ runId: "r1", deliveredAs: "turn", held: false, cancelled: false });
    expect(inputs.get("b")).toMatchObject({ runId: null, readAt: null, held: true, cancelled: false });
    expect(inputs.get("c")).toMatchObject({ cancelled: true, held: false });
  });

  it("returns a held input on resend and cancels it on drop", () => {
    const base = [accepted("a"), accepted("b"), started("r1", []), delivered("b", "r1", "turn", "unknown")];
    const resent = replay([...base, line({ type: "request.resolved", requestId: "resend:r1", outcome: "resend" })]);
    expect(resent.pending).toEqual(["b", "a"]);
    expect(resent.inputs.get("b")).toMatchObject({ held: false, cancelled: false, runId: null });
    const dropped = replay([...base, line({ type: "request.resolved", requestId: "resend:r1", outcome: "dropped" })]);
    expect(dropped.pending).toEqual(["a"]);
    expect(dropped.inputs.get("b")).toMatchObject({ held: false, cancelled: true });
  });

  it("puts a run's inputs back in the queue when it finished before reaching the engine", () => {
    const { pending, inputs } = replay([accepted("a"), started("r1", ["a"]), finished("r1", "completed")]);
    expect(pending).toEqual(["a"]);
    expect(inputs.get("a")).toMatchObject({ runId: null, readAt: null, held: false });
    expect(inputs.get("a")?.deliveredAs).toBeUndefined();
  });

  it("keeps a read steer and a finished run's inputs as delivered history", () => {
    const { inputs, pending } = replay([
      accepted("a"), started("r1", ["a"]), answer("r1"),
      accepted("s", { mode: "steer" }), line({ type: "input.steering", inputId: "s", runId: "r1" }),
      delivered("s", "r1", "steer", "accepted"), line({ type: "input.steer_read", inputId: "s", runId: "r1" }),
      finished("r1", "completed"),
    ]);
    expect(pending).toEqual([]);
    expect(inputs.get("a")).toMatchObject({ runId: "r1", deliveredAs: "turn", cancelled: false });
    expect(inputs.get("s")).toMatchObject({ runId: "r1", deliveredAs: "steer", cancelled: false, held: false });
  });

  it("leaves a repeated input.accepted's draft alone and edits the text of a queued input", () => {
    const { inputs } = replay([
      accepted("a"), started("r1", []), delivered("a", "r1", "turn", "unknown"),
      accepted("a", { text: "again" }),
      accepted("b"), line({ type: "input.changed", inputId: "b", text: "edited" }),
    ]);
    expect(inputs.get("a")).toMatchObject({ held: true, text: "a" });
    expect(inputs.get("b")?.text).toBe("edited");
  });

  it("never lets a draft disagree with the fold over 5,000 seeded traces", () => {
    const problems: string[] = [];
    for (const seed of seedRange(5000)) {
      const trace = generateQueueTrace(seed, 40);
      const tracker = createQueueTracker();
      const inputs = new Map<string, Draft>();
      const r = createQueueReplay(trace);
      for (const l of trace.lines) {
        const step = r.apply(l);
        if (step.seeded !== null) seedQueueTrackerFromFold(tracker, step.seeded, inputs, l.at, 0, factory, parseTime);
        applyQueueTrackerLine(tracker, l, inputs, l.at, factory, parseTime);
        const f = tracker.fold;
        const where = "seed " + seed + " seq " + l.seq;
        if (f !== step.after && JSON.stringify(f) !== JSON.stringify(step.after)) problems.push(where + ": tracker fold");
        for (const q of pendingQueuedInputs(f)) {
          const d = inputs.get(q.inputId);
          if (d === undefined || d.held || d.cancelled || d.runId !== null) problems.push(where + ": waiting " + q.inputId);
        }
        for (const h of f.heldInputs) for (const q of h.inputs) if (inputs.get(q.inputId)?.held !== true) problems.push(where + ": held " + q.inputId);
        const steeringOrHeld = new Set([...ids(f.pendingSteers), ...ids(f.steeredInputs), ...f.heldInputs.flatMap((h) => ids(h.inputs))]);
        if (f.activeRunId !== null) for (const id of f.activeRunInputIds) {
          if (steeringOrHeld.has(id)) continue;
          const d = inputs.get(id);
          if (d !== undefined && (d.runId !== f.activeRunId || d.held || d.cancelled)) problems.push(where + ": carried " + id);
        }
        if (JSON.stringify(collectPendingQueuedInputIds(tracker, inputs, new Set())) !== JSON.stringify(ids(queueRows(f).queued))) problems.push(where + ": rows");
      }
    }
    expect(problems.slice(0, 10)).toEqual([]);
  }, 60_000);
});
