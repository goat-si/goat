import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { FakeProviders, demoProviderEntries } from "./fakeProviders.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

it("projects mode from start and change commands and defaults a fresh side chat", async () => {
  const host = new FakeHost({ ...demoWorld(), providers: new FakeProviders(demoProviderEntries("2026-01-01T00:00:00Z")) }, { runStepMs: 60_000, planModeEnabled: true });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 0));
  let n = 0;
  const command = async (body: Record<string, unknown>): Promise<CommandResult> => {
    const reqId = `r${++n}`;
    host.send({ ...body, reqId, clientRequestId: `c${n}` } as unknown as ClientFrame);
    await new Promise((resolve) => setTimeout(resolve, 0));
    return frames.find((f): f is CommandResult => f.type === "command_result" && f.reqId === reqId)!;
  };
  const omitted = await command({ type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" } });
  expect(omitted.ok).toBe(true);
  expect(host.world.threads[omitted.value!.threadId!]!.card.interactionMode).toBe("default");
  const started = await command({ type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" }, interactionMode: "plan" });
  expect(started.ok).toBe(true);
  const id = started.value!.threadId!;
  expect(host.world.threads[id]!.card.interactionMode).toBe("plan");
  const side = await command({ type: "start_thread", kind: "user", sideChatOf: id });
  expect(host.world.threads[side.value!.threadId!]!.card.interactionMode).toBe("default");
  expect((await command({ type: "change_thread", threadId: id, interactionMode: "default" })).ok).toBe(true);
  expect(host.world.threads[id]!.card.interactionMode).toBe("default");
  expect(host.world.threads[id]!.card.engine.interactionMode).toBe("default");
  const remote = await command({ type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" }, machine: { nodeId: "remote", name: "remote" }, interactionMode: "default" });
  expect(remote.ok).toBe(false);
  expect(remote.error?.reason).toBe("not_allowed");
  const unsupported = await command({ type: "start_thread", kind: "user", modelSelection: { instanceId: "claudeAgent", model: "test" }, interactionMode: "plan" });
  expect(unsupported.ok).toBe(false);
  expect(unsupported.error?.message).toBe("the selected provider does not support Plan mode");
  host.close();
});


it("refuses explicit interaction modes when disabled and accepts omitted values", async () => {
  const host = new FakeHost(demoWorld(), { planModeEnabled: false });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 0));
  for (const [i, body] of [
    { type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" }, interactionMode: "default" },
    { type: "change_thread", threadId: "t-copy", interactionMode: "plan" },
    { type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" } },
  ].entries()) {
    host.send({ ...body, reqId: `r${i}`, clientRequestId: `c${i}` } as unknown as ClientFrame);
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  const results = frames.filter((f): f is CommandResult => f.type === "command_result");
  expect(results.map((r) => r.ok)).toEqual([false, false, true]);
  expect(results[0]?.error?.reason).toBe("not_allowed");
  expect(results[1]?.error?.reason).toBe("not_allowed");
  host.close();
});
