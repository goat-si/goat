import { describe, expect, it } from "@effect/vitest";
import { ThreadId } from "@goat2/contracts";
import type { LogLine, ReplayGap } from "@goat2/contracts-rs";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";

import {
  backfillGoat2ReplayGap,
  clearDefaultGoat2ThreadCursorStoreForTests,
  loadEarlierGoat2ThreadHistory,
  subscribeGoat2Thread,
} from "./threadMethod.ts";
import {
  applyHistoryBackfill,
  applyThreadCaughtUp,
  applyThreadEvents,
  earlierHistoryBeforeSeq,
  emptyThreadState,
  hasEarlierThreadHistory,
} from "./threadProjection.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const AT = "2026-12-20T10:00:00.000Z";
const THREAD = "thr-gap-1";

function createdLine(threadId: string): LogLine {
  return {
    type: "thread.created",
    kind: "human",
    title: "Replay Gap Thread",
    projectId: "proj-1",
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    followUpMode: "steer",
    v: 1,
    seq: 1,
    at: AT,
  } as LogLine;
}

function answerLine(threadId: string, seq: number): LogLine {
  return {
    type: "item.completed",
    runId: "run-1",
    item: {
      id: `msg-${seq}`,
      threadId,
      runId: "run-1",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: seq,
      status: "completed",
      title: null,
      startedAt: AT,
      completedAt: AT,
      updatedAt: AT,
      type: "assistant_message",
      messageId: `msg-${seq}`,
      text: `Event #${seq}`,
      streaming: false,
    },
    engineLocator: null,
    v: 1,
    seq,
    at: AT,
  } as LogLine;
}

function buildLog(threadId: string, maxSeq: number): ReadonlyArray<LogLine> {
  const out: LogLine[] = [createdLine(threadId)];
  for (let seq = 2; seq <= maxSeq; seq += 1) {
    out.push(answerLine(threadId, seq));
  }
  return out;
}

describe("WS replayGap latest-first & bounded historyBackfill", () => {
  it("applies latest window with replayGap and fills the gap deterministically without duplicates or sequence inversions", async () => {
    const fullLog = buildLog(THREAD, 20);
    // Client held baseline 1..=4 before disconnect; reconnect delivers latest 17..=20 + replayGap 5..=16.
    let state = emptyThreadState(THREAD);
    state = applyThreadEvents(state, THREAD, fullLog.slice(0, 4));
    state = applyThreadEvents(state, THREAD, fullLog.slice(16, 20));
    const initialGap: ReplayGap = {
      fromSeq: 5,
      toSeq: 16,
      omittedCount: 12,
      cursor: { epoch: "ep-1", seq: 16 },
    };
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "sub-1",
      threadId: THREAD,
      cursor: { epoch: "ep-1", seq: 20 },
      replayGap: initialGap,
    });

    // Latest events arrived first; gap is exposed as loadable earlier history even though seq 1 is held.
    expect(state.lines.at(-1)?.seq).toBe(20);
    expect(state.lines[0]?.seq).toBe(1);
    expect(hasEarlierThreadHistory(state)).toBe(true);
    expect(earlierHistoryBeforeSeq(state)).toBe(17);
    expect(state.replayGap).toEqual(initialGap);

    const requests: Array<{ fromSeq: number; beforeSeq: number; limit: number }> = [];
    const host = makeHostDouble({
      read: (frame) => {
        if (frame.type !== "history_backfill") return undefined;
        requests.push({ fromSeq: frame.fromSeq, beforeSeq: frame.beforeSeq, limit: frame.limit });
        const inRange = fullLog.filter((l) => l.seq >= frame.fromSeq && l.seq < frame.beforeSeq);
        const slice = inRange.slice(-frame.limit);
        const earliest = slice[0]?.seq;
        const hasMore = earliest !== undefined && inRange.length > slice.length && earliest > frame.fromSeq;
        return {
          type: "history_backfill",
          reqId: frame.reqId,
          threadId: frame.threadId,
          lines: slice,
          hasMore,
          ...(hasMore && earliest !== undefined ? { nextBeforeSeq: earliest } : {}),
        };
      },
    });

    const finalState = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          let cur = state;
          let rounds = 0;
          while (cur.replayGap != null) {
            rounds += 1;
            expect(rounds).toBeLessThanOrEqual(5);
            const res = yield* backfillGoat2ReplayGap(wire, cur, { limit: 4 });
            cur = res.state;
            // Strictly ascending with zero duplicates after every single slice.
            const seqs = cur.lines.map((l) => l.seq);
            expect(seqs.every((s, idx) => idx === 0 || s > seqs[idx - 1]!)).toBe(true);
          }
          return cur;
        }),
      ),
    );

    expect(requests).toEqual([
      { fromSeq: 5, beforeSeq: 17, limit: 4 },
      { fromSeq: 5, beforeSeq: 13, limit: 4 },
      { fromSeq: 5, beforeSeq: 9, limit: 4 },
    ]);
    expect(finalState.replayGap).toBeNull();
    expect(finalState.lines.map((l) => l.seq)).toEqual(Array.from({ length: 20 }, (_, i) => i + 1));

    // Re-applying an overlapping/out-of-order slice produces zero duplicates and zero inversions.
    const dupState = applyHistoryBackfill(finalState, {
      type: "history_backfill",
      reqId: "dup-1",
      threadId: THREAD,
      lines: [fullLog[11]!, fullLog[9]!, fullLog[10]!],
      hasMore: false,
    });
    expect(dupState.lines.map((l) => l.seq)).toEqual(Array.from({ length: 20 }, (_, i) => i + 1));
  });

  it("loads replayGap via loadEarlierGoat2ThreadHistory on a live subscription and falls back to read_page on older hosts", async () => {
    clearDefaultGoat2ThreadCursorStoreForTests();
    const fullLog = buildLog(THREAD, 12);
    const seenTypes: string[] = [];

    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => [
          ...fullLog.slice(0, 3).map((line) => ({ type: "thread_event" as const, threadId: frame.threadId, line })),
          ...fullLog.slice(9, 12).map((line) => ({ type: "thread_event" as const, threadId: frame.threadId, line })),
          {
            type: "thread_caught_up",
            threadId: frame.threadId,
            cursor: { epoch: "ep-1", seq: 12 },
            replayGap: { fromSeq: 4, toSeq: 9, omittedCount: 6, cursor: { epoch: "ep-1", seq: 9 } },
          },
        ],
      },
      read: (frame) => {
        if (frame.type === "history_backfill") {
          seenTypes.push(frame.type);
          // Simulate an older host rejecting unknown frame `history_backfill` with bad_frame.
          return {
            type: "error",
            reqId: frame.reqId,
            code: "bad_frame",
            message: "unknown frame type",
          };
        }
        if (frame.type === "read_page") {
          seenTypes.push(frame.type);
          const slice = fullLog.filter((l) => l.seq >= 4 && l.seq < frame.before);
          return {
            type: "page",
            reqId: frame.reqId,
            threadId: frame.threadId,
            lines: slice,
            hasMore: false,
          };
        }
        return undefined;
      },
    });

    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const ready = yield* Deferred.make<void>();
          const secondReady = yield* Deferred.make<void>();
          let snapshots = 0;
          let latestMessageCount = 0;
          const fiber = yield* Stream.runForEach(
            subscribeGoat2Thread(wire, { threadId: ThreadId.make(THREAD) }),
            (item) => {
              if (item.kind === "snapshot") {
                snapshots += 1;
                latestMessageCount = item.projection.messages.length;
                if (snapshots === 1) {
                  return Deferred.succeed(ready, undefined).pipe(Effect.asVoid);
                }
                if (snapshots === 2) {
                  return Deferred.succeed(secondReady, undefined).pipe(Effect.asVoid);
                }
              }
              return Effect.void;
            },
          ).pipe(Effect.forkScoped);

          yield* Deferred.await(ready);
          const loaded = yield* loadEarlierGoat2ThreadHistory(wire, { threadId: THREAD, limit: 20 });
          yield* Deferred.await(secondReady);
          yield* Fiber.interrupt(fiber);
          return { loaded, snapshots, latestMessageCount };
        }),
      ),
    );

    expect(outcome.loaded).toEqual({ _tag: "loaded" });
    expect(seenTypes).toEqual(["history_backfill", "read_page"]);
    expect(outcome.snapshots).toBeGreaterThanOrEqual(2);
    expect(outcome.latestMessageCount).toBe(11);
  });

  it("merges consecutive over-budget replayGaps on the same epoch and fills all missed lines without orphaning earlier gaps", async () => {
    const fullLog = buildLog(THREAD, 30);
    // Client held 1..=4; 1st over-budget reconnect delivers 13..=15 + gap 5..=12;
    // before backfilling, 2nd over-budget reconnect delivers 27..=30 + gap 16..=26.
    let state = emptyThreadState(THREAD);
    state = applyThreadEvents(state, THREAD, fullLog.slice(0, 4));
    state = applyThreadEvents(state, THREAD, fullLog.slice(12, 15));
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "sub-1",
      threadId: THREAD,
      cursor: { epoch: "ep-1", seq: 15 },
      replayGap: { fromSeq: 5, toSeq: 12, omittedCount: 8, cursor: { epoch: "ep-1", seq: 12 } },
    });
    state = applyThreadEvents(state, THREAD, fullLog.slice(26, 30));
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "sub-2",
      threadId: THREAD,
      cursor: { epoch: "ep-1", seq: 30 },
      replayGap: { fromSeq: 16, toSeq: 26, omittedCount: 11, cursor: { epoch: "ep-1", seq: 26 } },
    });

    // Merged gap spans 5..=26 so 5..=12 is never orphaned.
    expect(state.replayGap).toEqual({
      fromSeq: 5,
      toSeq: 26,
      omittedCount: 22,
      cursor: { epoch: "ep-1", seq: 26 },
    });

    const host = makeHostDouble({
      read: (frame) => {
        if (frame.type !== "history_backfill") return undefined;
        const inRange = fullLog.filter((l) => l.seq >= frame.fromSeq && l.seq < frame.beforeSeq);
        const slice = inRange.slice(-frame.limit);
        const earliest = slice[0]?.seq;
        const hasMore = earliest !== undefined && inRange.length > slice.length && earliest > frame.fromSeq;
        return {
          type: "history_backfill",
          reqId: frame.reqId,
          threadId: frame.threadId,
          lines: slice,
          hasMore,
          ...(hasMore && earliest !== undefined ? { nextBeforeSeq: earliest } : {}),
        };
      },
    });

    const filled = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          let cur = state;
          let rounds = 0;
          while (cur.replayGap != null) {
            rounds += 1;
            expect(rounds).toBeLessThanOrEqual(8);
            const res = yield* backfillGoat2ReplayGap(wire, cur, { limit: 6 });
            cur = res.state;
          }
          return cur;
        }),
      ),
    );

    expect(filled.replayGap).toBeNull();
    expect(filled.lines.map((l) => l.seq)).toEqual(Array.from({ length: 30 }, (_, i) => i + 1));
  });
});
