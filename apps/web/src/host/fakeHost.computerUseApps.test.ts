import { expect, it, vi } from "vitest";
import { recordHost } from "./__tests__/fakeHostFixtures.ts";
import { tick } from "./client.test-utils.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame } from "./wire.ts";

it("reserves app reads and reruns them, with conflicts for other threads and writes", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const run = vi.spyOn(host as unknown as { run: (frame: ClientFrame) => unknown }, "run");
  const { command: ask } = recordHost(host);
  await tick();
  const list = (threadId: string) => ({ type: "list_computer_use_apps" as const, threadId });
  const revoke = { type: "revoke_computer_use_app" as const, threadId: "thread-1", app: "Notes" };
  expect((await ask(list("thread-1"), "read")).error?.reason).toBe("not_available");
  expect((await ask(list("thread-1"), "read")).error?.reason).toBe("not_available");
  expect(run).toHaveBeenCalledTimes(2);
  expect((await ask(list("thread-2"), "read")).error?.reason).toBe("idempotency_conflict");
  expect((await ask(revoke, "read")).error?.reason).toBe("idempotency_conflict");
  expect((await ask(revoke, "write")).error?.reason).toBe("not_available");
  expect((await ask(list("thread-1"), "write")).error?.reason).toBe("idempotency_conflict");
});
