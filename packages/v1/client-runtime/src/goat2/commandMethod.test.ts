import { describe, it, expect } from "@effect/vitest";
import { Effect, Fiber } from "effect";
import type { OrchestrationV2Command } from "@goat/contracts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";
import { dispatchGoat2Command, isGoat2OutcomeUnknown } from "./commandMethod.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
const command = (c: Record<string, unknown>) => ({ commandId: "id", threadId: "t", ...c }) as OrchestrationV2Command;
const scoped = <A, E>(host: ReturnType<typeof makeHostDouble>, f: (w: Wire) => Effect.Effect<A, E>) => Effect.runPromise(Effect.scoped(Effect.gen(function*() { const wire = yield* makeGoat2Wire(host.socket); return yield* f(wire); })));
const cases: [Record<string, unknown>, Record<string, unknown>][] = [
  [{ type: "message.dispatch", text: "hi", attachments: [], dispatchMode: {type: "queue_after_active"} }, {type: "send_input", threadId: "t", text: "hi", mode: "followup"}],
  [{ type: "message.dispatch", text: "hi", attachments: [], dispatchMode: {type: "steer_active"} }, {type: "send_input", threadId: "t", text: "hi", mode: "steer"}],
  [{ type: "message.dispatch", text: "hi", attachments: [], dispatchMode: {type: "restart_active"} }, {type: "send_input", threadId: "t", text: "hi", mode: "interrupt"}],
  ...(["accept", "acceptForSession", "acceptAlways", "decline", "cancel"] as const).map(decision => [{ type: "runtime-request.respond", requestId: "r", decision }, {type: "resolve_request", threadId: "t", requestId: "r", outcome: decision}] as [Record<string, unknown>, Record<string, unknown>]),
  [{ type: "runtime-request.respond", requestId: "r", answers: { q: "x" } }, {type: "resolve_request", threadId: "t", requestId: "r", outcome: "answered", answers: { q: "x" }}],
  ...([ ["thread.stop", "stop_thread"], ["run.interrupt", "stop_thread"], ["thread.unpin", "unpin_thread"], ["thread.unsettle", "unsettle_thread"], ["thread.unsnooze", "unsnooze_thread"], ["queue.resume", "resume_queue"] ] as const).map(([a,b]) => [{type:a}, {type:b, threadId:"t"}] as [Record<string,unknown>, Record<string,unknown>]),
  [{type:"thread.archive"}, {type:"archive_thread", threadId:"t", archived:true}],
  [{type:"thread.unarchive"}, {type:"archive_thread", threadId:"t", archived:false}],
  [{type:"thread.metadata.update", title:"Name"}, {type:"rename_thread", threadId:"t", title:"Name"}],
  [{type:"thread.pin", orderKey:"a"}, {type:"pin_thread", threadId:"t", orderKey:"a"}],
  [{type:"thread.pin.reorder", orderKey:"b"}, {type:"reorder_pinned_thread", threadId:"t", orderKey:"b"}],
  [{type:"thread.settle", expectedLatestRunId:"r"}, {type:"settle_thread", threadId:"t", expectedLatestRunId:"r"}],
  [{type:"thread.snooze", snoozedUntil:"tomorrow"}, {type:"snooze_thread", threadId:"t", snoozedUntil:"tomorrow"}],
  [{type:"thread.auto-settle.set", enabled:true}, {type:"set_auto_settle", threadId:"t", enabled:true}],
  [{type:"thread.runtime-mode.set", runtimeMode:"auto"}, {type:"change_thread", threadId:"t", runtimeMode:"auto"}],
  [{type:"thread.model-selection.set", modelSelection:{instanceId:"p",model:"m"}}, {type:"change_thread", threadId:"t", modelSelection:{instanceId:"p",model:"m"}}],
  [{type:"provider.switch", modelSelection:{instanceId:"p",model:"m"}}, {type:"change_thread", threadId:"t", modelSelection:{instanceId:"p",model:"m"}}],
  [{type:"queued-run.edit",runId:"goat2-queued-input:q",text:"x"}, {type:"edit_queued",threadId:"t",inputId:"q",text:"x"}],
  [{type:"queued-run.cancel",runId:"goat2-queued-input:q"}, {type:"cancel_queued",threadId:"t",inputId:"q"}],
  [{type:"queued-message.promote-to-steer",queuedRunId:"goat2-queued-input:q"}, {type:"promote_to_steer",threadId:"t",inputId:"q"}],
];
describe("GOAT 2 command adapter", () => {
  it.each(cases)("maps %o", async (input, expected) => {
    const host = makeHostDouble();
    expect(await scoped(host, w => dispatchGoat2Command(w, command(input)))).toEqual({sequence:0});
    const {reqId, clientRequestId, ...body} = host.sent[0] as any;
    expect(reqId).toBeTruthy(); expect(clientRequestId).toBe("id"); expect(body).toEqual(expected);
  });
  it("replays the same id and surfaces idempotency conflicts", async () => {
    const host = makeHostDouble();
    const r = await scoped(host, w => Effect.gen(function*() {
      const a = yield* dispatchGoat2Command(w, command({type:"thread.metadata.update",title:"a"}));
      const b = yield* dispatchGoat2Command(w, command({type:"thread.metadata.update",title:"a"}));
      const error = yield* Effect.flip(dispatchGoat2Command(w, command({type:"thread.metadata.update",title:"b"})));
      return {a,b,error};
    }));
    expect(r.a).toEqual(r.b); expect(r.error).toMatchObject({message:"Different arguments", cause:{reason:"idempotency_conflict"}});
  });
  it("reports unknown without resending", async () => {
    const host = makeHostDouble({command: () => undefined});
    const error = await scoped(host, w => Effect.gen(function*() { yield* w.hello; const f = yield* Effect.forkChild(Effect.flip(dispatchGoat2Command(w, command({type:"thread.stop"})))); yield* Effect.yieldNow; host.drop(); return yield* Fiber.join(f); }));
    expect(isGoat2OutcomeUnknown(error)).toBe(true); expect(host.sent).toHaveLength(1);
  });
  it("refuses unsupported and folder project commands", async () => {
    const host = makeHostDouble();
    const errors = await scoped(host, w => Effect.all([Effect.flip(dispatchGoat2Command(w, command({type:"thread.visit"}))), Effect.flip(dispatchGoat2Command(w, command({type:"thread.create",projectId:"goat2-folder:/tmp"})))]));
    expect(errors[0].message).toContain("thread.visit is not on GOAT 2 yet"); expect(errors[1].message).toContain("folder"); expect(host.sent).toHaveLength(0);
  });
});
