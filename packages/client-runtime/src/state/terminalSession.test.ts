import { describe, expect, it } from "vite-plus/test";

import {
  EnvironmentId,
  retainedTerminalHistory,
  TerminalSessionSnapshot,
  ThreadId,
} from "@goat2/contracts";

import {
  applyTerminalAttachStreamEvent,
  applyTerminalMetadataStreamEvent,
  combineTerminalSessionState,
  createTerminalPendingInputQueue,
  createTerminalWakeDetector,
  EMPTY_TERMINAL_BUFFER_STATE,
  INITIAL_TERMINAL_OUTPUT_CURSOR,
  nextTerminalAttachSeedState,
  readTerminalOutputUpdate,
  TERMINAL_WAKE_JUMP_THRESHOLD_MS,
  TERMINAL_WAKE_POLL_INTERVAL_MS,
  terminalOutputText,
} from "./terminalSession.ts";

const TARGET = {
  environmentId: EnvironmentId.make("env-local"),
  threadId: ThreadId.make("thread-1"),
  terminalId: "term-1",
} as const;

const BASE_SNAPSHOT: TerminalSessionSnapshot = {
  threadId: TARGET.threadId,
  terminalId: TARGET.terminalId,
  cwd: "/repo",
  worktreePath: null,
  status: "running",
  pid: 123,
  history: "hello",
  exitCode: null,
  exitSignal: null,
  label: "Terminal 1",
  updatedAt: "2026-04-01T00:00:00.000Z",
};

describe("terminal session reducers", () => {
  it("follows the shared grid while accepting geometry-free legacy events", () => {
    const attached = applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, cols: 130, rows: 15 },
    });
    const activity = {
      type: "activity",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      hasRunningSubprocess: false,
      label: "Terminal 1",
    } as const;
    const narrowed = applyTerminalAttachStreamEvent(attached, { ...activity, cols: 54, rows: 15 });
    const legacy = applyTerminalAttachStreamEvent(narrowed, activity);
    expect(attached.grid).toEqual({ cols: 130, rows: 15 });
    expect(narrowed.grid).toEqual({ cols: 54, rows: 15 });
    expect(legacy).toBe(narrowed);
    expect(
      applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
        type: "snapshot",
        snapshot: BASE_SNAPSHOT,
      }).grid,
    ).toBeNull();
  });

  it("prefers live attach status over stale metadata after the attach stream starts", () => {
    const summary = applyTerminalMetadataStreamEvent([], {
      type: "snapshot",
      terminals: [
        {
          threadId: BASE_SNAPSHOT.threadId,
          terminalId: BASE_SNAPSHOT.terminalId,
          cwd: BASE_SNAPSHOT.cwd,
          worktreePath: BASE_SNAPSHOT.worktreePath,
          status: "running",
          pid: BASE_SNAPSHOT.pid,
          exitCode: BASE_SNAPSHOT.exitCode,
          exitSignal: BASE_SNAPSHOT.exitSignal,
          updatedAt: BASE_SNAPSHOT.updatedAt,
          hasRunningSubprocess: false,
          label: BASE_SNAPSHOT.label,
        },
      ],
    })[0]!;
    const attached = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
      type: "error",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      message: "Terminal disconnected.",
    });

    expect(combineTerminalSessionState(summary, attached)).toMatchObject({
      status: "error",
      error: "Terminal disconnected.",
      version: 1,
    });
  });

  it("preserves a BOM code point at a new output chunk boundary", () => {
    const initial = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, history: "" },
    });
    const cursor = readTerminalOutputUpdate(initial.output, INITIAL_TERMINAL_OUTPUT_CURSOR).cursor;
    const data = `${"x".repeat(16_384)}\uFEFF${"y".repeat(20)}`;
    const state = applyTerminalAttachStreamEvent(initial, {
      type: "output",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      data,
    });

    expect(terminalOutputText(state.output)).toBe(data);
    expect(readTerminalOutputUpdate(state.output, cursor)).toMatchObject({ type: "append", data });
    expect(state.output.retainedBytes).toBe(new TextEncoder().encode(data).byteLength);
  });

  it("preserves a leading BOM in the retained snapshot tail", () => {
    const state = applyTerminalAttachStreamEvent(
      EMPTY_TERMINAL_BUFFER_STATE,
      { type: "snapshot", snapshot: { ...BASE_SNAPSHOT, history: "discard\uFEFFtail" } },
      7,
    );

    expect(terminalOutputText(state.output)).toBe("\uFEFFtail");
    expect(state.output.retainedBytes).toBe(7);
    const serverTail = retainedTerminalHistory("discard﻿tail", 7);
    expect(
      applyTerminalAttachStreamEvent(
        EMPTY_TERMINAL_BUFFER_STATE,
        { type: "snapshot", snapshot: { ...BASE_SNAPSHOT, history: serverTail } },
        7,
      ),
    ).toEqual(state);
  });

  it("trims whole Unicode code points from a partially retained chunk", () => {
    let state = applyTerminalAttachStreamEvent(
      EMPTY_TERMINAL_BUFFER_STATE,
      { type: "snapshot", snapshot: { ...BASE_SNAPSHOT, history: "é界🙂end" } },
      12,
    );
    let cursor = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR).cursor;
    for (const [data, expected, retainedBytes] of [
      ["x", "界🙂endx", 11],
      ["yz", "🙂endxyz", 10],
      ["abc", "endxyzabc", 9],
    ] as const) {
      state = applyTerminalAttachStreamEvent(
        state,
        { type: "output", threadId: TARGET.threadId, terminalId: TARGET.terminalId, data },
        12,
      );
      const update = readTerminalOutputUpdate(state.output, cursor);
      expect(update).toMatchObject({ type: "append", data });
      expect(terminalOutputText(state.output)).toBe(expected);
      expect(state.output.retainedBytes).toBe(retainedBytes);
      cursor = update.cursor;
    }
  });

  it("does not retain the tail of a control sequence whose introducer was trimmed", () => {
    for (const [history, maxBytes, replayable] of [
      ["prefix\u001b[31mOK", 6, /^(?:[a-z]*\u001b\[31mOK|O?K?)$/],
      ["prefix\u001b]0;HIDDEN\u0007OK", 10, /^(?:[a-z]*\u001b\]0;HIDDEN\u0007OK|O?K?)$/],
      ["prefix\u001b]0;HIDDEN\u0007OK", 4, /^(?:[a-z]*\u001b\]0;HIDDEN\u0007OK|O?K?)$/],
    ] as const) {
      const state = applyTerminalAttachStreamEvent(
        EMPTY_TERMINAL_BUFFER_STATE,
        { type: "snapshot", snapshot: { ...BASE_SNAPSHOT, history } },
        maxBytes,
      );
      expect(terminalOutputText(state.output)).toBe("OK");

      // The same text as live output: a mounted terminal still receives every byte, while one
      // that mounts later, even inside the sequence, never prints the rest of it.
      let live = applyTerminalAttachStreamEvent(
        EMPTY_TERMINAL_BUFFER_STATE,
        { type: "snapshot", snapshot: { ...BASE_SNAPSHOT, history: "" } },
        maxBytes,
      );
      const readers = [{ cursor: INITIAL_TERMINAL_OUTPUT_CURSOR, written: "" }];
      for (const data of history) {
        live = applyTerminalAttachStreamEvent(
          live,
          { type: "output", threadId: TARGET.threadId, terminalId: TARGET.terminalId, data },
          maxBytes,
        );
        readers.push({ cursor: INITIAL_TERMINAL_OUTPUT_CURSOR, written: "" });
        for (const reader of readers) {
          const update = readTerminalOutputUpdate(live.output, reader.cursor);
          if (update.type === "reset") reader.written = update.data;
          if (update.type === "append") reader.written += update.data;
          reader.cursor = update.cursor;
        }
      }
      expect(readers[0]!.written).toBe(history);
      for (const reader of readers) expect(reader.written).toMatch(replayable);
      expect(terminalOutputText(live.output)).toBe("OK");
    }
  });

  it("delivers all output when several events arrive before a renderer reads", () => {
    const initial = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
      type: "snapshot",
      snapshot: BASE_SNAPSHOT,
    });
    const cursor = readTerminalOutputUpdate(initial.output, INITIAL_TERMINAL_OUTPUT_CURSOR).cursor;
    let state = initial;
    for (const data of [" one", " two", " three"]) {
      state = applyTerminalAttachStreamEvent(state, {
        type: "output",
        threadId: TARGET.threadId,
        terminalId: TARGET.terminalId,
        data,
      });
    }
    const update = readTerminalOutputUpdate(state.output, cursor);
    expect(update).toMatchObject({ type: "append", data: " one two three" });
    expect(readTerminalOutputUpdate(state.output, update.cursor).type).toBe("none");
  });

  it("bounds historical chunk inspection when reading new tail output", () => {
    let state = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, history: "" },
    });
    for (let index = 0; index < 512; index += 1) {
      state = applyTerminalAttachStreamEvent(state, {
        type: "output",
        threadId: TARGET.threadId,
        terminalId: TARGET.terminalId,
        data: "history\r\n",
      });
    }
    const cursor = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR).cursor;
    const next = applyTerminalAttachStreamEvent(state, {
      type: "output",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      data: "latest\r\n",
    });
    let historicalChunkReads = 0;
    const chunks = next.output.chunks.map((chunk, index) =>
      index < state.output.chunks.length
        ? {
            ...chunk,
            get startOffset() {
              historicalChunkReads += 1;
              return chunk.startOffset;
            },
          }
        : chunk,
    );

    expect(readTerminalOutputUpdate({ ...next.output, chunks }, cursor)).toMatchObject({
      type: "append",
      data: "latest\r\n",
    });
    expect(historicalChunkReads).toBeLessThanOrEqual(2);
  });

  it("preserves the byte-limited tail and resets a cursor before a partially trimmed chunk", () => {
    const initial = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, history: "" },
    });
    const staleCursor = readTerminalOutputUpdate(
      initial.output,
      INITIAL_TERMINAL_OUTPUT_CURSOR,
    ).cursor;
    const first = applyTerminalAttachStreamEvent(initial, {
      type: "output",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      data: "hello",
    });
    const caughtUpCursor = readTerminalOutputUpdate(first.output, staleCursor).cursor;
    const state = applyTerminalAttachStreamEvent(
      first,
      { type: "output", threadId: TARGET.threadId, terminalId: TARGET.terminalId, data: " world" },
      8,
    );

    expect(readTerminalOutputUpdate(state.output, caughtUpCursor)).toMatchObject({
      type: "append",
      data: " world",
    });
    expect(readTerminalOutputUpdate(state.output, staleCursor)).toMatchObject({
      type: "reset",
      data: "lo world",
    });
    expect(state.output.retainedBytes).toBe(8);
  });

  it("resets for repeated snapshots and restart even when output text repeats, and erases on clear", () => {
    let state = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
      type: "snapshot",
      snapshot: BASE_SNAPSHOT,
    });
    let cursor = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR).cursor;
    const attachedGeneration = state.output.generation;
    // A socket reconnect resubscribes the same stream, so the server's new snapshot gets no seed.
    state = applyTerminalAttachStreamEvent(state, { type: "snapshot", snapshot: BASE_SNAPSHOT });
    const repeated = readTerminalOutputUpdate(state.output, cursor);
    expect(repeated).toMatchObject({ type: "reset", data: "hello" });
    expect(state.version).toBe(2);
    // Viewers replay their measured grid once per generation; the new attachment holds the old size.
    expect(state.output.generation).not.toBe(attachedGeneration);
    cursor = repeated.cursor;

    state = applyTerminalAttachStreamEvent(state, {
      type: "cleared",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
    });
    // Clear erases text in place: a full reset would drop the running program's modes.
    const erase = "\u001b[H\u001b[2J\u001b[3J";
    const cleared = readTerminalOutputUpdate(state.output, cursor);
    expect(cleared).toMatchObject({ type: "append", data: erase });
    expect(readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR)).toMatchObject({
      type: "reset",
      data: `hello${erase}`,
    });
    expect(terminalOutputText(state.output)).toBe("");
    const afterClear = applyTerminalAttachStreamEvent(state, {
      type: "output",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      data: "next",
    });
    expect(terminalOutputText(afterClear.output)).toBe("next");
    state = applyTerminalAttachStreamEvent(state, {
      type: "restarted",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      snapshot: BASE_SNAPSHOT,
    });
    expect(readTerminalOutputUpdate(state.output, cleared.cursor)).toMatchObject({
      type: "reset",
      data: "hello",
    });
    expect(state.lifecycleVersion).toBe(2);
  });

  it("does not reuse a renderer cursor when a fresh attach has matching counters", () => {
    const first = applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
      type: "snapshot",
      snapshot: BASE_SNAPSHOT,
    });
    const cursor = readTerminalOutputUpdate(first.output, INITIAL_TERMINAL_OUTPUT_CURSOR).cursor;
    const next = applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, history: "other" },
    });
    expect(next.output.resetVersion).toBe(first.output.resetVersion);
    expect(next.output.nextOffset).toBe(first.output.nextOffset);
    expect(readTerminalOutputUpdate(next.output, cursor)).toMatchObject({
      type: "reset",
      data: "other",
    });
    expect(next.lifecycleVersion).toBe(0);
  });

  it("appends every unread character across a compaction boundary", () => {
    let state = applyTerminalAttachStreamEvent(EMPTY_TERMINAL_BUFFER_STATE, {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, history: "" },
    });
    let cursor = readTerminalOutputUpdate(state.output, INITIAL_TERMINAL_OUTPUT_CURSOR).cursor;
    const writes = Array.from({ length: 1200 }, (_, index) => ["x", "é", "界", "🙂"][index % 4]!);
    for (const [index, data] of writes.entries()) {
      state = applyTerminalAttachStreamEvent(state, {
        type: "output",
        threadId: TARGET.threadId,
        terminalId: TARGET.terminalId,
        data,
      });
      if (index === 99) cursor = readTerminalOutputUpdate(state.output, cursor).cursor;
    }
    expect(readTerminalOutputUpdate(state.output, cursor)).toMatchObject({
      type: "append",
      data: writes.slice(100).join(""),
    });
  });

  it("tracks monotonic UTF-8 byteCursor across snapshot and output chunks", () => {
    const initial = applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, history: "안녕" }, // 6 UTF-8 bytes
    });
    expect(initial.byteCursor).toBe(6);

    const next = applyTerminalAttachStreamEvent(initial, {
      type: "output",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      data: "🙂!", // 4 + 1 = 5 UTF-8 bytes
    });
    expect(next.byteCursor).toBe(11);
    expect(combineTerminalSessionState(null, next).byteCursor).toBe(11);
  });

  it("passes optional T3 programState and leads through without breaking legacy payloads", () => {
    const withState = applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
      type: "snapshot",
      snapshot: {
        ...BASE_SNAPSHOT,
        cols: 120,
        rows: 40,
        programState: {
          state: "blocked",
          blockedKind: "permission",
          title: "Approve tool",
          message: "Run git push?",
        },
        leads: false,
      } as TerminalSessionSnapshot,
    });
    expect(withState.programState).toEqual({
      state: "blocked",
      blockedKind: "permission",
      title: "Approve tool",
      message: "Run git push?",
    });
    expect(withState.leads).toBe(false);

    // Activity omitting programState clears previous programState when key is present as undefined.
    const cleared = applyTerminalAttachStreamEvent(withState, {
      type: "activity",
      threadId: TARGET.threadId,
      terminalId: TARGET.terminalId,
      hasRunningSubprocess: true,
      label: "Terminal 1",
      programState: undefined,
      leads: true,
    } as never);
    expect(cleared.programState).toBeUndefined();
    expect(cleared.leads).toBe(true);

    // Summary-level programState merges into combined session state when buffer has none.
    const combined = combineTerminalSessionState(
      {
        threadId: BASE_SNAPSHOT.threadId,
        terminalId: BASE_SNAPSHOT.terminalId,
        cwd: BASE_SNAPSHOT.cwd,
        worktreePath: null,
        status: "running",
        pid: 123,
        exitCode: null,
        exitSignal: null,
        hasRunningSubprocess: true,
        label: "Terminal 1",
        updatedAt: BASE_SNAPSHOT.updatedAt,
        programState: { state: "working", title: "Building", progress: 42 },
      } as never,
      cleared,
    );
    expect(combined.programState).toEqual({ state: "working", title: "Building", progress: 42 });
    expect(combined.leads).toBe(true);
  });
});

describe("terminal wake detector", () => {
  it("detects sleep clock jumps > 10s on 2s polls and immediate foreground returns", () => {
    expect(TERMINAL_WAKE_POLL_INTERVAL_MS).toBe(2_000);
    expect(TERMINAL_WAKE_JUMP_THRESHOLD_MS).toBe(10_000);

    const detector = createTerminalWakeDetector({ initialNowMs: 1_000 });
    expect(detector.tick(3_000)).toBeNull();
    expect(detector.tick(13_000)).toBeNull(); // exactly 10_000ms is not > 10_000ms
    expect(detector.tick(23_001)).toEqual({ gapMs: 10_001, reason: "clock-jump" });
    expect(detector.tick(25_001)).toBeNull();

    detector.markBackground(26_000);
    expect(detector.onForeground(29_000)).toEqual({ gapMs: 3_000, reason: "foreground" });
    expect(detector.onForeground(30_000)).toBeNull();

    detector.markBackground(31_000);
    detector.reset(32_000);
    expect(detector.onForeground(33_000)).toBeNull();
  });
});

describe("terminal pending input queue", () => {
  it("queues keystrokes during hold and flushes strictly in FIFO order", async () => {
    const snapshots: number[] = [];
    const queue = createTerminalPendingInputQueue({
      maxEntries: 4,
      maxBytes: 64,
      onChange: (snap) => snapshots.push(snap.pendingCount),
    });

    queue.hold();
    expect(queue.getSnapshot().holding).toBe(true);
    expect(queue.enqueue("l")).toBe(true);
    expect(queue.enqueue("s")).toBe(true);
    expect(queue.enqueue("\r")).toBe(true);
    expect(queue.getSnapshot().pendingCount).toBe(3);

    const written: string[] = [];
    const result = await queue.flush(async (chunk) => {
      written.push(chunk);
      return true;
    });
    expect(result).toEqual({ flushedCount: 3, haltedOnAmbiguousFailure: false });
    expect(written).toEqual(["l", "s", "\r"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: false, flushing: false, pendingCount: 0 });
    expect(snapshots.length).toBeGreaterThan(0);
  });

  it("enforces bounded entry and byte limits", () => {
    const queue = createTerminalPendingInputQueue({ maxEntries: 2, maxBytes: 5 });
    queue.hold();
    expect(queue.enqueue("abc")).toBe(true);
    expect(queue.enqueue("def")).toBe(false); // 3 + 3 > 5 bytes
    expect(queue.enqueue("de")).toBe(true); // 3 + 2 <= 5 bytes
    expect(queue.enqueue("x")).toBe(false); // entry count cap = 2
    expect(queue.getSnapshot()).toMatchObject({
      pendingCount: 2,
      pendingBytes: 5,
      droppedCount: 2,
    });
  });

  it("never re-sends an ambiguous failed write and preserves later unsent entries", async () => {
    const queue = createTerminalPendingInputQueue();
    queue.hold();
    queue.enqueue("first");
    queue.enqueue("ambiguous");
    queue.enqueue("after");

    const attempted: string[] = [];
    const firstPass = await queue.flush(async (chunk) => {
      attempted.push(chunk);
      return chunk !== "ambiguous";
    });
    expect(firstPass).toEqual({ flushedCount: 1, haltedOnAmbiguousFailure: true });
    expect(attempted).toEqual(["first", "ambiguous"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: true, flushing: false, pendingCount: 1 });

    // Next verified re-attach flushes only "after", never retrying "ambiguous".
    const secondPass = await queue.flush(async (chunk) => {
      attempted.push(chunk);
      return true;
    });
    expect(secondPass).toEqual({ flushedCount: 1, haltedOnAmbiguousFailure: false });
    expect(attempted).toEqual(["first", "ambiguous", "after"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: false, pendingCount: 0 });
  });

  it("enforces single-flight drain across hold() while an async write is still in flight", async () => {
    const queue = createTerminalPendingInputQueue();
    queue.hold();
    queue.enqueue("A");
    queue.enqueue("B");

    const started: string[] = [];
    let settleA!: (ok: boolean) => void;
    const firstFlush = queue.flush(
      (chunk) =>
        new Promise<boolean>((resolve) => {
          started.push(chunk);
          if (chunk === "A") {
            settleA = resolve;
          } else {
            resolve(true);
          }
        }),
    );

    expect(started).toEqual(["A"]);
    // Hold and immediately request a second flush while A is still outstanding: B must NOT start yet.
    queue.hold();
    const overlappingFlush = queue.flush(async (chunk) => {
      started.push(`overlap:${chunk}`);
      return true;
    });
    expect(started).toEqual(["A"]);

    // Failing A must halt without replaying A and without starting B during the overlap.
    settleA(false);
    expect(await firstFlush).toEqual({ flushedCount: 0, haltedOnAmbiguousFailure: true });
    expect(await overlappingFlush).toEqual({ flushedCount: 0, haltedOnAmbiguousFailure: true });
    expect(started).toEqual(["A"]);
    expect(queue.getSnapshot()).toMatchObject({ holding: true, pendingCount: 1 });

    // Verified next flush delivers only B.
    const finalFlush = await queue.flush(async (chunk) => {
      started.push(chunk);
      return true;
    });
    expect(finalFlush).toEqual({ flushedCount: 1, haltedOnAmbiguousFailure: false });
    expect(started).toEqual(["A", "B"]);
  });

  it("increments restartVersion when a snapshot replaces the host PTY id", () => {
    const first = applyTerminalAttachStreamEvent(nextTerminalAttachSeedState(), {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, hostTerminalId: "host-pty-1" } as TerminalSessionSnapshot,
    });
    expect(first.hostTerminalId).toBe("host-pty-1");
    expect(first.restartVersion).toBe(0);

    const samePtyReconnect = applyTerminalAttachStreamEvent(first, {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, hostTerminalId: "host-pty-1" } as TerminalSessionSnapshot,
    });
    expect(samePtyReconnect.restartVersion).toBe(0);

    const replacedPty = applyTerminalAttachStreamEvent(samePtyReconnect, {
      type: "snapshot",
      snapshot: { ...BASE_SNAPSHOT, hostTerminalId: "host-pty-2" } as TerminalSessionSnapshot,
    });
    expect(replacedPty.hostTerminalId).toBe("host-pty-2");
    expect(replacedPty.restartVersion).toBe(1);
  });
});
