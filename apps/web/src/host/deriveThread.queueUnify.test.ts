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
