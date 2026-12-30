import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { FakeProviders, demoProviderEntries } from "./fakeProviders.ts";
import { openCommandHost, recordHost } from "./__tests__/fakeHostFixtures.ts";
import { tick } from "./client.test-utils.ts";

it("projects mode from start and change commands and defaults a fresh side chat", async () => {
  const { host, command } = await openCommandHost(
    { planModeEnabled: true },
    { ...demoWorld(), providers: new FakeProviders(demoProviderEntries("2026-01-01T00:00:00Z")) },
  );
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

it("by default refuses Plan from any client, accepts default or omitted modes and loads a saved plan thread as default", async () => {
  const world = demoWorld();
  world.threads["t-copy"]!.card = { ...world.threads["t-copy"]!.card, interactionMode: "plan", engine: { ...world.threads["t-copy"]!.card.engine, interactionMode: "plan" } };
  const host = new FakeHost(world);
  expect(host.world.threads["t-copy"]!.card.interactionMode).toBe("default");
  expect(host.world.threads["t-copy"]!.card.engine.interactionMode).toBe("default");
  const { frames, send } = recordHost(host);
  await tick();
  for (const [i, body] of ([
    { type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" }, interactionMode: "default" },
    { type: "change_thread", threadId: "t-copy", interactionMode: "plan" },
    { type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" } },
    { type: "start_thread", kind: "user", modelSelection: { instanceId: "codex", model: "test" }, interactionMode: "plan" },
    { type: "change_thread", threadId: "t-copy", interactionMode: "default" },
  ] as const).entries()) {
    send(`r${i}`, body, `c${i}`);
    await tick();
  }
  const results = frames.filter((f) => f.type === "command_result");
  expect(results.map((r) => r.ok)).toEqual([true, false, true, false, true]);
  expect(results[1]?.error?.reason).toBe("not_allowed");
  expect(results[3]?.error?.reason).toBe("not_allowed");
  expect(host.world.threads[results[0]!.value!.threadId!]!.card.interactionMode).toBe("default");
  expect(host.world.threads["t-copy"]!.card.interactionMode).toBe("default");
  host.close();
});
