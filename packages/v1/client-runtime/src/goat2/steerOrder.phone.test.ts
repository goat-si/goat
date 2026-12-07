import { describe, expect, it } from "@effect/vitest";
import { ThreadId, type OrchestrationV2ThreadProjection, type OrchestrationV2ThreadStreamItem } from "@goat/contracts";
import type { LogLine } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";

import { applyOrchestrationV2ProjectionEvent } from "../state/orchestrationV2Projection.ts";
import { subscribeGoat2Thread } from "./threadMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

// Owner report 2026-12-07 (lane ST), the phone's side: a steer sent while a turn runs shows below everything already
// on screen (the answer streaming then included) and every row the agent produces after it shows below it, live, with
// no jump when the host logs it. Drives the phone's real path: subscribeGoat2Thread over a host double, each stream item
// folded into the projection the way the mobile store does (snapshots replace it, events go through
// applyOrchestrationV2ProjectionEvent), then reads the rows in order.
const AT = "2026-12-07T11:33:00.000Z";
const T = "t-steer-phone";
const TID = ThreadId.make(T);
let seq = 0;
const line = (body: Record<string, unknown>, at: string = AT): LogLine => ({ ...body, v: 1, seq: ++seq, at }) as LogLine;
// Engine ordinals count per turn (goat2-engine-codex OwnedTurn.ordinal).
const ORDINALS: Record<string, number> = { "rs-1": 0, "m-1": 1, "rs-2": 2, "cmd-1": 3, "m-2": 4 };
const turnItem = (id: string, type: string, extra: Record<string, unknown>, status = "completed") => ({
  id, threadId: T, runId: "run-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal: ORDINALS[id] ?? 0, status, title: null, startedAt: AT, completedAt: status === "completed" ? AT : null, updatedAt: AT, type, ...extra,
});

const MARKERS = ["Start the work", "Early thought", "Answer before", "STEER", "Late thought", "lateprobe", "Answer after"];
function order(projection: OrchestrationV2ThreadProjection | null): string[] {
  if (projection === null) return [];
  const out: string[] = [];
  for (const row of projection.visibleTurnItems) {
    const item = row.item as { readonly text?: unknown; readonly input?: unknown };
    const text = typeof item.text === "string" ? item.text : typeof item.input === "string" ? item.input : "";
    for (const marker of MARKERS) if (text.includes(marker) && !out.includes(marker)) out.push(marker);
  }
  return out;
}

describe("phone: a steer lands at the bottom and the work after it shows below it", () => {
  it.effect("through accepted, steering, delivered and the answer in flight finishing after it", () =>
    Effect.scoped(
      Effect.gen(function* () {
        seq = 0;
        const host = makeHostDouble({
          subscriptions: {
            subscribe_thread: [
              { type: "thread_event", threadId: T, line: line({ type: "input.accepted", inputId: "i-0", from: { kind: "user" }, mode: "followup", text: "Start the work", clientRequestId: "c-0" }) },
              { type: "thread_event", threadId: T, line: line({ type: "run.started", runId: "run-1", inputIds: ["i-0"], generation: 1, engineRef: null }) },
              { type: "thread_caught_up", threadId: T, cursor: { epoch: "ep-1", seq: 2 } },
            ],
          },
        });
        const wire = yield* makeGoat2Wire(host.socket);
        const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
        const fiber = yield* Effect.forkChild(
          Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }, { textAppendBatchMs: 0 }), (item) => Queue.offer(q, item)),
        );
        let projection: OrchestrationV2ThreadProjection | null = null;
        // Folds stream items until the rows show every marker in want (the content arrived), then returns the order.
        const until = (want: ReadonlyArray<string>) =>
          Effect.gen(function* () {
            while (!want.every((marker) => order(projection).includes(marker))) {
              const item = yield* Queue.take(q);
              if (item.kind === "snapshot") projection = item.projection;
              else if (item.kind === "event") projection = applyOrchestrationV2ProjectionEvent(projection, item.event);
            }
            return order(projection);
          });
        yield* until(["Start the work"]);
        const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
        if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");
        const ev = (body: Record<string, unknown>) => host.push({ type: "thread_event", subId: sub.subId, threadId: T, line: line(body) });
        const append = (itemId: string, offset: number, text: string, streamKind?: string) =>
          host.push({ type: "text_append", subId: sub.subId, threadId: T, itemId, offset, text, ...(streamKind ? { streamKind } : {}) });

        ev({ type: "item.completed", runId: "run-1", item: turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }), engineLocator: null });
        append("m-1", 0, "Answer before the steer");
        expect(yield* until(["Early thought", "Answer before"])).toEqual(["Start the work", "Early thought", "Answer before"]);

        ev({ type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER from the phone", clientRequestId: "c-s" });
        ev({ type: "input.steering", inputId: "i-s", runId: "run-1" });
        expect(yield* until(["STEER"])).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);

        append("rs-2", 0, "Late thought", "reasoning_text");
        expect(yield* until(["Late thought"])).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);

        ev({ type: "input.delivered", inputId: "i-s", runId: "run-1", as: "steer", outcome: "accepted" });
        host.push({ type: "item_started", subId: sub.subId, threadId: T, item: turnItem("cmd-1", "command_execution", { input: "lateprobe --once" }, "running") });
        // A tool started after the steer shows below it (its place among the other new rows is the engine's order).
        const withTool = yield* until(["lateprobe"]);
        expect(withTool.slice(0, 4)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);
        expect(withTool.slice(4).sort()).toEqual(["Late thought", "lateprobe"]);

        // The answer in flight finishes after the steer: it stays above it, whole.
        append("m-1", 23, " and its last words");
        ev({ type: "item.completed", runId: "run-1", item: turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer and its last words", streaming: false }), engineLocator: null });
        ev({ type: "item.completed", runId: "run-1", item: turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }), engineLocator: null });
        append("m-2", 0, "Answer after the steer");
        const done = yield* until(["Answer after"]);
        expect(done.slice(0, 4)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);
        expect(done.slice(4).sort()).toEqual(["Answer after", "Late thought", "lateprobe"]);
        yield* Fiber.interrupt(fiber);
      }).pipe(Effect.timeout("10 seconds")),
    ),
  );
});

