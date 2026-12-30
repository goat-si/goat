// The demo host's side chats follow goat2-host (core/commands.rs start_thread, archive_thread): the side chat e2e and the
// prototype rely on it (P3-T wp5b).
import { expect, it } from "vitest";
import { openCommandHost } from "./__tests__/fakeHostFixtures.ts";

it("starts a side chat with the main thread's engine settings and refuses one under an archived main thread", async () => {
  const { host, command } = await openCommandHost();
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

async function archivedSideChat(now?: () => string) {
  const { host, command } = await openCommandHost(now ? { now } : {});
  const mainId = "t-copy";
  const start = () => command({ type: "start_thread", kind: "user", sideChatOf: mainId });
  const cascaded = (await start()).value!.threadId!;
  const alone = (await start()).value!.threadId!;
  // "Start a new side chat" archives the side chat alone.
  await command({ type: "archive_thread", threadId: alone, archived: true });
  return { host, command, mainId, cascaded, alone };
}

it("archives a main thread's live side chats with it and releases only those on unarchive", async () => {
  const { host, command, mainId, cascaded, alone } = await archivedSideChat();
  expect(host.world.threads[mainId]!.card.archivedAt).toBeNull();
  const aloneAt = host.world.threads[alone]!.card.archivedAt;
  expect(aloneAt).not.toBeNull();

  await command({ type: "archive_thread", threadId: mainId, archived: true });
  expect(host.world.threads[cascaded]!.card.archivedAt).toBe(host.world.threads[mainId]!.card.archivedAt);
  await command({ type: "archive_thread", threadId: mainId, archived: false });
  expect(host.world.threads[mainId]!.card.archivedAt).toBeNull();
  expect(host.world.threads[cascaded]!.card.archivedAt).toBeNull();
  expect(host.world.threads[alone]!.card.archivedAt).toBe(aloneAt);
});

it("keeps a side chat archived on its own in the same millisecond as its main thread when the main thread is unarchived", async () => {
  const { host, command, mainId, cascaded, alone } = await archivedSideChat(() => "2026-11-29T07:00:00.000Z");
  await command({ type: "archive_thread", threadId: mainId, archived: true });
  expect(host.world.threads[alone]!.card.archivedAt).toBe("2026-11-29T07:00:00.000Z");
  expect(host.world.threads[cascaded]!.card.archivedAt).toBe(host.world.threads[mainId]!.card.archivedAt);
  await command({ type: "archive_thread", threadId: mainId, archived: false });
  expect(host.world.threads[cascaded]!.card.archivedAt).toBeNull();
  expect(host.world.threads[alone]!.card.archivedAt).toBe("2026-11-29T07:00:00.000Z");
});

it("gives a cascade a nanosecond stamp even when the clock's stamp has no milliseconds", async () => {
  const { host, command, mainId, cascaded, alone } = await archivedSideChat(() => "2026-11-29T07:00:00Z");
  await command({ type: "archive_thread", threadId: mainId, archived: true });
  expect(host.world.threads[mainId]!.card.archivedAt).toBe("2026-11-29T07:00:00.000000000Z");
  expect(host.world.threads[cascaded]!.card.archivedAt).toBe("2026-11-29T07:00:00.000000000Z");
  await command({ type: "archive_thread", threadId: mainId, archived: false });
  expect(host.world.threads[cascaded]!.card.archivedAt).toBeNull();
  expect(host.world.threads[alone]!.card.archivedAt).toBe("2026-11-29T07:00:00Z");
});
