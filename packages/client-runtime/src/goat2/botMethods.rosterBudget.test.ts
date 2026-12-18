import { expect, it } from "@effect/vitest";
import { CHANNEL_GATEWAY_WS_METHODS as channels, EnvironmentId, ORCHESTRATION_V2_WS_METHODS as orchestration } from "@goat2/contracts";
import { Effect, Fiber, Queue, Stream } from "effect";
import * as TestClock from "effect/testing/TestClock";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { goat2BotRosterListWaitMs, setGoat2BotRosterListWaitMs } from "./botMethods.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

// A cold card catch-up over a relayed phone link (Pen on cellular) can take longer than the
// three-second default. The phone sets a longer roster budget at startup; the first read then
// waits for the catch-up instead of failing while the shell is still loading.

const expected = { nodeId: "machine", clusterId: "cluster", generation: "2", rosterRevision: "7" };
const main = {
  botId: "mapped", sessionThreadId: "home", role: "main", name: "Hub", purpose: "",
  face: { shape: "circle", color: "#2563EB", goat: true },
  defaultModelSelection: { instanceId: "codex", model: "model" },
};

const setup = Effect.gen(function* () {
  const cards = yield* Queue.unbounded<string>();
  const standalone = yield* Queue.unbounded<string>();
  const statuses = yield* Queue.unbounded<string>();
  const host = makeHostDouble({
    command: () => ({ type: "command_result", ok: true, value: { inputId: "accepted" } }),
    subscriptions: {
      subscribe_host_status: [],
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    },
    onSend(frame) {
      if (frame.type === "subscribe_cards") Queue.offerUnsafe(frame.includeRemote ? cards : standalone, frame.subId);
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
  yield* Queue.take(statuses);
  const changes = yield* Queue.unbounded<number>();
  yield* client[channels.subscribeTaskChanges]({}).pipe(
    Stream.runForEach(item => Queue.offer(changes, item.revision)), Effect.forkScoped,
  );
  yield* Queue.take(changes);
  const sync = yield* Queue.unbounded<void>();
  const openShell = Effect.gen(function* () {
    yield* client[orchestration.subscribeShell]({}).pipe(
      Stream.runForEach(item => Effect.sync(() => { if (item.kind === "synchronized") Queue.offerUnsafe(sync, undefined); })),
      Effect.forkScoped,
    );
    const subId = yield* Queue.take(cards);
    return (type: string, fields = {}) => host.push({ type, subId, ...fields });
  });
  return { client, host, openShell, standalone: Queue.take(standalone), sync, changed: Queue.take(changes) };
});

const cardSubscriptions = (host: ReturnType<typeof makeHostDouble>) =>
  host.sent.filter(frame => (frame as { type?: string }).type === "subscribe_cards");

it.effect("a platform roster budget lets the first read wait out a slow catch-up, and still bounds it", () =>
  Effect.gen(function* () {
    expect(goat2BotRosterListWaitMs()).toBe(3_000);
    setGoat2BotRosterListWaitMs(15_000);
    yield* Effect.addFinalizer(() => Effect.sync(() => setGoat2BotRosterListWaitMs(Number.NaN)));
    const { client, host, openShell, sync, changed } = yield* setup;
    const push = yield* openShell;
    push("bot_changed", { bot: main });
    yield* changed;
    const read = yield* client[channels.listBots]({}).pipe(Effect.forkScoped);
    const owned = yield* client[channels.listBots]({ expectedPoolOwner: expected, includeDeleted: true }).pipe(Effect.forkScoped);
    yield* TestClock.adjust("8 seconds");
    expect(read.pollUnsafe()).toBeUndefined();
    expect(owned.pollUnsafe()).toBeUndefined();
    push("cards_caught_up", { cursor: { epoch: "epoch", cardSeq: 1 } });
    yield* Queue.take(sync);
    expect((yield* Fiber.join(read)).bots.map(b => b.botId)).toEqual(["mapped"]);
    expect(cardSubscriptions(host)).toHaveLength(1);
    // The owner-keyed read has no owner status yet: it still ends at the budget, never before.
    yield* TestClock.adjust("6990 millis");
    expect(owned.pollUnsafe()).toBeUndefined();
    yield* TestClock.adjust("10 millis");
    expect(yield* Effect.flip(Fiber.join(owned))).toMatchObject({ reason: "delivery_failed", rosterProblem: "timeout" });
  }));

it.effect("a shell that takes over a one-shot read late leaves it only the rest of the same budget", () =>
  Effect.gen(function* () {
    setGoat2BotRosterListWaitMs(15_000);
    yield* Effect.addFinalizer(() => Effect.sync(() => setGoat2BotRosterListWaitMs(Number.NaN)));
    const { client, openShell, standalone } = yield* setup;
    const read = yield* client[channels.listBots]({}).pipe(Effect.forkScoped);
    yield* standalone;
    yield* TestClock.adjust("14 seconds");
    expect(read.pollUnsafe()).toBeUndefined();
    yield* openShell;
    yield* TestClock.adjust("990 millis");
    expect(read.pollUnsafe()).toBeUndefined();
    yield* TestClock.adjust("10 millis");
    expect(yield* Effect.flip(Fiber.join(read))).toMatchObject({ reason: "delivery_failed", rosterProblem: "timeout" });
  }));

it("restores the three-second default for an invalid budget", () => {
  setGoat2BotRosterListWaitMs(15_000);
  expect(goat2BotRosterListWaitMs()).toBe(15_000);
  for (const invalid of [0, -1, Number.NaN, Number.POSITIVE_INFINITY]) {
    setGoat2BotRosterListWaitMs(15_000);
    setGoat2BotRosterListWaitMs(invalid);
    expect(goat2BotRosterListWaitMs()).toBe(3_000);
  }
});
