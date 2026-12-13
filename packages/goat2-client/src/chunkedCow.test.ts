import { describe, expect, it } from "vitest";
import { COMMAND_OUTPUT_TAIL_UTF16, type Fold, type LogLine } from "@goat2/contracts-rs";
import { createChunkedCowMap, createStreamingDeltaDraft } from "./chunkedCow.ts";
import { apply, emptyState, emptyThread, type HostState } from "./hostStore.ts";
import { MAX_LIVE_THREAD_LINES } from "./liveLineWindow.ts";

describe("ChunkedCowMap", () => {
  it("copies only touched chunks and preserves === identity of untouched chunks", () => {
    let map = createChunkedCowMap<number>({ chunkCount: 8 });
    for (let i = 0; i < 64; i++) {
      map = map.set(`k-${i}`, i);
    }
    expect(map.size).toBe(64);
    expect(map.get("k-0")).toBe(0);
    expect(map.get("k-63")).toBe(63);

    const updated = map.set("k-7", 700);
    expect(updated).not.toBe(map);
    expect(updated.get("k-7")).toBe(700);
    expect(map.get("k-7")).toBe(7);

    const changed = updated.changedChunksSince(map);
    expect(changed).toHaveLength(1);
    const touchedIdx = changed[0]!;
    for (let c = 0; c < map.chunkCount; c++) {
      if (c === touchedIdx) {
        expect(updated.chunk(c)).not.toBe(map.chunk(c));
      } else {
        expect(updated.chunk(c)).toBe(map.chunk(c));
      }
    }
  });

  it("returns the exact same reference on no-op set and missing delete", () => {
    const map = createChunkedCowMap<string>({ chunkCount: 8 }).set("a", "1").set("b", "2");
    expect(map.set("a", "1")).toBe(map);
    expect(map.delete("missing")).toBe(map);
    expect(map.applyBatch([{ key: "a", value: "1" }, { key: "missing", value: undefined }])).toBe(map);
  });

  it("batches multi-key writes with at most one copy per touched chunk and supports delete", () => {
    const base = createChunkedCowMap<number>({ chunkCount: 4 }).applyBatch([
      { key: "a", value: 1 },
      { key: "b", value: 2 },
      { key: "c", value: 3 },
    ]);
    expect(base.size).toBe(3);

    const next = base.applyBatch([
      { key: "a", value: 10 },
      { key: "b", value: undefined },
      { key: "d", value: 4 },
    ]);
    expect(next.size).toBe(3);
    expect(next.get("a")).toBe(10);
    expect(next.has("b")).toBe(false);
    expect(next.get("c")).toBe(3);
    expect(next.get("d")).toBe(4);
    expect(base.get("a")).toBe(1);
    expect(base.get("b")).toBe(2);
    expect(next.toRecord()).toEqual({ a: 10, c: 3, d: 4 });
  });
});

function completedLine(seq: number, runId: string, itemId: string): LogLine {
  return {
    v: 1,
    seq,
    at: "2026-12-13T00:00:00Z",
    type: "item.completed",
    runId,
    engineLocator: null,
    item: {
      id: itemId,
      threadId: "t1",
      runId,
      type: "assistant_message",
      messageId: itemId,
      text: "done",
      streaming: false,
      createdAt: "2026-12-13T00:00:00Z",
      updatedAt: "2026-12-13T00:00:00Z",
    },
  } as unknown as LogLine;
}

describe("StreamingDeltaDraft (Chunked CoW streaming coalescer)", () => {
  it("coalesces many contiguous streaming deltas into one CoW snapshot and preserves untouched references", () => {
    const base: HostState = {
      ...emptyState(),
      threads: {
        t1: {
          ...emptyThread("t1", "s1"),
          caughtUp: true,
          lines: [
            { v: 1, seq: 1, at: "2026-12-13T00:00:00Z", type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null } as unknown as LogLine,
          ],
        },
        t2: emptyThread("t2", "s2"),
      },
    };
    const draft = createStreamingDeltaDraft();

    for (let i = 0; i < 40; i++) {
      const res = draft.stage(base, {
        type: "text_append",
        subId: "s1",
        threadId: "t1",
        itemId: "m1",
        offset: i * 3,
        text: "abc",
        streamKind: "assistant_text",
      });
      expect(res).toBe("streaming");
    }
    expect(draft.hasPending()).toBe(true);

    const flushed = draft.flush(base);
    expect(draft.hasPending()).toBe(false);
    expect(flushed.state).not.toBe(base);
    expect(flushed.state.cards).toBe(base.cards);
    expect(flushed.state.bots).toBe(base.bots);
    expect(flushed.state.toolOutput).toBe(base.toolOutput);
    expect(flushed.state.threads["t2"]).toBe(base.threads["t2"]);
    expect(flushed.state.threads["t1"]?.lines).toBe(base.threads["t1"]?.lines);
    expect(flushed.state.threads["t1"]?.running).toBe(base.threads["t1"]?.running);
    expect(flushed.state.threads["t1"]?.streaming["m1"]).toBe("abc".repeat(40));
    expect(flushed.state.threads["t1"]?.streamKinds["m1"]).toBe("assistant_text");
    expect(flushed.state.threads["t1"]?.firstSeen).toBeDefined();

    // Second wave preserves streamKinds reference since kind did not change.
    const kindsAfterFirst = flushed.state.threads["t1"]?.streamKinds;
    draft.stage(flushed.state, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "m1",
      offset: 120,
      text: "!",
      streamKind: "assistant_text",
    });
    const second = draft.flush(flushed.state);
    expect(second.state.threads["t1"]?.streamKinds).toBe(kindsAfterFirst);
    expect(second.state.threads["t1"]?.streaming["m1"]).toBe("abc".repeat(40) + "!");
    // Previous flushed snapshot remains strictly immutable.
    expect(flushed.state.threads["t1"]?.streaming["m1"]).toBe("abc".repeat(40));
  });

  it("routes streamKind-less toolOutput follow-ups correctly and obeys finishedRunId reuse rules", () => {
    const base: HostState = {
      ...emptyState(),
      threads: { t1: emptyThread("t1", "s1") },
    };
    const draft = createStreamingDeltaDraft();

    expect(draft.stage(base, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "cmd1",
      offset: 0,
      text: "line1\n",
      streamKind: "command_output",
    })).toBe("tool_output");

    // Follow-up delta omits streamKind while still buffered in draft.
    expect(draft.stage(base, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "cmd1",
      offset: 6,
      text: "line2\n",
    })).toBe("tool_output");

    const flushed = draft.flush(base);
    expect(flushed.state.threads).toBe(base.threads);
    expect(flushed.state.toolOutput["t1"]?.["cmd1"]).toEqual({
      kind: "command_output",
      text: "line1\nline2\n",
    });

    // If a finished tool output exists from an older run and a new run reuses the id as assistant_text,
    // finishedRunId guard must NOT route it to toolOutput.
    const withOldRun: HostState = {
      ...emptyState(),
      threads: {
        t1: {
          ...emptyThread("t1", "s1"),
          lines: [
            { v: 1, seq: 1, at: "2026-12-13T00:00:00Z", type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null } as unknown as LogLine,
            completedLine(2, "r1", "reused-id"),
            { v: 1, seq: 3, at: "2026-12-13T00:00:01Z", type: "run.started", runId: "r2", inputIds: [], generation: 1, engineRef: null } as unknown as LogLine,
          ],
        },
      },
      toolOutput: {
        t1: { "reused-id": { kind: "command_output", text: "old", finishedRunId: "r1" } },
      },
    };
    expect(draft.stage(withOldRun, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "reused-id",
      offset: 0,
      text: "hello new run",
      streamKind: "assistant_text",
    })).toBe("streaming");
    const reusedFlushed = draft.flush(withOldRun);
    expect(reusedFlushed.state.threads["t1"]?.streaming["reused-id"]).toBe("hello new run");
    expect(reusedFlushed.state.toolOutput["t1"]?.["reused-id"]?.finishedRunId).toBe("r1");
  });

  it("matches apply() parity for resync, offset-0 prefix noop, replace, and command tailing across chunks", () => {
    const base: HostState = {
      ...emptyState(),
      threads: { t1: emptyThread("t1", "s1") },
    };
    const draft = createStreamingDeltaDraft();

    // Stale subId -> noop (never resyncs)
    expect(draft.stage(base, {
      type: "text_append",
      subId: "wrong-sub",
      threadId: "t1",
      itemId: "m1",
      offset: 50,
      text: "gap",
    })).toBe("noop");

    // Offset gap -> resync
    expect(draft.stage(base, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "m1",
      offset: 10,
      text: "gap",
    })).toBe("resync");

    // Streaming replace forces offset 0 even when frame.offset > 0
    expect(draft.stage(base, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "m1",
      offset: 0,
      text: "hello world",
    })).toBe("streaming");
    expect(draft.stage(base, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "m1",
      offset: 0,
      text: "hello",
    })).toBe("noop");
    expect(draft.stage(base, {
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "m1",
      offset: 99,
      text: "replaced",
      replace: true,
    })).toBe("streaming");
    expect(draft.flush(base).state.threads["t1"]?.streaming["m1"]).toBe("replaced");

    // Command output tailing beyond COMMAND_OUTPUT_TAIL_UTF16 matches sequential apply()
    const chunkText = "x".repeat(4096) + "\u{1F680}";
    let seqState = base;
    let offset = 0;
    const count = Math.ceil((COMMAND_OUTPUT_TAIL_UTF16 * 2.5) / chunkText.length);
    for (let i = 0; i < count; i++) {
      const frame = {
        type: "text_append" as const,
        subId: "s1",
        threadId: "t1",
        itemId: "big-cmd",
        offset,
        text: chunkText,
        ...(i === 0 ? { streamKind: "command_output" as const } : {}),
      };
      seqState = apply(seqState, frame).state;
      draft.stage(base, frame);
      offset += chunkText.length;
    }
    const batchFlushed = draft.flush(base);
    expect(batchFlushed.state.toolOutput["t1"]?.["big-cmd"]).toEqual(seqState.toolOutput["t1"]?.["big-cmd"]);
  });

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
    expect(
      draft.stage(base, {
        type: "text_append",
        subId: "s1",
        threadId: "t1",
        itemId: "cmd1",
        offset: 0,
        text: "hello",
        streamKind: "command_output",
      }),
    ).toBe("tool_output");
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
