import { expect, it } from "vitest";
import { demoWorld, DEMO_NOW } from "../demoWorld.ts";
import { FakeHost } from "../fakeHost.ts";
import { demoProviderEntries, FakeProviders } from "../fakeProviders.ts";
import type { CommandBody, CommandResult } from "../wire.ts";

it("binds persistence to a live run and consumes its confirmed pause only once", async () => {
  const providers = new FakeProviders(demoProviderEntries(DEMO_NOW.toISOString()));
  const host = new FakeHost({ ...demoWorld(), providers });
  const threadId = "t-copy";
  const thread = host.world.threads[threadId]!;
  let n = 0;
  const command = (body: CommandBody<"change_thread" | "send_input" | "persistence_control" | "stop_thread">) =>
    new Promise<CommandResult>((resolve) => {
      const reqId = `cmd-${++n}`;
      const unsubscribe = host.onFrame((frame) => {
        if (frame.type !== "command_result" || frame.reqId !== reqId) return;
        unsubscribe();
        resolve(frame);
      });
      host.send({ ...body, reqId, clientRequestId: reqId });
    });
  const control = (action: "pause" | "resume", expectedRunId: string) =>
    command({ type: "persistence_control", threadId, action, expectedRunId });
  try {
    await new Promise<void>((resolve) => {
      const unsubscribe = host.onState((state) => {
        if (state !== "open") return;
        unsubscribe();
        resolve();
      });
    });
    const modelSelection = { ...thread.card.engine.modelSelection, options: [{ id: "persistenceMode", value: true }] };
    const enable = () => command({ type: "change_thread", threadId, modelSelection });
    expect((await enable()).ok).toBe(false);
    host.enablePersistenceScene(threadId);
    const descriptor = providers.entries.flatMap((entry) =>
      entry.probe.models.flatMap((model) => model.capabilities?.optionDescriptors?.filter((d) => d.id === "persistenceMode") ?? []));
    expect(descriptor).toStrictEqual([{ type: "boolean", id: "persistenceMode", label: "Persistence mode" }]);
    expect((await enable()).ok).toBe(true);
    expect((await command({ type: "send_input", threadId, text: "Revise the welcome message", mode: "steer" })).ok).toBe(true);
    const first = thread.card.activeRunId!;
    expect(first).toBeTruthy();
    expect((await control("pause", "older-run")).ok).toBe(false);
    expect(thread.card.activeRunId).toBe(first);
    expect((await control("pause", first)).ok).toBe(true);
    expect(thread.card).toMatchObject({ status: "idle", persistencePausedRunId: first, queueHeld: true });
    expect(thread.card.activeRunId).toBeUndefined();
    expect((await control("resume", "older-run")).ok).toBe(false);
    const paused = thread.card;
    thread.card = { ...paused, engineRef: { ...paused.engineRef!, id: "replacement" } };
    expect((await control("resume", first)).ok).toBe(false);
    thread.card = paused;
    expect((await control("resume", first)).ok).toBe(true);
    expect((await control("resume", first)).ok).toBe(false);
    const second = thread.card.activeRunId!;
    expect(second).toBeTruthy();
    expect(second).not.toBe(first);
    expect(thread.card.persistencePausedRunId).toBeUndefined();
    expect(thread.lines.filter((line) => line.type === "run.started")).toHaveLength(2);
    expect((await command({ type: "stop_thread", threadId })).ok).toBe(true);
    expect((await control("resume", second)).ok).toBe(false);
    expect(thread.card.persistencePausedRunId).toBeUndefined();
  } finally {
    host.close();
  }
});
