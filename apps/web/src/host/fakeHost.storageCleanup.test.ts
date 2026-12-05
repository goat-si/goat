import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

it("reports cleanup unavailable without inventing an inventory or approval", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 0));
  for (const [i, body] of [
    { type: "storage_cleanup_candidates" },
    { type: "storage_cleanup_request", itemIds: ["item"] },
    { type: "storage_cleanup_execute", approvalToken: "token" },
  ].entries()) {
    host.send({ ...body, reqId: `r${i}`, clientRequestId: "same-key" } as ClientFrame);
    await new Promise((resolve) => setTimeout(resolve, 0));
    const result = frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === `r${i}`);
    expect(result).toMatchObject({ ok: false, error: { reason: "not_available" } });
    expect(result?.value).toBeUndefined();
  }
  host.close();
});
