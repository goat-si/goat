import { expect, it } from "@effect/vitest";
import {
  CHANNEL_GATEWAY_WS_METHODS as channels,
  BotId,
  EnvironmentId,
  ThreadId,
  ORCHESTRATION_V2_WS_METHODS as orchestration,
} from "@goat2/contracts";
import { Effect, Fiber, Queue, Stream } from "effect";
import * as TestClock from "effect/testing/TestClock";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { goatBotIngestInput } from "../state/channels.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

const expected = { nodeId: "machine", clusterId: "cluster", generation: "2", rosterRevision: "7" };
const owner = { ...expected, v: 1, phase: "ready", roster: { "a/goat": "mapped", "b/ops": "ops" } };
const main = {
  botId: "mapped", sessionThreadId: "home", role: "main", name: "Hub", purpose: "",
  face: { shape: "circle", color: "#2563EB", goat: true },
  defaultModelSelection: { instanceId: "codex", model: "model" },
};
const member = { ...main, botId: "ops", sessionThreadId: "desk", role: "member", name: "Ops" };
const flush = TestClock.adjust("1 millis");

const setup = Effect.gen(function* () {
  const cards = yield* Queue.unbounded<string>();
  const statuses = yield* Queue.unbounded<string>();
  const host = makeHostDouble({
    command: () => ({ type: "command_result", ok: true, value: { inputId: "accepted" } }),
    subscriptions: {
      subscribe_host_status: [],
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    },
    onSend(frame) {
      if (frame.type === "subscribe_cards") Queue.offerUnsafe(cards, frame.subId);
      if (frame.type === "subscribe_host_status") Queue.offerUnsafe(statuses, frame.subId);
    },
  });
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen",
    nodeId: "transport", noisePub: "key", relays: [], phoneKeyRef: "ref",
  });
  const { client } = yield* makeGoat2RpcSession({
    target, environmentId: target.environmentId, label: target.label, httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws", httpAuthorization: null,
  }, host.socket, { subscribeProvidersOnConnect: false });
  const statusId = yield* Queue.take(statuses);
  const status = (poolOwner: unknown, extra = {}) =>
    host.push({ type: "host_status", subId: statusId, poolOwner, ...extra });
  const sync = yield* Queue.unbounded<void>();
  const changes = yield* Queue.unbounded<number>();
  yield* client[channels.subscribeTaskChanges]({}).pipe(
    Stream.runForEach(item => Queue.offer(changes, item.revision)), Effect.forkScoped,
  );
  yield* Queue.take(changes);
  const open = Effect.gen(function* () {
    const shell = yield* client[orchestration.subscribeShell]({}).pipe(
      Stream.runForEach(item => Effect.sync(() => { if (item.kind === "synchronized") Queue.offerUnsafe(sync, undefined); })),
      Effect.forkScoped,
    );
    const subId = yield* Queue.take(cards);
    const push = (type: string, fields = {}) => host.push({ type, subId, ...fields });
    const bot = (bot: unknown) => push("bot_changed", { bot });
    const caught = () => push("cards_caught_up", { cursor: { epoch: "epoch", cardSeq: 1 } });
    return { shell, push, bot, caught };
  });
  const list = (expectedPoolOwner = expected) =>
    client[channels.listBots]({ expectedPoolOwner, includeDeleted: true }).pipe(Effect.forkScoped);
  return { sync, changed: Queue.take(changes), client, host, open, status, statusId, list, ...yield* open };
});

it.effect("returns the complete direct Hub list while remote cards hold shell, legacy list and status", () =>
  Effect.gen(function* () {
    const { sync, changed, client, host, status, list, bot, caught } = yield* setup;
    status(owner);
    const read = yield* list();
    const legacy = yield* client[channels.listBots]({}).pipe(Effect.forkScoped);
    const auth = yield* client[channels.getBotStatus]({ botId: BotId.make(main.botId), expectedPoolOwner: expected }).pipe(Effect.forkScoped);
    bot(main);
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    bot(member);
    yield* changed;
    yield* flush;
    const readyBeforeCatchup = read.pollUnsafe() !== undefined;
    const send = yield* client[channels.ingest]({
      ...goatBotIngestInput({
        bot: { environmentId: EnvironmentId.make("machine"), threadId: ThreadId.make("home") },
        text: "hello", clientMessageId: "synthetic", receivedAt: "2026-12-14T00:00:00Z",
      }),
      expectedPoolOwner: expected,
    }).pipe(Effect.forkScoped);
    yield* flush;
    expect(send.pollUnsafe()).toBeUndefined();
    expect(host.sent.some(f => f.type === "send_input")).toBe(false);
    expect(yield* Queue.size(sync)).toBe(0);
    expect(legacy.pollUnsafe()).toBeUndefined();
    expect(auth.pollUnsafe()).toBeUndefined();
    expect(host.sent.filter(f => f.type === "subscribe_cards")).toEqual([
      expect.objectContaining({ includeRemote: true }),
    ]);
    expect(host.sent.filter(f => f.type === "subscribe_host_status")).toHaveLength(1);
    expect(host.sent.some(f => f.type === "list_bots")).toBe(false);
    caught();
    yield* Queue.take(sync);
    expect((yield* Fiber.join(legacy)).bots).toHaveLength(2);
    expect((yield* Fiber.join(auth)).bot?.threadId).toBe("home");
    expect((yield* Fiber.join(read)).bots.map(b => b.botId)).toEqual(["mapped", "ops"]);
    yield* Fiber.join(send);
    expect(host.sent.filter(f => f.type === "send_input")).toEqual([
      expect.objectContaining({ expectedPoolOwner: expected, threadId: "home" }),
    ]);
    expect(readyBeforeCatchup).toBe(true);
  }));

for (const [label, profile] of Object.entries({
  "wrong physical ID": { ...member, botId: "other" },
  "archived member": { ...member, archivedAt: "2026-12-01T00:00:00Z" },
  "unknown role": { ...member, role: "guest" },
  "second main": { ...member, role: "main" },
  "malformed profile": { ...member, face: null },
  "duplicate thread": { ...member, sessionThreadId: main.sessionThreadId },
  "remote session": { ...member, sessionThreadId: "goat2-remote:peer:desk" },
  "remote tab": { ...member, chatTabs: [{ threadId: "goat2-remote:peer:desk" }] },
})) {
  it.effect("withholds the list for a " + label, () => Effect.gen(function* () {
    const { status, list, bot, changed } = yield* setup;
    status(owner);
    bot(main);
    bot(profile);
    yield* changed;
    yield* changed;
    const read = yield* list();
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
  }));
}

it.effect("an interrupted shell cannot fill its successor's missing profile", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, shell, open } = yield* setup;
    status(owner);
    bot(main);
    yield* changed;
    const interrupted = yield* list();
    yield* flush;
    yield* Fiber.interrupt(shell);
    expect((yield* Fiber.await(interrupted))._tag).toBe("Failure");
    const next = yield* open;
    const read = yield* list();
    next.bot(member);
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    next.bot({ ...main, name: "New" });
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeDefined();
    expect((yield* Fiber.join(read)).bots.map(b => b.name)).toEqual(["New", "Ops"]);
  }));

it.effect("does not return a partial direct list when its snapshot wait expires", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed } = yield* setup;
    status(owner);
    bot(main);
    yield* changed;
    const read = yield* list();
    yield* flush;
    yield* TestClock.adjust("3 seconds");
    expect((yield* Fiber.await(read))._tag).toBe("Failure");
  }));

for (const [label, next] of Object.entries({
  cluster: { ...owner, clusterId: "other" },
  generation: { ...owner, generation: "3" },
  revision: { ...owner, rosterRevision: "8" },
  node: { ...owner, nodeId: "secondary" },
  mappings: { ...owner, roster: { "a/goat": "ops", "b/ops": "mapped" } },
  malformed: { ...owner, roster: { "a/goat": "mapped", "b/ops": "mapped" } },
  preparing: { ...owner, phase: "preparing" },
  loss: undefined,
})) {
  it.effect("does not mix profiles across a change in owner " + label, () => Effect.gen(function* () {
    const { status, list, bot, changed } = yield* setup;
    status(owner);
    const read = yield* list();
    bot(main);
    status(next);
    status(owner);
    bot(member);
    yield* changed;
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
  }));
}

for (const event of ["bot_removed", "cards_reset", "status_error", "poolMain"]) {
  it.effect("rejects queued completeness after " + event, () => Effect.gen(function* () {
    const { status, list, bot, changed, host, statusId, push } = yield* setup;
    status(owner);
    const read = yield* list();
    bot(main);
    bot(member);
    if (event === "status_error") {
      host.push({ type: "error", subId: statusId, code: "not_available", message: "ended" });
    } else if (event === "poolMain") {
      status(owner, { poolMain: { nodeId: "machine", botId: "mapped" } });
    } else {
      push(event, { botId: "mapped", epoch: "new" });
    }
    yield* changed;
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
  }));
}

it.effect("a closed wire cannot publish an initial list", () =>
  Effect.gen(function* () {
    const { status, list, bot, host, changed } = yield* setup;
    status(owner);
    const read = yield* list();
    bot(main);
    yield* changed;
    bot(member);
    host.drop();
    expect((yield* Fiber.await(read))._tag).toBe("Failure");
  }));

it.effect("late first status releases fresh profiles only to a matching owner", () =>
  Effect.gen(function* () {
    const { host, status, list, bot, changed } = yield* setup;
    const wrong = yield* Effect.forEach([
      { ...expected, clusterId: "elsewhere" }, { ...expected, generation: "3" },
      { ...expected, rosterRevision: "6" },
    ], value => list(value));
    const read = yield* list();
    bot(member);
    bot(main);
    yield* changed;
    yield* changed;
    host.push({ type: "host_status", subId: "unrelated", poolOwner: owner });
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    status(owner);
    yield* flush;
    expect(read.pollUnsafe()).toBeDefined();
    expect((yield* Fiber.join(read)).bots.map(b => b.botId)).toEqual(["mapped", "ops"]);
    for (const other of wrong) expect(other.pollUnsafe()).toBeUndefined();
  }));

it.effect("a legacy host without a pool still waits for the normal snapshot", () =>
  Effect.gen(function* () {
    const { status, client, bot, changed, caught } = yield* setup;
    status(undefined);
    const read = yield* client[channels.listBots]({}).pipe(Effect.forkScoped);
    bot(main);
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    caught();
    expect((yield* Fiber.join(read)).bots.map(b => b.botId)).toEqual(["mapped"]);
  }));

it.effect("a completed earlier shell cannot satisfy a new shell on the same wire", () =>
  Effect.gen(function* () {
    const { status, list, bot, caught, sync, shell, open, changed } = yield* setup;
    status(owner);
    bot(main);
    bot(member);
    caught();
    yield* changed;
    yield* changed;
    yield* Queue.take(sync);
    yield* Fiber.interrupt(shell);
    const next = yield* open;
    next.bot(main);
    yield* changed;
    const read = yield* list();
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    next.bot({ ...member, name: "Fresh" });
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeDefined();
    expect((yield* Fiber.join(read)).bots.map(b => b.name)).toEqual(["Hub", "Fresh"]);
  }));

it.effect("keeps live membership through remote resets, repeated cursors, removal and re-answer", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, caught, sync, push, client } = yield* setup;
    const names = (input = expected) => Effect.flatMap(list(input), Fiber.join).pipe(
      Effect.map(answer => answer.bots.map(b => b.name)),
    );
    status(owner);
    bot(member);
    bot(main);
    caught();
    yield* changed;
    yield* changed;
    yield* Queue.take(sync);
    push("cards_reset", { machine: { nodeId: "elsewhere", name: "Peer" } });
    push("cards_caught_up", { delta: false, cursor: { epoch: "epoch", cardSeq: 2 } });
    bot({ ...member, name: "Edited" });
    yield* changed;
    expect(yield* names()).toEqual(["Hub", "Edited"]);
    push("bot_removed", { botId: "ops" });
    yield* changed;
    expect((yield* Fiber.await(yield* list()))._tag).toBe("Failure");
    const smaller = { ...expected, rosterRevision: "8" };
    status({ ...owner, ...smaller, roster: { "a/goat": "mapped" } });
    expect(yield* names(smaller)).toEqual(["Hub"]);
    expect((yield* Fiber.await(yield* list()))._tag).toBe("Failure");
    bot({ ...member, archivedAt: "2026-12-01T00:00:00Z" });
    yield* changed;
    expect(yield* names(smaller)).toEqual(["Hub"]);
    expect((yield* client[channels.listBots]({ includeDeleted: true })).bots[1]?.state).toBe("deleted");
    const restored = { ...expected, rosterRevision: "9" };
    status({ ...owner, ...restored });
    bot({ ...main, name: "Updated" });
    bot(member);
    caught();
    yield* changed;
    yield* changed;
    expect(yield* names(restored)).toEqual(["Updated", "Ops"]);
  }));

it.effect("a new owner revision needs fresh profiles, even with identical physical IDs", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed } = yield* setup;
    status(owner);
    bot(main);
    bot(member);
    yield* changed;
    yield* changed;
    const newer = { ...expected, rosterRevision: "8" };
    status({ ...owner, ...newer });
    const stale = yield* list();
    const read = yield* list(newer);
    bot(main);
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    bot({ ...member, name: "New" });
    yield* changed;
    yield* flush;
    expect(stale.pollUnsafe()).toBeUndefined();
    expect(read.pollUnsafe()).toBeDefined();
    expect((yield* Fiber.join(read)).bots.map(b => b.name)).toEqual(["Hub", "New"]);
  }));

it.effect("a live remapping of the same IDs cannot reuse their old profiles", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, caught, sync } = yield* setup;
    status(owner);
    bot(main);
    bot(member);
    caught();
    yield* changed;
    yield* changed;
    yield* Queue.take(sync);
    const newer = { ...expected, rosterRevision: "8" };
    status({ ...owner, ...newer, roster: { "a/goat": "ops", "b/ops": "mapped" } });
    expect((yield* Fiber.await(yield* list(newer)))._tag).toBe("Failure");
  }));

it.effect("a removed then restored mapping needs a new member even when status outruns cards", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, caught, sync } = yield* setup;
    status(owner);
    bot(main);
    bot(member);
    caught();
    yield* changed;
    yield* changed;
    yield* Queue.take(sync);
    status({ ...owner, rosterRevision: "8", roster: { "a/goat": "mapped" } });
    const restored = { ...expected, rosterRevision: "9" };
    status({ ...owner, ...restored });
    expect((yield* Fiber.await(yield* list(restored)))._tag).toBe("Failure");
    bot({ ...member, name: "Restored" });
    yield* changed;
    expect((yield* Fiber.join(yield* list(restored))).bots[1]?.name).toBe("Restored");
  }));

for (const [label, first, second] of [
  ["no main", { ...main, role: "member" }, member],
  ["an ID changed by projection", main, { ...member, botId: " ops" }],
  ["a session changed by projection", main, { ...member, sessionThreadId: " home" }],
  ["a disguised remote tab", main, { ...member, chatTabs: [{ threadId: " goat2-remote:peer:t" }] }],
] as const) {
  it.effect("rejects a complete raw ID set with " + label, () => Effect.gen(function* () {
    const { status, list, bot, changed } = yield* setup;
    status({ ...owner, roster: { "a/goat": first.botId, "b/ops": second.botId } });
    bot(first);
    bot(second);
    yield* changed;
    yield* changed;
    const read = yield* list();
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
  }));
}

it.effect("a local reset requires every row again, even after a duplicate main", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, push } = yield* setup;
    status(owner);
    const read = yield* list();
    bot(main);
    bot(main);
    yield* changed;
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    push("cards_reset", { epoch: "new" });
    bot(member);
    yield* changed;
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    bot({ ...main, name: "After reset" });
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeDefined();
    expect((yield* Fiber.join(read)).bots[0]?.name).toBe("After reset");
  }));

for (const [phase, initial] of Object.entries({
  missing: undefined, null: null, preparing: { ...owner, phase: "preparing" },
})) {
  it.effect("recovers from an initial " + phase + " status without a bot replay", () =>
    Effect.gen(function* () {
      const { status, list, bot, changed, caught, sync } = yield* setup;
      status(initial);
      bot(main);
      bot(member);
      yield* changed;
      yield* changed;
      status(owner);
      const read = yield* list();
      yield* flush;
      const early = read.pollUnsafe();
      caught();
      yield* Queue.take(sync);
      expect((yield* Fiber.join(read)).bots.map(b => b.botId)).toEqual(["mapped", "ops"]);
      expect(early?._tag).toBe("Success");
      expect((yield* Fiber.join(yield* list())).bots).toHaveLength(2);
    }));
}

it.effect("uses the completed shell after an owner interruption or re-election without replay", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, caught, sync } = yield* setup;
    status(owner);
    bot(main);
    bot(member);
    yield* changed;
    yield* changed;
    status({ ...owner, phase: "preparing" });
    status(owner);
    const read = yield* list();
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    caught();
    yield* Queue.take(sync);
    expect((yield* Fiber.join(read)).bots).toHaveLength(2);
    status(undefined);
    expect((yield* Fiber.await(yield* list()))._tag).toBe("Failure");
    const elected = { ...expected, generation: "3" };
    status({ ...owner, ...elected });
    expect((yield* Fiber.await(yield* list()))._tag).toBe("Failure");
    expect((yield* Fiber.join(yield* list(elected))).bots.map(b => b.botId)).toEqual(["mapped", "ops"]);
    status({ ...owner, ...elected, phase: "preparing" });
    status({ ...owner, ...elected });
    expect((yield* Fiber.join(yield* list(elected))).bots).toHaveLength(2);
  }));

it.effect("accepts a complete answer from a replacement shell after cancellation", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, shell, open, sync } = yield* setup;
    status(owner);
    bot(main);
    yield* changed;
    yield* Fiber.interrupt(shell);
    const next = yield* open;
    next.bot({ ...main, name: "Replacement" });
    next.bot(member);
    next.caught();
    yield* Queue.take(sync);
    expect((yield* Fiber.join(yield* list())).bots.map(b => b.name)).toEqual(["Replacement", "Ops"]);
  }));

it.effect("an older status can only satisfy a direct read at full catch-up", () =>
  Effect.gen(function* () {
    const { status, list, bot, changed, caught } = yield* setup;
    status(undefined);
    const read = yield* list();
    bot(main);
    bot(member);
    yield* changed;
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    caught();
    expect((yield* Fiber.join(read)).bots.map(b => b.botId)).toEqual(["mapped", "ops"]);
  }));

it.effect("a queued old catch-up cannot complete a reset that has only one row", () =>
  Effect.gen(function* () {
    const { status, list, bot, push, changed, caught } = yield* setup;
    status(owner);
    const read = yield* list();
    yield* flush;
    caught();
    push("cards_reset", { epoch: "reset" });
    bot(main);
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    bot(member);
    yield* changed;
    yield* flush;
    expect(read.pollUnsafe()?._tag).toBe("Success");
  }));
