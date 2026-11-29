import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

// Lane P3-V stage 0: a take over is state-free and repeatable, so the demo host keeps no dedupe
// entry for it and answers every call afresh, like the real host.
it("answers each handoff_take_over afresh and keeps no dedupe entry", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const received: HostFrame[] = [];
  host.onFrame((frame) => received.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  const frame = { type: "handoff_take_over", reqId: "r", clientRequestId: "take", threadId: "t-main", requestId: "handoff:1" };
  host.send(frame as ClientFrame);
  host.send({ ...frame, reqId: "r2" } as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 5));
  const results = received.filter((f) => f.type === "command_result") as Array<Extract<HostFrame, { type: "command_result" }>>;
  expect(results.map((r) => [r.reqId, r.ok])).toEqual([["r", false], ["r2", false]]);
  expect(results.every((r) => !r.ok && r.error?.reason === "not_available")).toBe(true);
  expect((host as unknown as { results: Map<string, unknown> }).results.has("take")).toBe(false);
  host.close();
});
