import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { FeedRow, RowBatch } from "../../../modules/goat-thread-feed";
import {
  applyRowBatch,
  emptyFeedState,
  type FeedState,
} from "../../../modules/goat-thread-feed/src/reducer.ts";

import { createNativeFeedSender, type NativeBatchResult } from "./threadFeedNativeRowMapper";

const row = (id: string, value: string): FeedRow => ({ id, kind: "assistant", text: { base: 0, value } });

/** A fake native view: batches wait until the test settles them; the reference reducer decides acceptance. */
function fakeView() {
  let state: FeedState = emptyFeedState();
  const pending: Array<{ batch: RowBatch; settle: (result: NativeBatchResult) => void; fail: (error: Error) => void }> = [];
  return {
    sent: [] as Array<RowBatch>,
    get state() {
      return state;
    },
    pending,
    apply(batch: RowBatch): Promise<NativeBatchResult> {
      this.sent.push(batch);
      return new Promise((settle, fail) => pending.push({ batch, settle, fail }));
    },
    /** Settles the oldest batch the way the native view would. */
    settle() {
      const next = pending.shift()!;
      const outcome = applyRowBatch(state, next.batch);
      state = outcome.state;
      next.settle(
        outcome.result.accepted
          ? { accepted: true, revision: outcome.result.revision }
          : { accepted: false, revision: outcome.result.revision, reason: outcome.result.reason, opIndex: outcome.result.opIndex },
      );
    },
  };
}

/** Lets settled batch promises run their continuations (microtasks only). */
async function flush() {
  for (let tick = 0; tick < 5; tick += 1) await Promise.resolve();
}

describe("createNativeFeedSender", () => {
  it("sends one batch at a time and jumps to the newest rows when the batch in flight lands", async () => {
    const view = fakeView();
    const fallbacks: Array<string> = [];
    const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: (reason) => fallbacks.push(reason) });
    sender.submit([row("a", "H")]);
    sender.submit([row("a", "He")]);
    sender.submit([row("a", "Hello")]);
    expect(view.sent).toHaveLength(1);
    view.settle();
    await flush();
    expect(view.sent).toHaveLength(2);
    expect(view.sent[1]!.ops).toEqual([{ op: "appendText", id: "a", lane: "text", offset: 1, text: "ello", base: 0 }]);
    view.settle();
    await flush();
    expect(view.state.rows).toEqual([row("a", "Hello")]);
    expect(fallbacks).toEqual([]);
  });

  it("recovers from a rejected batch with one resetWindow from the native revision", async () => {
    const view = fakeView();
    const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: () => {} });
    sender.submit([row("a", "H")]);
    view.settle();
    await flush();
    // The native side moved on without us (for example a remount kept the old revision): answer a gap.
    view.pending.length = 0;
    sender.submit([row("a", "Hi")]);
    const gap = view.pending.shift()!;
    gap.settle({ accepted: false, revision: 9, reason: "revision_gap", opIndex: -1 });
    await flush();
    const reset = view.sent.at(-1)!;
    expect(reset.fromRevision).toBe(9);
    expect(reset.ops).toEqual([{ op: "resetWindow", rows: [row("a", "Hi")] }]);
  });

  it("falls back to the RN feed after a second rejection, an invalid batch or a native error", async () => {
    for (const scenario of ["twice", "invalid", "throw"] as const) {
      const view = fakeView();
      const fallbacks: Array<string> = [];
      const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: (reason) => fallbacks.push(reason) });
      sender.submit([row("a", "H")]);
      const first = view.pending.shift()!;
      if (scenario === "throw") first.fail(new Error("GoatThreadFeed is not mounted"));
      else first.settle({ accepted: false, revision: 0, reason: scenario === "invalid" ? "invalid" : "offset_mismatch", opIndex: 0 });
      await flush();
      if (scenario === "twice") {
        view.pending.shift()!.settle({ accepted: false, revision: 0, reason: "offset_mismatch", opIndex: 0 });
        await flush();
      }
      expect(fallbacks, scenario).toHaveLength(1);
      const sentBefore = view.sent.length;
      sender.submit([row("a", "Hello")]);
      expect(view.sent.length, scenario + ": nothing sent after falling back").toBe(sentBefore);
    }
  });

  it("ignores a batch that lands after dispose", async () => {
    const view = fakeView();
    const fallbacks: Array<string> = [];
    const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: (reason) => fallbacks.push(reason) });
    sender.submit([row("a", "H")]);
    sender.submit([row("a", "Hi")]);
    sender.dispose();
    view.settle();
    await flush();
    expect(view.sent).toHaveLength(1);
    expect(fallbacks).toEqual([]);
  });

  describe("a batch the native view never answers (#5914)", () => {
    afterEach(() => {
      vi.useRealTimers();
    });

    it("falls back to the RN feed once instead of leaving the feed blank", async () => {
      vi.useFakeTimers();
      const view = fakeView();
      const fallbacks: Array<string> = [];
      const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: (reason) => fallbacks.push(reason), timeoutMs: 1_000 });
      sender.submit([row("a", "H")]);
      vi.advanceTimersByTime(999);
      expect(fallbacks).toEqual([]);
      vi.advanceTimersByTime(1);
      expect(fallbacks).toEqual(["native-timeout"]);
      // A late answer changes nothing and sends nothing more.
      view.settle();
      await flush();
      sender.submit([row("a", "Hello")]);
      expect(fallbacks).toEqual(["native-timeout"]);
      expect(view.sent).toHaveLength(1);
    });

    it("does not fire for batches answered in time or after dispose", async () => {
      vi.useFakeTimers();
      const view = fakeView();
      const fallbacks: Array<string> = [];
      const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: (reason) => fallbacks.push(reason), timeoutMs: 1_000 });
      sender.submit([row("a", "H")]);
      vi.advanceTimersByTime(900);
      view.settle();
      await flush();
      vi.advanceTimersByTime(5_000);
      expect(fallbacks).toEqual([]);
      sender.submit([row("a", "Hi")]);
      sender.dispose();
      vi.advanceTimersByTime(5_000);
      expect(fallbacks).toEqual([]);
    });

    it("gives the view a fresh window when the timer fires late after the app was suspended", async () => {
      vi.useFakeTimers();
      const view = fakeView();
      const fallbacks: Array<string> = [];
      const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: (reason) => fallbacks.push(reason), timeoutMs: 1_000 });
      sender.submit([row("a", "H")]);
      // Suspended for a minute: the clock moves on, the overdue timer fires on resume.
      vi.setSystemTime(Date.now() + 60_000);
      vi.advanceTimersByTime(1_000);
      expect(fallbacks).toEqual([]);
      view.settle();
      await flush();
      expect(view.state.rows).toEqual([row("a", "H")]);
      // In the foreground a batch that stays unanswered still falls back on time.
      sender.submit([row("a", "Hi")]);
      vi.advanceTimersByTime(1_000);
      expect(fallbacks).toEqual(["native-timeout"]);
    });
  });

  it("clears the native rows with an empty resetWindow when the window empties after a rejection", async () => {
    const view = fakeView();
    const sender = createNativeFeedSender({ apply: (batch) => view.apply(batch), onFallback: () => {} });
    sender.submit([row("a", "H")]);
    view.settle();
    await flush();
    sender.submit([]);
    view.pending.shift()!.settle({ accepted: false, revision: 4, reason: "unknown_id", opIndex: 0 });
    await flush();
    expect(view.sent.at(-1)).toEqual({ fromRevision: 4, revision: 5, hasMore: false, ops: [{ op: "resetWindow", rows: [] }] });
  });

  it("reports idsChanged=false for text-only and field-only batches and true for structural batches", async () => {
    const view = fakeView();
    const acceptedEvents: Array<{ readonly len: number; readonly idsChanged: boolean | undefined }> = [];
    const sender = createNativeFeedSender({
      apply: (batch) => view.apply(batch),
      onFallback: () => {},
      onAccepted: (rows, idsChanged) => acceptedEvents.push({ len: rows.length, idsChanged }),
    });
    const r1: FeedRow = { id: "a", kind: "assistant", text: { base: 0, value: "H" }, streaming: true };
    const r2: FeedRow = { id: "a", kind: "assistant", text: { base: 0, value: "Hi" }, streaming: true };
    const r3: FeedRow = { id: "a", kind: "assistant", text: { base: 0, value: "Hi" }, streaming: false };
    const r4: FeedRow = { id: "b", kind: "assistant", text: { base: 0, value: "Next" } };

    sender.submit([r1]);
    view.settle();
    await flush();
    sender.submit([r2]);
    view.settle();
    await flush();
    sender.submit([r3]);
    view.settle();
    await flush();
    sender.submit([r3, r4]);
    view.settle();
    await flush();
    sender.submit([r3]);
    view.settle();
    await flush();

    expect(acceptedEvents).toEqual([
      { len: 1, idsChanged: true },
      { len: 1, idsChanged: false },
      { len: 1, idsChanged: false },
      { len: 2, idsChanged: true },
      { len: 1, idsChanged: true },
    ]);
  });
});
