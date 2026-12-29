import { describe, expect, it } from "vitest";
import type { Fold, LogLine } from "@goat2/contracts-rs";
import { createChunkedCowMap, createStreamingDeltaDraft } from "./chunkedCow.ts";
import { apply, emptyState, emptyThread, type HostState } from "./hostStore.ts";
import { MAX_LIVE_THREAD_LINES } from "./liveLineWindow.ts";

const append = (itemId: string, offset: number, text: string) =>
  ({ type: "text_append", subId: "s1", threadId: "t1", itemId, offset, text }) as const;

function completedLine(seq: number, runId: string, itemId: string): LogLine {
  const at = "2026-12-13T00:00:00Z";
  return {
    v: 1, seq, at, type: "item.completed", runId, engineLocator: null,
    item: {
      id: itemId, threadId: "t1", runId, type: "assistant_message", messageId: itemId,
      text: "done", streaming: false, createdAt: at, updatedAt: at,
    },
  } as unknown as LogLine;
}

describe("StreamingDeltaDraft (Chunked CoW streaming coalescer)", () => {
  it("handles __proto__ keys safely in ChunkedCowMap without prototype corruption and skips missing threads on toolOutput flush", () => {
    const valA = { id: "a" };
    const valB = { id: "b" };
    const initial: Record<string, { id: string }> = Object.create(null);
    initial["__proto__"] = valA;
    const m0 = createChunkedCowMap<{ id: string }>({ initial });
    expect(m0.has("__proto__")).toBe(true);
    expect(m0.get("__proto__")).toBe(valA);
    expect(m0.size).toBe(1);

    const m1 = m0.applyBatch([{ key: "__proto__", value: valB }, { key: "normal", value: valA }]);
    expect(m1.has("__proto__")).toBe(true);
    expect(m1.get("__proto__")).toBe(valB);
    expect(m1.size).toBe(2);
    const rec = m1.toRecord();
    expect(Object.prototype.hasOwnProperty.call(rec, "__proto__")).toBe(true);
    expect(rec["__proto__"]).toBe(valB);
    expect(m1.delete("__proto__").has("__proto__")).toBe(false);

    // Missing thread during flush must not materialize orphan toolOutput entries.
    const base: HostState = {
      ...emptyState(),
      threads: {
        t1: emptyThread("t1", "s1"),
        t2: emptyThread("t2", "s2"),
      },
    };
    const draft = createStreamingDeltaDraft();
    expect(draft.stage(base, { ...append("cmd1", 0, "hello"), streamKind: "command_output" })).toBe("tool_output");
    const withoutT1: HostState = { ...base, threads: { t2: base.threads["t2"]! } };
    const flushed = draft.flush(withoutT1);
    expect(flushed.state).toBe(withoutT1);
    expect(flushed.state.toolOutput["t1"]).toBeUndefined();
  });
});

describe("hostStore thread_event_batch single-pass CoW parity", () => {
  it("matches sequential thread_event apply() across checkpoints, items, run finishes, out-of-order seqs, and live trimming", () => {
    const fold: Fold = {
      activeRunId: null,
      activeRunInputIds: [],
      activeRunReachedEngine: false,
      heldInputs: [],
      runningChildIds: [],
      lastRunOutcome: "completed",
      counters: { inputs: 1, runs: 1, items: 1 },
      queuedInputs: [],
      openRequests: [],
    };
    const base: HostState = {
      ...emptyState(),
      threads: {
        t1: {
          ...emptyThread("t1", "s1"),
          streaming: { m1: "partial", m2: "stale" },
          streamKinds: { m1: "assistant_text", m2: "assistant_text" },
          running: {
            cmd1: { id: "cmd1", threadId: "t1", runId: "r1", type: "command_execution", input: "ls", status: "running", createdAt: "2026-12-13T00:00:00Z", updatedAt: "2026-12-13T00:00:00Z" } as never,
          },
        },
        t2: emptyThread("t2", "s2"),
      },
      toolOutput: {
        t1: {
          cmd1: { kind: "command_output", text: "raw output" },
          cmd2: { kind: "command_output", text: "omitted output" },
        },
      },
    };

    const batchLines: LogLine[] = [
      { v: 1, seq: 10, at: "2026-12-13T00:00:00Z", type: "checkpoint", card: { id: "t1" }, fold } as unknown as LogLine,
      { v: 1, seq: 11, at: "2026-12-13T00:00:01Z", type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null } as unknown as LogLine,
      { v: 1, seq: 13, at: "2026-12-13T00:00:03Z", type: "item.completed", runId: "r1", engineLocator: null, item: { id: "cmd1", threadId: "t1", runId: "r1", type: "command_execution", input: "ls", output: "persisted", status: "completed", createdAt: "2026-12-13T00:00:03Z", updatedAt: "2026-12-13T00:00:03Z" } } as unknown as LogLine,
      // Out-of-order seq 12 arriving after 13
      completedLine(12, "r1", "m1"),
      { v: 1, seq: 14, at: "2026-12-13T00:00:04Z", type: "run.finished", runId: "r1", outcome: "completed" } as unknown as LogLine,
      { v: 1, seq: 15, at: "2026-12-13T00:00:05Z", type: "run.started", runId: "r2", inputIds: [], generation: 2, engineRef: null } as unknown as LogLine,
      // Late run.finished for older r1 must not wipe r2
      { v: 1, seq: 16, at: "2026-12-13T00:00:06Z", type: "run.finished", runId: "r1", outcome: "completed" } as unknown as LogLine,
    ];

    let seqState = base;
    for (const line of batchLines) {
      seqState = apply(seqState, { type: "thread_event", subId: "s1", threadId: "t1", line }).state;
    }
    const batched = apply(base, { type: "thread_event_batch", subId: "s1", threadId: "t1", lines: batchLines }).state;
    expect(batched).toEqual(seqState);
    expect(batched.threads["t2"]).toBe(base.threads["t2"]);

    // Verify trimLiveLines boundary parity when batch crosses MAX_LIVE_THREAD_LINES
    const overflowLines: LogLine[] = [];
    for (let i = 1; i <= MAX_LIVE_THREAD_LINES + 10; i++) {
      if (i === 500 || i === 1000) {
        overflowLines.push({ v: 1, seq: i, at: "2026-12-13T00:00:00Z", type: "checkpoint", card: { id: "t1" }, fold } as unknown as LogLine);
      } else {
        overflowLines.push(completedLine(i, "r1", `item-${i}`));
      }
    }
    const overflowBase: HostState = { ...emptyState(), threads: { t1: emptyThread("t1", "s1") } };
    let seqOverflow = overflowBase;
    for (const line of overflowLines) {
      seqOverflow = apply(seqOverflow, { type: "thread_event", subId: "s1", threadId: "t1", line }).state;
    }
    const batchOverflow = apply(overflowBase, { type: "thread_event_batch", subId: "s1", threadId: "t1", lines: overflowLines }).state;
    expect(batchOverflow).toEqual(seqOverflow);
    expect(batchOverflow.threads["t1"]?.hasOlder).toBe(true);
  });
});
