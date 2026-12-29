import { describe, expect, it } from "vitest";
import type { Fold } from "@goat2/contracts-rs";
import { applyQueueFoldLine, createQueueReplay, emptyFold, pendingQueuedInputs, queueRows } from "./queueFold.ts";
import {
  applyQueueTrackerLine,
  collectPendingQueuedInputIds,
  createQueueTracker,
  seedQueueTrackerFromFold,
  type QueueInputDraft,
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
const ids = (list: ReadonlyArray<{ readonly inputId: string }> | undefined) => (list ?? []).map((q) => q.inputId);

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
});

describe("queue tracker drafts", () => {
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
