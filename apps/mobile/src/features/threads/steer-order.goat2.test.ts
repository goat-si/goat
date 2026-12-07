import { ThreadId, type OrchestrationV2ThreadProjection, type OrchestrationV2ThreadStreamItem } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";

import { applyOrchestrationV2ProjectionEvent } from "../../../../../packages/v1/client-runtime/src/state/orchestrationV2Projection";
import { subscribeGoat2Thread } from "../../../../../packages/v1/client-runtime/src/goat2/threadMethod";
import { makeHostDouble } from "../../../../../packages/v1/client-runtime/src/goat2/testing/hostDouble";
import { makeGoat2Wire } from "../../../../../packages/v1/client-runtime/src/goat2/wire";
import { buildThreadFeed } from "../../lib/threadActivity";

// Owner report 2026-12-07 (lane ST), the phone: a steer sent while a turn runs shows below everything already on screen
// (the answer streaming then included), every row the agent produces after it shows below it live, the answer in flight
// stays above it whole, and nothing jumps when the host logs it. Drives the phone's real path end to end: the GOAT 2
// subscription over a host double, each stream item folded the way the mobile store folds it, and the feed the thread
// screen draws (buildThreadFeed), read in order.
const AT = "2026-12-07T11:33:00.000Z";
const T = "t-steer-phone-feed";
const TID = ThreadId.make(T);
type Line = Record<string, unknown>;
// Engine ordinals count per turn (goat2-engine-codex OwnedTurn.ordinal).
const ORDINALS: Record<string, number> = { "rs-1": 0, "m-1": 1, "rs-2": 2, "cmd-1": 3, "m-2": 4, "m-3": 0 };
const turnItem = (id: string, type: string, extra: Record<string, unknown>, runId = "run-1", status = "completed") => ({
  id, threadId: T, runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal: ORDINALS[id] ?? 0, status, title: null, startedAt: AT, completedAt: status === "completed" ? AT : null, updatedAt: AT, type, ...extra,
});

const MARKERS = ["Start the work", "Early thought", "Answer before", "STEER", "Late thought", "lateprobe", "Answer after", "Next turn answer"];
/** The markers in the order the phone's feed shows them. */
function feedOrder(projection: OrchestrationV2ThreadProjection | null): string[] {
  if (projection === null) return [];
  const text = buildThreadFeed(projection.visibleTurnItems).map((entry) => JSON.stringify(entry)).join("\n");
  return MARKERS.filter((marker) => text.includes(marker)).sort((a, b) => text.indexOf(a) - text.indexOf(b));
}

function phone() {
  let seq = 0;
  const line = (body: Line) => ({ ...body, v: 1, seq: ++seq, at: AT });
  const host = makeHostDouble({
    subscriptions: {
      subscribe_thread: [
        { type: "thread_event", threadId: T, line: line({ type: "input.accepted", inputId: "i-0", from: { kind: "user" }, mode: "followup", text: "Start the work", clientRequestId: "c-0" }) as never },
        { type: "thread_event", threadId: T, line: line({ type: "run.started", runId: "run-1", inputIds: ["i-0"], generation: 1, engineRef: null }) as never },
        { type: "thread_caught_up", threadId: T, cursor: { epoch: "ep-1", seq: 2 } },
      ],
    },
  });
  return { host, line };
}

const run = <A>(body: (io: {
  readonly ev: (body: Line) => void;
  readonly append: (itemId: string, offset: number, text: string, streamKind?: string) => void;
  readonly started: (item: Record<string, unknown>) => void;
  readonly until: (want: ReadonlyArray<string>, done?: (order: string[]) => boolean) => Effect.Effect<string[]>;
  readonly feedText: () => string;
}) => Effect.Effect<A>) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const { host, line } = phone();
        const wire = yield* makeGoat2Wire(host.socket);
        const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
        const fiber = yield* Effect.forkChild(
          Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }, { textAppendBatchMs: 0 }), (item) => Queue.offer(q, item)),
        );
        let projection: OrchestrationV2ThreadProjection | null = null;
        // Folds stream items until the feed shows every marker in want (and done holds), then returns its order.
        const until = (want: ReadonlyArray<string>, done: (order: string[]) => boolean = () => true) =>
          Effect.gen(function* () {
            while (!(want.every((marker) => feedOrder(projection).includes(marker)) && done(feedOrder(projection)))) {
              const item = yield* Queue.take(q);
              if (item.kind === "snapshot") projection = item.projection;
              else if (item.kind === "event") projection = applyOrchestrationV2ProjectionEvent(projection, item.event);
            }
            return feedOrder(projection);
          });
        yield* until(["Start the work"]);
        const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
        if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");
        const result = yield* body({
          ev: (b) => host.push({ type: "thread_event", subId: sub.subId, threadId: T, line: line(b) }),
          append: (itemId, offset, text, streamKind) =>
            host.push({ type: "text_append", subId: sub.subId, threadId: T, itemId, offset, text, ...(streamKind ? { streamKind } : {}) }),
          started: (item) => host.push({ type: "item_started", subId: sub.subId, threadId: T, item }),
          until,
          feedText: () => (projection === null ? "" : buildThreadFeed(projection.visibleTurnItems).map((entry) => JSON.stringify(entry)).join("\n")),
        });
        yield* Fiber.interrupt(fiber);
        return result;
      }).pipe(Effect.timeout("10 seconds")),
    ),
  );

describe("phone feed: a steer lands at the bottom and the work after it shows below it", () => {
  it("through accepted, steering and delivered, with the answer in flight finishing after it", async () => {
    await run(({ ev, append, started, until }) =>
      Effect.gen(function* () {
        ev({ type: "item.completed", runId: "run-1", item: turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }), engineLocator: null });
        append("m-1", 0, "Answer before the steer");
        expect(yield* until(["Early thought", "Answer before"])).toEqual(["Start the work", "Early thought", "Answer before"]);

        // The host took the steer; its input.steering line comes a durable write later. It shows at once, at the bottom.
        ev({ type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER from the phone", clientRequestId: "c-s" });
        expect(yield* until(["STEER"])).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);
        ev({ type: "input.steering", inputId: "i-s", runId: "run-1" });
        append("rs-2", 0, "Late", "reasoning_text");
        expect(yield* until(["STEER"], (order) => order.length === 4)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);

        append("rs-2", 4, " thought", "reasoning_text");
        expect(yield* until(["Late thought"])).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);

        ev({ type: "input.delivered", inputId: "i-s", runId: "run-1", as: "steer", outcome: "accepted" });
        started(turnItem("cmd-1", "command_execution", { input: "lateprobe --once" }, "run-1", "running"));
        // A tool started after the steer shows below it (among the other new rows it keeps the engine's order).
        const withTool = yield* until(["lateprobe"]);
        expect(withTool.slice(0, 4)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);
        expect(withTool.slice(4).sort()).toEqual(["Late thought", "lateprobe"]);

        append("m-1", 23, " and its last words");
        ev({ type: "item.completed", runId: "run-1", item: turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer and its last words", streaming: false }), engineLocator: null });
        ev({ type: "item.completed", runId: "run-1", item: turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }), engineLocator: null });
        append("m-2", 0, "Answer after the steer");
        const done = yield* until(["Answer after"]);
        expect(done.slice(0, 4)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);
        expect(done.slice(4).sort()).toEqual(["Answer after", "Late thought", "lateprobe"]);
      }),
    );
  });

  it("a followup sent while a run goes on starts the next turn below that run", async () => {
    await run(({ ev, append, until, feedText }) =>
      Effect.gen(function* () {
        append("m-1", 0, "Answer before the steer");
        yield* until(["Answer before"]);
        ev({ type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "followup", text: "STEER as a followup", clientRequestId: "c-s" });
        // A followup waits for the next turn: the feed leaves it out until that turn starts.
        append("m-1", 23, " still going");
        expect(yield* until(["Answer before"], () => feedText().includes("still going"))).toEqual(["Start the work", "Answer before"]);
        ev({ type: "item.completed", runId: "run-1", item: turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer", streaming: false }), engineLocator: null });
        ev({ type: "run.finished", runId: "run-1", outcome: "completed" });
        ev({ type: "run.started", runId: "run-2", inputIds: ["i-s"], generation: 1, engineRef: null });
        ev({ type: "item.completed", runId: "run-2", item: turnItem("m-3", "assistant_message", { messageId: "m-3", text: "Next turn answer", streaming: false }, "run-2"), engineLocator: null });
        expect(yield* until(["STEER", "Next turn answer"])).toEqual(["Start the work", "Answer before", "STEER", "Next turn answer"]);
      }),
    );
  });

  it("a steer the engine declines waits for the next turn and starts it below the turn it missed", async () => {
    await run(({ ev, append, until }) =>
      Effect.gen(function* () {
        append("m-1", 0, "Answer before the steer");
        yield* until(["Answer before"]);
        ev({ type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER declined", clientRequestId: "c-s" });
        ev({ type: "input.steering", inputId: "i-s", runId: "run-1" });
        expect(yield* until(["STEER"])).toEqual(["Start the work", "Answer before", "STEER"]);
        ev({ type: "input.delivered", inputId: "i-s", runId: "run-1", as: "steer", outcome: "declined" });
        // Declined, it waits for the next turn as a followup: out of this turn.
        expect(yield* until(["Answer before"], (order) => !order.includes("STEER"))).toEqual(["Start the work", "Answer before"]);
        ev({ type: "item.completed", runId: "run-1", item: turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer", streaming: false }), engineLocator: null });
        ev({ type: "run.finished", runId: "run-1", outcome: "completed" });
        ev({ type: "run.started", runId: "run-2", inputIds: ["i-s"], generation: 1, engineRef: null });
        ev({ type: "item.completed", runId: "run-2", item: turnItem("m-3", "assistant_message", { messageId: "m-3", text: "Next turn answer", streaming: false }, "run-2"), engineLocator: null });
        expect(yield* until(["STEER", "Next turn answer"])).toEqual(["Start the work", "Answer before", "STEER", "Next turn answer"]);
      }),
    );
  });
});
