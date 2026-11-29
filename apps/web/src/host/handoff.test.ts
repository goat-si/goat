import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import { isKnownHandoffTarget, type HandoffTarget } from "@goat2/contracts-rs";

type Result = Extract<HostFrame, { type: "command_result" }>;

// Lane P3-V stage 0: a take over is state-free and repeatable, so the demo host answers every call
// afresh (no replay, rechecked after the request closes), but reserves its clientRequestId so
// another command reusing it conflicts, in either order.
it("answers each handoff_take_over afresh and reserves its key", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const received: HostFrame[] = [];
  host.onFrame((frame) => received.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  const thread = host.world.threads["t-main"]!;
  (host as unknown as { append: (t: unknown, line: object) => void }).append(thread, {
    type: "request.opened", requestId: "handoff:1", runId: null, itemId: null, kind: "handoff",
    summary: "Finish a step in Sign in", origin: "agent",
    handoff: { target: { kind: "browser", tabId: "tab-1" }, title: "Finish a step in Sign in", location: "The agent's browser tab on this environment." },
  });
  const tick = () => new Promise((resolve) => setTimeout(resolve, 5));
  const send = (frame: object) => host.send(frame as ClientFrame);
  const take = { type: "handoff_take_over", reqId: "r1", clientRequestId: "take", threadId: "t-main", requestId: "handoff:1" };
  const unsettle = (reqId: string, clientRequestId: string) => ({ type: "unsettle_thread", reqId, clientRequestId, threadId: "t-main" });
  send(take);
  send({ ...take, reqId: "r2" });
  send(unsettle("r3", "take"));
  send(unsettle("r4", "other-key"));
  send({ ...take, reqId: "r5", clientRequestId: "other-key" });
  send({ type: "resolve_request", reqId: "r6", clientRequestId: "resolve", threadId: "t-main", requestId: "handoff:1", outcome: "accept" });
  await tick();
  send({ ...take, reqId: "r7" });
  await tick();
  const results = new Map((received.filter((f) => f.type === "command_result") as Result[]).map((r) => [r.reqId, r]));
  for (const reqId of ["r1", "r2"]) {
    expect(results.get(reqId)!.error?.reason).toBe("not_available");
    expect(results.get(reqId)!.value?.deduped).toBeUndefined();
  }
  expect(results.get("r3")!.error?.reason).toBe("idempotency_conflict");
  expect(results.get("r4")!.ok).toBe(true);
  expect(results.get("r5")!.error?.reason).toBe("idempotency_conflict");
  expect(results.get("r6")!.ok).toBe(true);
  // Same key after the request closed: checked again, not replayed.
  expect(results.get("r7")!.error?.reason).toBe("request_not_found");
  host.close();
});

it("narrows hand-off targets with isKnownHandoffTarget", () => {
  const known = { kind: "browser", tabId: "tab-1" } as HandoffTarget;
  const desktop = { kind: "desktop", controlId: "control:1" } as HandoffTarget;
  const unknown = JSON.parse('{"kind":"phone","deviceId":"phone-1"}') as HandoffTarget;
  expect([isKnownHandoffTarget(known), isKnownHandoffTarget(desktop), isKnownHandoffTarget(unknown)]).toEqual([true, true, false]);
  expect(JSON.parse(JSON.stringify(unknown))).toEqual({ kind: "phone", deviceId: "phone-1" });
});
