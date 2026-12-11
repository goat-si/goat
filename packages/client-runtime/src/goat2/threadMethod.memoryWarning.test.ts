import { describe, expect, it } from "@effect/vitest";
import { ThreadId } from "@goat2/contracts";
import type { LogLine } from "@goat2/contracts-rs";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import * as NodeV8 from "node:v8";
import * as NodeVm from "node:vm";

import {
  clearDefaultGoat2ThreadCursorStoreForTests,
  MAX_IN_MEMORY_THREAD_LINES,
  subscribeGoat2Thread,
  THREAD_CURSOR_STORE_MAX_ENTRIES,
  trimDefaultGoat2ThreadCursorStore,
} from "./threadMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const AT = "2026-12-04T00:00:00.000Z";
const ANSWER = "I checked the failing suite, rewrote the reducer and pushed the fix. ".repeat(12);

NodeV8.setFlagsFromString("--expose-gc");
const collect = NodeVm.runInNewContext("gc") as () => void;
const heapMb = () => {
  collect();
  collect();
  return process.memoryUsage().heapUsed / 1024 / 1024;
};

function historyLines(threadId: string, count: number): Array<LogLine> {
  const lines: Array<LogLine> = [
    {
      type: "thread.created",
      kind: "human",
      title: `Thread ${threadId}`,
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
    } as LogLine,
  ];
  for (let seq = 2; seq <= count; seq += 1) {
    lines.push({
      type: "item.completed",
      runId: `run-${Math.floor(seq / 20)}`,
      item: {
        id: `answer-${seq}`,
        threadId,
        runId: `run-${Math.floor(seq / 20)}`,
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
        messageId: `answer-${seq}`,
        text: `${seq}: ${ANSWER}`,
        streaming: false,
      },
      engineLocator: null,
      v: 1,
      seq,
      at: AT,
    } as LogLine);
  }
  return lines;
}

describe("PERF-P1-06 thread history eviction on a memory warning", () => {
  it("drops the cached history of every thread no longer on screen and keeps the open one", async () => {
    clearDefaultGoat2ThreadCursorStoreForTests();
    const threadIds = Array.from({ length: THREAD_CURSOR_STORE_MAX_ENTRIES }, (_, n) => `t-${n}`);
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => [
          ...historyLines(frame.threadId, MAX_IN_MEMORY_THREAD_LINES).map((line) => ({
            type: "thread_event" as const,
            threadId: frame.threadId,
            line,
          })),
          { type: "thread_caught_up", threadId: frame.threadId, cursor: { epoch: "ep", seq: MAX_IN_MEMORY_THREAD_LINES } },
        ],
      },
    });
    const empty = heapMb();
    const report = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          // The user opened 24 threads one after another; only the last one is still on screen.
          for (const threadId of threadIds.slice(0, -1)) {
            yield* Stream.runDrain(Stream.take(subscribeGoat2Thread(wire, { threadId: ThreadId.make(threadId) }), 1));
          }
          const open = threadIds.at(-1)!;
          const opened = yield* Deferred.make<void>();
          const live = yield* Stream.runForEach(subscribeGoat2Thread(wire, { threadId: ThreadId.make(open) }), () =>
            Deferred.succeed(opened, undefined),
          ).pipe(Effect.forkScoped);
          yield* Deferred.await(opened);

          const beforeWarning = heapMb();
          const dropped = trimDefaultGoat2ThreadCursorStore();
          const afterWarning = heapMb();
          yield* Fiber.interrupt(live);
          return { beforeWarning, afterWarning, dropped };
        }),
      ),
    );
    const retainedBefore = report.beforeWarning - empty;
    const retainedAfter = report.afterWarning - empty;
    console.log(
      "PERF-P1-06 thread history heap",
      JSON.stringify({
        threads: threadIds.length,
        linesPerThread: MAX_IN_MEMORY_THREAD_LINES,
        retainedBeforeWarningMb: Number(retainedBefore.toFixed(1)),
        retainedAfterWarningMb: Number(retainedAfter.toFixed(1)),
        droppedThreads: report.dropped,
      }),
    );
    expect(report.dropped).toBe(threadIds.length - 1);
    expect(retainedAfter).toBeLessThan(retainedBefore / 4);
  });
});

