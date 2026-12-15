import { expect, it } from "@effect/vitest";
import {
  CHANNEL_GATEWAY_WS_METHODS as channels,
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS as orchestration,
} from "@goat2/contracts";
import { Effect, Fiber, Queue, Stream } from "effect";
import * as TestClock from "effect/testing/TestClock";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { makeGoat2RpcSession } from "./session.ts";
import {
  clearDefaultGoat2ShellCursorStoreForTests,
  retireGoat2ShellCursor,
  setDefaultGoat2ShellCursorPersistence,
} from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

const expected = { nodeId: "machine", clusterId: "cluster", generation: "2", rosterRevision: "7" };
const owner = {
  ...expected, v: 1, phase: "ready",
  roster: { "a/goat": "mapped", "b/ops": "ops", "c/dev": "dev" },
};
const bots = ["mapped", "ops", "dev"].map((botId, index) => ({
  botId, sessionThreadId: "home-" + botId, role: index ? "member" : "main", name: botId, purpose: "",
  face: { shape: "circle", color: "#2563EB", goat: index === 0 },
  defaultModelSelection: { instanceId: "codex", model: "model" },
}));
const cursor = { epoch: "saved", cardSeq: 37 };
const flush = TestClock.adjust("1 millis");

const resumed = (scopes?: string[]) => Effect.gen(function* () {
  clearDefaultGoat2ShellCursorStoreForTests();
  setDefaultGoat2ShellCursorPersistence({
    loadCursor: () => cursor,
    loadBaseline: () => ({ cursor, cards: [] }),
    saveCursor: () => undefined,
  });
  yield* Effect.addFinalizer(() => Effect.sync(() => {
    setDefaultGoat2ShellCursorPersistence(null);
    clearDefaultGoat2ShellCursorStoreForTests();
  }));
  const cards = yield* Queue.unbounded<string>();
  const statuses = yield* Queue.unbounded<string>();
  const sync = yield* Queue.unbounded<void>();
  const host = makeHostDouble({
    hello: {
      type: "phone_hello", environmentId: "machine", label: "Machine", phoneId: "abcdefghijklmnopqrstuvwxyz",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
      scopes,
    },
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
  const status = (poolOwner: unknown) => host.push({ type: "host_status", subId: statusId, poolOwner });
  status({ ...owner, phase: "preparing" });
  const shell = yield* client[orchestration.subscribeShell]({}).pipe(
    Stream.runForEach(item => Effect.sync(() => {
      if (item.kind === "synchronized") Queue.offerUnsafe(sync, undefined);
    })),
    Effect.forkScoped,
  );
  const live = yield* Queue.take(cards);
  const requests = () => host.sent.filter(f => f.type === "subscribe_cards");
  expect(requests()).toEqual([expect.objectContaining({ after: cursor, includeRemote: true })]);
  const bot = (subId: string, bot: unknown) => host.push({ type: "bot_changed", subId, bot });
  const caught = (subId: string) => host.push({ type: "cards_caught_up", subId, cursor });
  caught(live);
  yield* Queue.take(sync);
  status(owner);
  const list = (expectedPoolOwner = expected) =>
    client[channels.listBots]({ expectedPoolOwner, includeDeleted: true }).pipe(Effect.forkScoped);
  const retry = Effect.gen(function* () {
    const read = yield* list();
    yield* flush;
    expect(requests()).toHaveLength(2);
    const id = yield* Queue.take(cards);
    expect(requests()[1]).toMatchObject({ after: null, includeRemote: false, subId: id });
    return { read, id };
  });
  const unsubscribed = (subId: string) =>
    host.sent.filter(f => f.type === "unsubscribe" && f.subId === subId).length;
  return { host, client, live, shell, status, list, retry, requests, bot, caught, unsubscribed };
});

const failed = Effect.gen(function* () {
  const session = yield* resumed(["orchestration:read"]);
  const first = yield* session.list();
  yield* TestClock.adjust("2999 millis");
  expect(first.pollUnsafe()).toBeUndefined();
  yield* flush;
  expect(yield* Effect.flip(Fiber.join(first))).toMatchObject({ reason: "delivery_failed" });
  yield* TestClock.adjust("5 seconds");
  expect(session.requests()).toHaveLength(1);
  return session;
});

it.effect("retry after empty persisted catch-up reads all three profiles once without changing the shell", () =>
  Effect.gen(function* () {
    const { client, host, list, retry, live, requests, bot, caught, unsubscribed } = yield* failed;
    const { read, id } = yield* retry;
    const peer = yield* list();
    yield* flush;
    expect(requests()).toHaveLength(2);
    for (const profile of bots) bot(id, profile);
    yield* flush;
    expect(read.pollUnsafe()).toBeUndefined();
    expect(peer.pollUnsafe()).toBeUndefined();
    caught(id);
    yield* flush;
    for (const pending of [read, peer]) {
      expect((yield* Fiber.join(pending)).bots.map(b => b.botId)).toEqual(["mapped", "dev", "ops"]);
    }
    expect(unsubscribed(id)).toBe(1);
    expect(unsubscribed(live)).toBe(0);
    expect(host.sent.filter(f => f.type === "subscribe_host_status")).toHaveLength(1);
    expect(host.sent.some(f => f.type === "list_bots")).toBe(false);
    expect((yield* client[channels.listBots]({})).bots).toEqual([]);
    expect(requests()).toHaveLength(2);
  }));
