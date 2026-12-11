import { COMMAND_OUTPUT_TAIL_UTF16, type FoldedTurnDigest, type LogLine, type TurnItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  FINISHED_OUTPUTS_KEPT,
  FOLDED_TURN_PAGE_LINES,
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
  newestRunId,
  nextFoldedTurnBefore,
  outputPersisted,
  reopenedNative,
  threadCursorEquals,
  type ToolOutput,
} from "./threadSync.ts";
import { threadKey } from "./threadIdentity.ts";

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
    expect(foldedTurnReadPage({ threadKey: "t", machine: undefined, digest, before: digest.toSeq + 1 })).toEqual({
      type: "read_page", reqId: "fold:t:r1:710", threadId: "t", before: 710, limit: 500,
    });
    expect(foldedTurnReadPage({ threadKey: threadKey("t", studio), machine: studio, digest, before: 210 })).toMatchObject({
      reqId: `fold:${threadKey("t", studio)}:r1:210`, threadId: "t", before: 210, limit: 200, machine: studio,
    });
    expect(foldedTurnReadPage({ threadKey: "t", machine: undefined, digest, before: 10 })).toBeNull();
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
