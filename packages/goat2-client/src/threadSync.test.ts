import { COMMAND_OUTPUT_TAIL_UTF16, type FoldedTurnDigest, type LogLine, type TurnItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  FINISHED_OUTPUTS_KEPT,
  FOLDED_TURN_PAGE_LINES,
  advanceReplayGap,
  appendStream,
  applyTextAppendUpdate,
  completedInNewestRun,
  finishToolOutputMap,
  foldedTurnReadPage,
  foldedTurnsFrom,
  hasCompletedItem,
  isToolOutputKind,
  keepTail,
  mergeLines,
  mergeReplayGap,
  newestRunId,
  nextFoldedTurnBefore,
  outputPersisted,
  reopenedNative,
  threadCursorEquals,
  type ToolOutput,
} from "./threadSync.ts";
import { threadKey } from "./threadIdentity.ts";
import { apply, emptyState, emptyThread } from "./hostStore.ts";

const runStarted = (seq: number, runId: string): LogLine =>
  ({ v: 1, seq, at: "2026-12-08T00:00:00Z", type: "run.started", runId, inputIds: [] }) as unknown as LogLine;

const itemCompleted = (seq: number, runId: string, item: TurnItem, blob?: unknown): LogLine =>
  ({
    v: 1,
    seq,
    at: "2026-12-08T00:00:01Z",
    type: "item.completed",
    runId,
    item,
    ...(blob !== undefined ? { blob } : {}),
  }) as unknown as LogLine;

const nativeSubagent = (id: string, runId: string, status: "running" | "completed", updatedAt: string): TurnItem =>
  ({
    type: "subagent",
    id,
    runId,
    origin: "provider_native",
    driver: "codex",
    subagentId: "sub-1",
    status,
    updatedAt,
  }) as unknown as TurnItem;

describe("appendStream & keepTail", () => {
  it("handles replace, offset-zero replay guards, overlaps, gaps, and mismatch resyncs", () => {
    expect(appendStream(null, { offset: 0, text: "hello" })).toEqual({ base: 0, text: "hello" });
    expect(appendStream({ base: 0, text: "hello" }, { offset: 0, text: "hel" })).toBe("same");
    expect(appendStream({ base: 0, text: "hello" }, { offset: 0, text: "hello world" })).toEqual({
      base: 0,
      text: "hello world",
    });
    // Offset-0 replay against a tailed buffer (base > 0).
    expect(appendStream({ base: 5, text: "world" }, { offset: 0, text: "abc" })).toBe("same");
    expect(appendStream({ base: 5, text: "world" }, { offset: 0, text: "12345wor" })).toBe("same");
    expect(appendStream({ base: 5, text: "world" }, { offset: 0, text: "12345X" })).toEqual({
      base: 0,
      text: "12345X",
    });
    // Explicit replace always resets base & text.
    expect(appendStream({ base: 0, text: "abcdef" }, { offset: 4, text: "xy", replace: true })).toEqual({
      base: 4,
      text: "xy",
    });
    // Gap -> resync; wholly before base -> same; matching overlap -> appends new suffix; mismatch -> resync.
    expect(appendStream({ base: 0, text: "ab" }, { offset: 3, text: "d" })).toBe("resync");
    expect(appendStream({ base: 10, text: "klm" }, { offset: 4, text: "efghij" })).toBe("same");
    expect(appendStream({ base: 10, text: "klm" }, { offset: 9, text: "?klmno" })).toEqual({
      base: 10,
      text: "klmno",
    });
    expect(appendStream({ base: 10, text: "klm" }, { offset: 11, text: "Xm" })).toBe("resync");
    expect(appendStream({ base: 10, text: "klm" }, { offset: 11, text: "lm" })).toBe("same");
  });

  it("trims tails without splitting UTF-16 surrogate pairs and preserves reference when within max", () => {
    const short = { base: 0, text: "abc" };
    expect(keepTail(short, 3)).toBe(short);

    // "a" (1) + "😀" (2 UTF-16 units: high 0xD83D, low 0xDE00) + "bc" (2) => length 5.
    // Cutting to max 3 lands at index 2 (low surrogate) -> advances cut to 3 ("bc", base 3).
    const trimmed = keepTail({ base: 0, text: "a😀bc" }, 3);
    expect(trimmed).toEqual({ base: 3, text: "bc" });
  });
});

describe("log-line & native-reopen helpers", () => {
  it("merges lines by seq, finds newest run, checks completions, and detects reopened native subagents", () => {
    const l1 = runStarted(1, "r1");
    const l2 = itemCompleted(2, "r1", { type: "assistant_message", id: "i1", text: "hi" } as unknown as TurnItem);
    const l3 = runStarted(3, "r2");
    const l2Override = itemCompleted(2, "r1", { type: "assistant_message", id: "i1", text: "v2" } as unknown as TurnItem);

    const merged = mergeLines([l3, l1], [l2Override, l2]);
    expect(merged.map((l) => l.seq)).toEqual([1, 2, 3]);
    expect((merged[1] as { item: { text: string } }).item.text).toBe("hi");

    expect(newestRunId([l1, l2, l3])).toBe("r2");
    expect(newestRunId([l2])).toBeNull();

    expect(completedInNewestRun([l1, l2], "i1")).toBe(true);
    expect(completedInNewestRun([l1, l2, l3], "i1")).toBe(false);
    expect(completedInNewestRun([l2], "i1")).toBe(true);

    // hasCompletedItem stops reverse scan at matching run.started (older completion before run.started is ignored).
    const preStartCompletion = itemCompleted(1, "r2", { type: "command_execution", id: "cmd1" } as unknown as TurnItem);
    const startR2 = runStarted(2, "r2");
    expect(hasCompletedItem([preStartCompletion, startR2], "cmd1", "r2")).toBe(false);
    expect(hasCompletedItem([preStartCompletion, startR2], "cmd1", null)).toBe(true);

    const completedSub = nativeSubagent("s1", "r1", "completed", "2026-12-08T00:00:01Z");
    const linesWithSub = [runStarted(1, "r1"), itemCompleted(2, "r1", completedSub)];
    expect(reopenedNative(nativeSubagent("s1", "r1", "running", "2026-12-08T00:00:02Z"), linesWithSub)).toBe(true);
    expect(reopenedNative(nativeSubagent("s1", "r1", "running", "2026-12-08T00:00:01Z"), linesWithSub)).toBe(false);
    expect(reopenedNative(nativeSubagent("s1", "r1", "completed", "2026-12-08T00:00:05Z"), linesWithSub)).toBe(false);

    expect(outputPersisted({ item: { type: "command_execution", id: "c1", output: "" } as unknown as TurnItem })).toBe(true);
    expect(outputPersisted({ item: { type: "command_execution", id: "c1" } as unknown as TurnItem, blob: { id: "b1" } })).toBe(true);
    expect(outputPersisted({ item: { type: "command_execution", id: "c1" } as unknown as TurnItem })).toBe(false);
    expect(isToolOutputKind("command_output")).toBe(true);
    expect(isToolOutputKind("file_change_output")).toBe(true);
    expect(isToolOutputKind("assistant_text")).toBe(false);
    expect(threadCursorEquals({ epoch: "e1", seq: 2 }, { epoch: "e1", seq: 2 })).toBe(true);
    expect(threadCursorEquals({ epoch: "e1", seq: 2 }, { epoch: "e1", seq: 3 })).toBe(false);
    expect(threadCursorEquals(null, null)).toBe(true);
    expect(threadCursorEquals(null, { epoch: "e1", seq: 1 })).toBe(false);
  });
});

describe("finishToolOutputMap & applyTextAppendUpdate", () => {
  it("preserves reference identity on no-ops and prunes finished outputs past 64 FIFO", () => {
    const liveA: ToolOutput = { kind: "command_output", text: "a" };
    const doneB: ToolOutput = { kind: "command_output", text: "b", finishedRunId: "r0" };
    const initial: Record<string, ToolOutput> = { a: liveA, b: doneB };

    expect(finishToolOutputMap(initial, "r1", "missing")).toBe(initial);
    expect(finishToolOutputMap(initial, "r1", "b")).toBe(initial);

    const single = finishToolOutputMap(initial, "r1", "a");
    expect(single).not.toBe(initial);
    expect(single.a).toEqual({ kind: "command_output", text: "a", finishedRunId: "r1" });
    expect(single.b).toBe(doneB);
    expect(finishToolOutputMap(single, "r2")).toBe(single);

    // Over FINISHED_OUTPUTS_KEPT finished outputs -> oldest finished entries pruned, unfinished entry kept.
    const bulk: Record<string, ToolOutput> = {};
    for (let i = 0; i < FINISHED_OUTPUTS_KEPT + 3; i++) {
      bulk[`k${i}`] = { kind: "command_output", text: String(i) };
    }
    const allFinished = finishToolOutputMap(bulk, "r1");
    expect(Object.keys(allFinished)).toHaveLength(FINISHED_OUTPUTS_KEPT);
    expect(allFinished.k0).toBeUndefined();
    expect(allFinished.k2).toBeUndefined();
    expect(allFinished.k3?.finishedRunId).toBe("r1");
    expect(allFinished[`k${FINISHED_OUTPUTS_KEPT + 2}`]?.finishedRunId).toBe("r1");
  });

  it("handles tool-output tailing, kind locking, rev increments, finished-id reuse, and streaming streamKind stability", () => {
    const baseLines = [runStarted(1, "r1")];

    // Existing tool kind wins over later streamKind, and rev increments on replace/offset-0 rewrite.
    const firstOut = applyTextAppendUpdate(
      { lines: baseLines, streaming: {}, streamKinds: {}, toolOutput: undefined },
      { itemId: "cmd", offset: 0, text: "abc", streamKind: "command_output" },
    );
    expect(firstOut).toEqual({
      kind: "tool_output",
      itemId: "cmd",
      value: { kind: "command_output", text: "abc" },
    });

    const existingOut: Record<string, ToolOutput> = {
      cmd: { kind: "command_output", text: "abc" },
    };
    const rewritten = applyTextAppendUpdate(
      { lines: baseLines, streaming: {}, streamKinds: {}, toolOutput: existingOut },
      { itemId: "cmd", offset: 0, text: "xyz", streamKind: "file_change_output" },
    );
    expect(rewritten).toEqual({
      kind: "tool_output",
      itemId: "cmd",
      value: { kind: "command_output", text: "xyz", rev: 1 },
    });

    // Command output tails at COMMAND_OUTPUT_TAIL_UTF16; file_change_output is not tailed.
    const big = "x".repeat(COMMAND_OUTPUT_TAIL_UTF16 + 10);
    const tailedCmd = applyTextAppendUpdate(
      { lines: baseLines, streaming: {}, streamKinds: {}, toolOutput: undefined },
      { itemId: "big-cmd", offset: 0, text: big, streamKind: "command_output" },
    );
    expect(tailedCmd.kind).toBe("tool_output");
    if (tailedCmd.kind === "tool_output") {
      expect(tailedCmd.value.text.length).toBe(COMMAND_OUTPUT_TAIL_UTF16);
      expect(tailedCmd.value.base).toBe(10);
    }
    const bigDiff = applyTextAppendUpdate(
      { lines: baseLines, streaming: {}, streamKinds: {}, toolOutput: undefined },
      { itemId: "big-diff", offset: 0, text: big, streamKind: "file_change_output" },
    );
    expect(bigDiff.kind).toBe("tool_output");
    if (bigDiff.kind === "tool_output") {
      expect(bigDiff.value.text.length).toBe(COMMAND_OUTPUT_TAIL_UTF16 + 10);
      expect(bigDiff.value.base).toBeUndefined();
    }

    // Finished output blocks writes in the same run, but allows a reused id in a newer run.
    const finishedMap: Record<string, ToolOutput> = {
      cmd: { kind: "command_output", text: "old", finishedRunId: "r1" },
    };
    expect(
      applyTextAppendUpdate(
        { lines: baseLines, streaming: {}, streamKinds: {}, toolOutput: finishedMap },
        { itemId: "cmd", offset: 0, text: "late", streamKind: "command_output" },
      ),
    ).toEqual({ kind: "noop" });
    expect(
      applyTextAppendUpdate(
        { lines: [...baseLines, runStarted(2, "r2")], streaming: {}, streamKinds: {}, toolOutput: finishedMap },
        { itemId: "cmd", offset: 0, text: "new-run", streamKind: "command_output" },
      ),
    ).toEqual({
      kind: "tool_output",
      itemId: "cmd",
      value: { kind: "command_output", text: "new-run" },
    });

    // Streaming text: first delta fixes kind; subsequent delta reports streamKindChanged=false and isFirstDelta=false.
    const s1 = applyTextAppendUpdate(
      { lines: baseLines, streaming: {}, streamKinds: {}, toolOutput: undefined },
      { itemId: "msg", offset: 0, text: "hi", streamKind: "reasoning_text" },
    );
    expect(s1).toEqual({
      kind: "streaming",
      itemId: "msg",
      text: "hi",
      streamKind: "reasoning_text",
      streamKindChanged: true,
      isFirstDelta: true,
    });
    const s2 = applyTextAppendUpdate(
      { lines: baseLines, streaming: { msg: "hi" }, streamKinds: { msg: "reasoning_text" }, toolOutput: undefined },
      { itemId: "msg", offset: 2, text: " there", streamKind: "assistant_text" },
    );
    expect(s2).toEqual({
      kind: "streaming",
      itemId: "msg",
      text: "hi there",
      streamKind: "reasoning_text",
      streamKindChanged: false,
      isFirstDelta: false,
    });
    // Gap triggers resync.
    expect(
      applyTextAppendUpdate(
        { lines: baseLines, streaming: { msg: "hi" }, streamKinds: { msg: "reasoning_text" }, toolOutput: undefined },
        { itemId: "msg", offset: 5, text: "x" },
      ),
    ).toEqual({ kind: "resync" });
  });
});

describe("folded turn pages (Perf-R6a)", () => {
  const digest = { turnIndex: 0, runId: "r1", fromSeq: 10, toSeq: 709, omittedItems: 650, omittedBytes: 90_000 } as FoldedTurnDigest;
  const studio = { nodeId: "n-studio", name: "Studio" };

  it("reads a folded range newest first, at most FOLDED_TURN_PAGE_LINES lines a page, and names a remote machine", () => {
    expect(FOLDED_TURN_PAGE_LINES).toBe(500);
    expect(foldedTurnReadPage({ threadKey: "t", machine: undefined, digest, before: digest.toSeq + 1, reqId: "q1" })).toEqual({
      type: "read_page", reqId: "q1", threadId: "t", before: 710, limit: 500,
    });
    expect(foldedTurnReadPage({ threadKey: threadKey("t", studio), machine: studio, digest, before: 210, reqId: "q2" })).toMatchObject({
      reqId: "q2", threadId: "t", before: 210, limit: 200, machine: studio,
    });
    expect(foldedTurnReadPage({ threadKey: "t", machine: undefined, digest, before: 10, reqId: "q3" })).toBeNull();
  });

  it("continues below the lowest line a page returned until the range is loaded", () => {
    const lines = [itemCompleted(210, "r1", { type: "reasoning", id: "a" } as unknown as TurnItem), runStarted(400, "r1")];
    expect(nextFoldedTurnBefore(digest, lines, true)).toBe(210);
    expect(nextFoldedTurnBefore(digest, [itemCompleted(10, "r1", { type: "reasoning", id: "b" } as unknown as TurnItem)], true)).toBeNull();
    // Nothing older on the host, or an empty answer: the range is as loaded as it will get.
    expect(nextFoldedTurnBefore(digest, lines, false)).toBeNull();
    expect(nextFoldedTurnBefore(digest, [], true)).toBeNull();
  });

  it("keeps the digests whose range reaches the cached lines", () => {
    const older = { ...digest, runId: "r0", fromSeq: 2, toSeq: 8 };
    expect(foldedTurnsFrom([older, digest], 9)).toEqual([digest]);
    expect(foldedTurnsFrom([older, digest], 8)).toEqual([older, digest]);
    expect(foldedTurnsFrom([older], 9)).toBeUndefined();
    expect(foldedTurnsFrom(undefined, 1)).toBeUndefined();
  });
});

// ---- Shared golden vectors with crates/goat2-client-core (P12-6) ----
// crates/goat2-client-core/tests/fixtures/thread-stream.json is replayed here through threadSync.ts and in Rust by
// crates/goat2-client-core/tests/differential_replay.rs: every step's decision and the state after it must match in
// both runtimes. The driver applies decisions as packages/client-runtime/src/goat2/threadProjection.ts does: the
// newest run is read before a line is merged, lines are capped to the window, a tool output is written with a spread.

type GoldenText = string | ReadonlyArray<string | { readonly repeat: string; readonly times: number }>;
interface GoldenStep {
  readonly op: "epoch" | "reset" | "run_started" | "item_completed" | "run_finished" | "finish" | "append";
  readonly seq?: number;
  readonly runId?: string;
  readonly item?: string;
  readonly persisted?: boolean;
  readonly epoch?: string;
  readonly offset?: number;
  readonly text?: GoldenText;
  readonly replace?: boolean;
  readonly kind?: string;
  readonly expect?: string;
  readonly state?: {
    readonly streaming: Record<string, GoldenText>;
    readonly streamKinds: Record<string, string>;
    readonly toolOutput: ReadonlyArray<readonly [string, ToolOutput & { readonly text: GoldenText }]>;
  };
}
interface ThreadStreamGolden {
  readonly schema: string;
  readonly domain: string;
  readonly commandOutputTailUtf16: number;
  readonly lineWindow: number;
  readonly vectors: ReadonlyArray<{ readonly name: string; readonly steps: ReadonlyArray<GoldenStep> }>;
}
type SyncState = Parameters<typeof applyTextAppendUpdate>[0];

async function threadStreamGolden(): Promise<ThreadStreamGolden> {
  // This package builds without Node or DOM types; the test runs under Node (vitest.config.ts environment "node").
  const fs = (await import("node:fs" as string)) as { readFileSync(path: object, encoding: "utf8"): string };
  const { URL } = globalThis as unknown as { URL: new (input: string, base: string) => object };
  const url = new URL(
    "../../../crates/goat2-client-core/tests/fixtures/thread-stream.json",
    (import.meta as unknown as { url: string }).url,
  );
  return JSON.parse(fs.readFileSync(url, "utf8")) as ThreadStreamGolden;
}

const goldenText = (value: GoldenText): string =>
  typeof value === "string" ? value : value.map((p) => (typeof p === "string" ? p : p.repeat.repeat(p.times))).join("");

function goldenLine(step: GoldenStep): LogLine {
  const at = "2026-12-12T00:00:00Z";
  if (step.op === "run_started") {
    return { v: 1, seq: step.seq, at, type: "run.started", runId: step.runId, inputIds: [] } as unknown as LogLine;
  }
  if (step.op === "item_completed") {
    const item = { type: "command_execution", id: step.item, ...(step.persisted === true ? { output: "" } : {}) };
    return { v: 1, seq: step.seq, at, type: "item.completed", runId: step.runId, item } as unknown as LogLine;
  }
  return { v: 1, seq: step.seq, at, type: "run.finished", runId: step.runId } as unknown as LogLine;
}

function replayGoldenStep(
  s: { epoch: string | null; lines: LogLine[]; streaming: SyncState["streaming"]; streamKinds: SyncState["streamKinds"]; toolOutput: Readonly<Record<string, ToolOutput>> },
  step: GoldenStep,
  lineWindow: number,
): string | undefined {
  const clear = (): void => {
    s.lines = [];
    s.streaming = {};
    s.streamKinds = {};
    s.toolOutput = {};
  };
  const runId = step.runId ?? "";
  const item = step.item ?? "";
  switch (step.op) {
    case "epoch":
      if (s.epoch !== null && s.epoch !== step.epoch) clear();
      s.epoch = step.epoch ?? null;
      return undefined;
    case "reset":
      clear();
      return undefined;
    case "run_started":
      s.lines = mergeLines(s.lines, [goldenLine(step)]).slice(-lineWindow);
      return undefined;
    case "item_completed": {
      const newest = newestRunId(s.lines);
      const line = goldenLine(step);
      s.lines = mergeLines(s.lines, [line]).slice(-lineWindow);
      if (newest === null || newest === runId) {
        if (s.streaming[item] !== undefined) {
          const { [item]: _text, ...streaming } = s.streaming;
          const { [item]: _kind, ...streamKinds } = s.streamKinds;
          s.streaming = streaming;
          s.streamKinds = streamKinds;
        }
        if (s.toolOutput[item] !== undefined) {
          if (outputPersisted(line as unknown as { item: TurnItem })) {
            const { [item]: _output, ...rest } = s.toolOutput;
            s.toolOutput = rest;
          } else {
            s.toolOutput = finishToolOutputMap(s.toolOutput, runId, item);
          }
        }
      }
      return undefined;
    }
    case "run_finished": {
      const newest = newestRunId(s.lines);
      s.lines = mergeLines(s.lines, [goldenLine(step)]).slice(-lineWindow);
      if ((newest ?? runId) === runId) {
        s.streaming = {};
        s.streamKinds = {};
        s.toolOutput = finishToolOutputMap(s.toolOutput, runId);
      }
      return undefined;
    }
    case "finish":
      s.toolOutput = finishToolOutputMap(s.toolOutput, runId, step.item);
      return undefined;
    case "append": {
      const update = applyTextAppendUpdate(s, {
        itemId: item,
        offset: step.offset ?? 0,
        text: goldenText(step.text ?? ""),
        ...(step.replace === true ? { replace: true } : {}),
        ...(step.kind !== undefined ? { streamKind: step.kind as SyncState["streamKinds"][string] } : {}),
      });
      if (update.kind === "tool_output") s.toolOutput = { ...s.toolOutput, [update.itemId]: update.value };
      if (update.kind === "streaming") {
        s.streaming = { ...s.streaming, [update.itemId]: update.text };
        s.streamKinds = { ...s.streamKinds, [update.itemId]: update.streamKind };
      }
      return update.kind;
    }
  }
}

describe("thread-stream golden vectors (shared with crates/goat2-client-core)", () => {
  it("replays every vector with the decisions and states the Rust core produces", async () => {
    const golden = await threadStreamGolden();
    expect(golden.schema).toBe("goat2-golden/1");
    expect(golden.domain).toBe("thread-stream");
    expect(golden.commandOutputTailUtf16).toBe(COMMAND_OUTPUT_TAIL_UTF16);
    expect(golden.vectors.length).toBeGreaterThan(0);
    expect(new Set(golden.vectors.map((v) => v.name)).size).toBe(golden.vectors.length);
    let states = 0;
    for (const vector of golden.vectors) {
      const s = { epoch: null as string | null, lines: [] as LogLine[], streaming: {}, streamKinds: {}, toolOutput: {} };
      vector.steps.forEach((step, i) => {
        const where = vector.name + " step " + i;
        expect(replayGoldenStep(s, step, golden.lineWindow), where).toBe(step.expect);
        if (step.state === undefined) return;
        states++;
        expect(
          {
            streaming: s.streaming,
            streamKinds: s.streamKinds,
            toolOutput: Object.entries(s.toolOutput),
          },
          where,
        ).toEqual({
          streaming: Object.fromEntries(Object.entries(step.state.streaming).map(([id, t]) => [id, goldenText(t)])),
          streamKinds: step.state.streamKinds,
          toolOutput: step.state.toolOutput.map(([id, v]) => [id, { ...v, text: goldenText(v.text) }]),
        });
      });
    }
    expect(states).toBeGreaterThan(100);
  });
});

describe("replayGap helpers and hostStore page clearing", () => {
  it("merges consecutive same-epoch replayGaps and guards non-advancing advanceReplayGap responses", () => {
    const first = { fromSeq: 5, toSeq: 12, omittedCount: 8, cursor: { epoch: "ep-1", seq: 12 } };
    const second = { fromSeq: 16, toSeq: 26, omittedCount: 11, cursor: { epoch: "ep-1", seq: 26 } };
    expect(mergeReplayGap(first, second)).toEqual({
      fromSeq: 5,
      toSeq: 26,
      omittedCount: 22,
      cursor: { epoch: "ep-1", seq: 26 },
    });
    // Non-advancing nextBeforeSeq (> toSeq) terminates cleanly as null instead of looping.
    expect(advanceReplayGap(first, [], true, 13)).toBeNull();
    expect(advanceReplayGap(first, [{ seq: 13 }], true)).toBeNull();
    // Advancing slice shrinks the upper bound deterministically.
    expect(advanceReplayGap(first, [{ seq: 9 }, { seq: 10 }, { seq: 11 }, { seq: 12 }], true, 9)).toEqual({
      fromSeq: 5,
      toSeq: 8,
      omittedCount: 4,
      cursor: { epoch: "ep-1", seq: 8 },
    });
  });

  it("clears replayGap on hostStore read_page scroll-back so subsequent reconnects do not resurrect hasOlder", () => {
    let state = emptyState();
    state = {
      ...state,
      threads: {
        t1: {
          ...emptyThread("t1", "sub-1"),
          lines: [runStarted(10, "r1")],
          hasOlder: true,
          childHasOlder: true,
          pageReqId: "p-1",
          pageBeforeSeq: 10,
          replayGap: { fromSeq: 1, toSeq: 9, omittedCount: 9, cursor: { epoch: "ep-1", seq: 9 } },
        },
      },
    };
    const paged = apply(state, {
      type: "page",
      reqId: "p-1",
      threadId: "t1",
      lines: [runStarted(1, "r0"), runStarted(9, "r0")],
      hasMore: false,
    }).state;
    expect(paged.threads.t1?.replayGap).toBeNull();
    expect(paged.threads.t1?.hasOlder).toBe(false);

    const caughtUp = apply(paged, {
      type: "thread_caught_up",
      subId: "sub-1",
      threadId: "t1",
      cursor: { epoch: "ep-1", seq: 10 },
    }).state;
    expect(caughtUp.threads.t1?.replayGap).toBeNull();
    expect(caughtUp.threads.t1?.hasOlder).toBe(false);
  });
});


