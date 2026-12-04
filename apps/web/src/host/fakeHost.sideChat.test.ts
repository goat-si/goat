// The demo host's side chats follow goat2-host (core/commands.rs start_thread, archive_thread): the side chat e2e and the
// prototype rely on it (P3-T wp5b).
import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, CommandResult, HostFrame } from "./wire.ts";

async function setup(now?: () => string) {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000, ...(now ? { now } : {}) });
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
  return { host, command };
}

it("starts a side chat with the main thread's engine settings and refuses one under an archived main thread", async () => {
  const { host, command } = await setup();
  const main = host.world.threads["t-copy"]!.card;
  const started = await command({ type: "start_thread", kind: "user", sideChatOf: main.id });
  expect(started.ok).toBe(true);
  const side = host.world.threads[started.value!.threadId!]!.card;
  expect(side.sideChatOf).toBe(main.id);
  expect(side.title).toBe(`Side chat: ${main.title}`);
  expect(side.engine).toEqual({ ...main.engine, interactionMode: "default" });
  expect((await command({ type: "start_thread", kind: "user", sideChatOf: side.id })).error?.reason).toBe("not_allowed");

  expect((await command({ type: "archive_thread", threadId: main.id, archived: true })).ok).toBe(true);
  expect((await command({ type: "start_thread", kind: "user", sideChatOf: main.id })).error?.reason).toBe("not_allowed");
});

it("archives a main thread's live side chats with it and releases only those on unarchive", async () => {
  const { host, command } = await setup();
  const mainId = "t-copy";
  const cascaded = (await command({ type: "start_thread", kind: "user", sideChatOf: mainId })).value!.threadId!;
  const cleared = (await command({ type: "start_thread", kind: "user", sideChatOf: mainId })).value!.threadId!;
  // "Start a new side chat" archives the side chat alone.
  await command({ type: "archive_thread", threadId: cleared, archived: true });
  expect(host.world.threads[mainId]!.card.archivedAt).toBeNull();
  const clearedAt = host.world.threads[cleared]!.card.archivedAt;
  expect(clearedAt).not.toBeNull();

  await command({ type: "archive_thread", threadId: mainId, archived: true });
  expect(host.world.threads[cascaded]!.card.archivedAt).toBe(host.world.threads[mainId]!.card.archivedAt);
  await command({ type: "archive_thread", threadId: mainId, archived: false });
  expect(host.world.threads[mainId]!.card.archivedAt).toBeNull();
  expect(host.world.threads[cascaded]!.card.archivedAt).toBeNull();
  expect(host.world.threads[cleared]!.card.archivedAt).toBe(clearedAt);
});

it("keeps a side chat archived on its own in the same millisecond as its main thread when the main thread is unarchived", async () => {
  const { host, command } = await setup(() => "2026-11-29T07:00:00.000Z");
  const mainId = "t-copy";
  const cascaded = (await command({ type: "start_thread", kind: "user", sideChatOf: mainId })).value!.threadId!;
  const alone = (await command({ type: "start_thread", kind: "user", sideChatOf: mainId })).value!.threadId!;
  await command({ type: "archive_thread", threadId: alone, archived: true });
  await command({ type: "archive_thread", threadId: mainId, archived: true });
  expect(host.world.threads[alone]!.card.archivedAt).toBe("2026-11-29T07:00:00.000Z");
  expect(host.world.threads[cascaded]!.card.archivedAt).toBe(host.world.threads[mainId]!.card.archivedAt);
  await command({ type: "archive_thread", threadId: mainId, archived: false });
  expect(host.world.threads[cascaded]!.card.archivedAt).toBeNull();
  expect(host.world.threads[alone]!.card.archivedAt).toBe("2026-11-29T07:00:00.000Z");
});

it("gives a cascade a nanosecond stamp even when the clock's stamp has no milliseconds", async () => {
  const { host, command } = await setup(() => "2026-11-29T07:00:00Z");
  const mainId = "t-copy";
  const cascaded = (await command({ type: "start_thread", kind: "user", sideChatOf: mainId })).value!.threadId!;
  const alone = (await command({ type: "start_thread", kind: "user", sideChatOf: mainId })).value!.threadId!;
  await command({ type: "archive_thread", threadId: alone, archived: true });
  await command({ type: "archive_thread", threadId: mainId, archived: true });
  expect(host.world.threads[mainId]!.card.archivedAt).toBe("2026-11-29T07:00:00.000000000Z");
  expect(host.world.threads[cascaded]!.card.archivedAt).toBe("2026-11-29T07:00:00.000000000Z");
  await command({ type: "archive_thread", threadId: mainId, archived: false });
  expect(host.world.threads[cascaded]!.card.archivedAt).toBeNull();
  expect(host.world.threads[alone]!.card.archivedAt).toBe("2026-11-29T07:00:00Z");
});
