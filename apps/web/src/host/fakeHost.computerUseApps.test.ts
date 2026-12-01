import { expect, it, vi } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

it("reserves app reads and reruns them, with conflicts for other threads and writes", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const run = vi.spyOn(host as unknown as { run: (frame: ClientFrame) => unknown }, "run");
  const frames: HostFrame[] = [];
  host.onFrame(frame => frames.push(frame));
  await new Promise(resolve => setTimeout(resolve, 0));
  let n = 0;
  const ask = async (body: object, clientRequestId: string) => {
    const reqId = `r${++n}`;
    host.send({ ...body, reqId, clientRequestId } as ClientFrame);
    await new Promise(resolve => setTimeout(resolve, 0));
    return frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId)!;
  };
  const list = (threadId: string) => ({ type: "list_computer_use_apps", threadId });
  const revoke = { type: "revoke_computer_use_app", threadId: "thread-1", app: "Notes" };
  expect((await ask(list("thread-1"), "read")).error?.reason).toBe("not_available");
  expect((await ask(list("thread-1"), "read")).error?.reason).toBe("not_available");
  expect(run).toHaveBeenCalledTimes(2);
  expect((await ask(list("thread-2"), "read")).error?.reason).toBe("idempotency_conflict");
  expect((await ask(revoke, "read")).error?.reason).toBe("idempotency_conflict");
  expect((await ask(revoke, "write")).error?.reason).toBe("not_available");
  expect((await ask(list("thread-1"), "write")).error?.reason).toBe("idempotency_conflict");
});
