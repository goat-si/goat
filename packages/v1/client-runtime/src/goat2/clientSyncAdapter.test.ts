import { describe, expect, it, vi } from "@effect/vitest";
import { COMMAND_OUTPUT_TAIL_UTF16, type LogLine, type TurnItem } from "@goat2/contracts-rs";
import { makePersistThrottle } from "./shellLive.ts";
import {
  applyItemStarted,
  applyTextAppend,
  applyThreadCaughtUp,
  applyThreadEvent,
  emptyThreadState,
  type Goat2ToolOutput,
  type StreamBuffer,
} from "./threadProjection.ts";

const runStarted = (seq: number, runId: string): LogLine =>
  ({ v: 1, seq, at: "2026-12-08T00:00:00Z", type: "run.started", runId, inputIds: [] }) as unknown as LogLine;

const itemCompleted = (seq: number, runId: string, item: TurnItem): LogLine =>
  ({ v: 1, seq, at: "2026-12-08T00:00:01Z", type: "item.completed", runId, item }) as unknown as LogLine;

const runFinished = (seq: number, runId: string): LogLine =>
  ({ v: 1, seq, at: "2026-12-08T00:00:02Z", type: "run.finished", runId, outcome: "completed" }) as unknown as LogLine;

describe("client-runtime Slice 6 adapter parity", () => {
  it("preserves applyTextAppend semantics across overlaps, gaps, surrogate tailing, kind lock, rev, finished reuse, and firstSeen", () => {
    let state = emptyThreadState("t1");
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t1", line: runStarted(1, "r1") });
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t1",
      cursor: { epoch: "e1", seq: 1 },
    });

    // Streaming first delta records firstSeen (once caughtUp) and locks streamKind.
    const d1 = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "m1",
      offset: 0,
      text: "hello",
      streamKind: "reasoning_text",
    });
    expect(d1.changed).toBe(true);
    expect(d1.needsResync).toBe(false);
    expect(d1.state.streaming.m1).toBe("hello");
    expect(d1.state.streamKinds.m1).toBe("reasoning_text");
    expect(d1.state.firstSeen).toBeDefined();
    const firstSeenRef = d1.state.firstSeen;

    // Duplicate offset-0 prefix is a no-op; gap triggers resync; overlap appends suffix and preserves original streamKind.
    const dup = applyTextAppend(d1.state, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "m1",
      offset: 0,
      text: "hel",
    });
    expect(dup).toEqual({ state: d1.state, needsResync: false, changed: false });

    const gap = applyTextAppend(d1.state, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "m1",
      offset: 10,
      text: "!",
    });
    expect(gap).toEqual({ state: d1.state, needsResync: true, changed: false });

    const ext = applyTextAppend(d1.state, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "m1",
      offset: 3,
      text: "lo world",
      streamKind: "assistant_text",
    });
    expect(ext.state.streaming.m1).toBe("hello world");
    expect(ext.state.streamKinds.m1).toBe("reasoning_text");
    expect(ext.state.firstSeen).toBe(firstSeenRef);

    // Tool output: surrogate-pair tail trimming, kind locking over later streamKind, rev increment on rewrite.
    const overTail = `a😀${"x".repeat(COMMAND_OUTPUT_TAIL_UTF16 - 2)}`;
    const t1 = applyTextAppend(ext.state, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "cmd",
      offset: 0,
      text: `z${overTail}`,
      streamKind: "command_output",
    });
    expect(t1.changed).toBe(true);
    expect(t1.state.toolOutput.cmd?.kind).toBe("command_output");
    expect(t1.state.toolOutput.cmd?.base).toBeGreaterThan(0);

    const t2 = applyTextAppend(t1.state, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "cmd",
      offset: 0,
      text: "reset",
      replace: true,
      streamKind: "file_change_output",
    });
    expect(t2.state.toolOutput.cmd).toEqual({ kind: "command_output", text: "reset", rev: 1 });

    // Finishing the run marks live toolOutput finished; same-run writes are ignored, new-run writes reuse id.
    const ended = applyThreadEvent(t2.state, {
      type: "thread_event",
      subId: "s",
      threadId: "t1",
      line: runFinished(2, "r1"),
    });
    expect(ended.toolOutput.cmd?.finishedRunId).toBe("r1");
    // No-op finish preserves exact toolOutput map reference.
    const endedAgain = applyThreadEvent(ended, {
      type: "thread_event",
      subId: "s",
      threadId: "t1",
      line: runFinished(3, "r1"),
    });
    expect(endedAgain.toolOutput).toBe(ended.toolOutput);

    const lateSameRun = applyTextAppend(ended, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "cmd",
      offset: 5,
      text: "!",
      streamKind: "command_output",
    });
    expect(lateSameRun.changed).toBe(false);

    const nextRun = applyThreadEvent(ended, {
      type: "thread_event",
      subId: "s",
      threadId: "t1",
      line: runStarted(4, "r2"),
    });
    const reused = applyTextAppend(nextRun, {
      type: "text_append",
      subId: "s",
      threadId: "t1",
      itemId: "cmd",
      offset: 0,
      text: "fresh",
      streamKind: "command_output",
    });
    expect(reused.changed).toBe(true);
    expect(reused.state.toolOutput.cmd).toEqual({ kind: "command_output", text: "fresh" });
  });

  it("preserves runtime full-line completion scan and native subagent reopening in applyItemStarted", () => {
    const preDone = itemCompleted(1, "r2", {
      type: "command_execution",
      id: "cmd-pre",
      input: "ls",
    } as unknown as TurnItem);
    let state = emptyThreadState("t1");
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t1", line: preDone });
    state = applyThreadEvent(state, { type: "thread_event", subId: "s", threadId: "t1", line: runStarted(2, "r2") });

    // Runtime keeps full-line scan: older completion preceding run.started still suppresses item_started.
    const suppressed = applyItemStarted(state, {
      type: "item_started",
      subId: "s",
      threadId: "t1",
      item: { type: "command_execution", id: "cmd-pre", runId: "r2", input: "ls" } as unknown as TurnItem,
    });
    expect(suppressed).toBe(state);

    // Null runId matches any completion.
    const suppressedNull = applyItemStarted(state, {
      type: "item_started",
      subId: "s",
      threadId: "t1",
      item: { type: "command_execution", id: "cmd-pre", runId: null, input: "ls" } as unknown as TurnItem,
    });
    expect(suppressedNull).toBe(state);

    // Native subagent reopening with newer updatedAt is still accepted.
    const doneSub: TurnItem = {
      type: "subagent",
      id: "sub-item",
      runId: "r2",
      origin: "provider_native",
      driver: "codex",
      subagentId: "s1",
      status: "completed",
      updatedAt: "2026-12-08T00:00:01Z",
    } as unknown as TurnItem;
    const withDoneSub = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: "t1",
      line: itemCompleted(3, "r2", doneSub),
    });
    const reopenedSub: TurnItem = {
      ...doneSub,
      status: "running",
      updatedAt: "2026-12-08T00:00:05Z",
    } as unknown as TurnItem;
    const afterReopen = applyItemStarted(withDoneSub, {
      type: "item_started",
      subId: "s",
      threadId: "t1",
      item: reopenedSub,
    });
    expect(afterReopen.running["sub-item"]).toBe(reopenedSub);
  });

  it("preserves makePersistThrottle fake-timer interception, trailing coalescing, close flush, and restart", () => {
    vi.useFakeTimers();
    try {
      let count = 0;
      const throttle = makePersistThrottle(() => {
        count += 1;
      }, 2_000);

      throttle.request();
      expect(count).toBe(1);
      throttle.request();
      throttle.request();
      expect(count).toBe(1);

      vi.advanceTimersByTime(1_999);
      expect(count).toBe(1);
      vi.advanceTimersByTime(1);
      expect(count).toBe(2);

      // Pending request flushed immediately on close and timer cancelled.
      throttle.request();
      expect(count).toBe(2);
      throttle.close();
      expect(count).toBe(3);
      vi.advanceTimersByTime(5_000);
      expect(count).toBe(3);

      // Subsequent request after close runs immediately again.
      throttle.request();
      expect(count).toBe(4);
      throttle.close();
      expect(count).toBe(4);
    } finally {
      vi.useRealTimers();
    }
  });

  it("preserves readonly Goat2ToolOutput and StreamBuffer public type contracts", () => {
    type Equal<A, B> = (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;
    const assertReadonlyOut: Equal<
      Pick<Goat2ToolOutput, "kind" | "text" | "base" | "rev" | "finishedRunId">,
      {
        readonly kind: Goat2ToolOutput["kind"];
        readonly text: string;
        readonly base?: number;
        readonly rev?: number;
        readonly finishedRunId?: string;
      }
    > = true;
    const assertReadonlyBuf: Equal<StreamBuffer, { readonly base: number; readonly text: string }> = true;
    const out: Goat2ToolOutput = { kind: "command_output", text: "ok", base: 0, rev: 1 };
    const buf: StreamBuffer = { base: 0, text: "ok" };
    expect(assertReadonlyOut).toBe(true);
    expect(assertReadonlyBuf).toBe(true);
    expect(out.text).toBe(buf.text);
  });
});
