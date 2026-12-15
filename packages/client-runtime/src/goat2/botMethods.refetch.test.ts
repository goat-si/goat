import { expect, it } from "@effect/vitest";
import {
  BotId,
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
    command: () => undefined,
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
    expect(requests()[1]).toMatchObject({
      after: null, includeRemote: false, subId: id, projectPage: { kind: "initial", sort: "settled" },
    });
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

it.effect("canceling the first retry leaves its peer subscribed and the last cancellation closes the read", () =>
  Effect.gen(function* () {
    const { list, retry, requests, bot, caught, unsubscribed } = yield* failed;
    const { read, id } = yield* retry;
    const peer = yield* list();
    yield* flush;
    yield* Fiber.interrupt(read);
    expect(unsubscribed(id)).toBe(0);
    for (const profile of bots) bot(id, profile);
    caught(id);
    yield* flush;
    expect((yield* Fiber.join(peer)).bots).toHaveLength(3);
    expect(unsubscribed(id)).toBe(1);
    const next = yield* list();
    yield* flush;
    const fresh = requests()[2];
    if (!fresh) throw new Error("A later read must not reuse a detached answer");
    expect(fresh.subId).not.toBe(id);
    yield* Fiber.interrupt(next);
    expect(unsubscribed(fresh.subId)).toBe(1);
    yield* TestClock.adjust("10 seconds");
    expect(requests()).toHaveLength(3);
  }));

it.effect("the retry expires within its own deadline and never resubscribes itself", () =>
  Effect.gen(function* () {
    const { retry, requests, bot, unsubscribed } = yield* failed;
    const { read, id } = yield* retry;
    for (const profile of bots) bot(id, profile);
    yield* TestClock.adjust("2998 millis");
    expect(read.pollUnsafe()).toBeUndefined();
    yield* flush;
    expect(read.pollUnsafe()?._tag).toBe("Failure");
    expect(unsubscribed(id)).toBe(1);
    yield* TestClock.adjust("10 seconds");
    expect(requests()).toHaveLength(2);
  }));

for (const event of ["owner", "revision", "mapping", "preparing", "reset", "remove", "edit",
  "closed shell", "closed wire", "retired cursor", "private reset", "private remove", "private edit"]) {
  it.effect("a retry cannot publish after " + event, () =>
    Effect.gen(function* () {
      const { host, retry, shell, live, status, bot, caught, requests } = yield* failed;
      const { read, id } = yield* retry;
      for (const profile of bots) bot(id, profile);
      yield* flush;
      if (event === "closed shell") yield* Fiber.interrupt(shell);
      if (event === "retired cursor") retireGoat2ShellCursor("machine");
      caught(id);
      // Same-turn changes must invalidate even if the original owner returns.
      switch (event) {
        case "owner": status({ ...owner, generation: "3" }); break;
        case "revision": status({ ...owner, rosterRevision: "8" }); break;
        case "mapping": status({ ...owner, roster: { ...owner.roster, "b/ops": "dev", "c/dev": "ops" } }); break;
        case "preparing": status({ ...owner, phase: "preparing" }); break;
        case "reset": case "private reset":
          host.push({ type: "cards_reset", subId: event === "reset" ? live : id, epoch: "new" });
          break;
        case "remove": case "private remove":
          host.push({ type: "bot_removed", subId: event === "remove" ? live : id, botId: "ops" });
          break;
        case "edit": case "private edit":
          bot(event === "edit" ? live : id, { ...bots[1], name: "Changed" });
          break;
        case "closed wire": host.drop(); break;
      }
      status(owner);
      yield* TestClock.adjust("3 seconds");
      expect(read.pollUnsafe()?._tag).toBe("Failure");
      expect(requests()).toHaveLength(2);
    }));
}

it.effect("a private answer cannot borrow the missing profile from the live shell", () =>
  Effect.gen(function* () {
    const { list, requests, bot, live, caught } = yield* resumed();
    bot(live, bots[0]);
    yield* flush;
    const first = yield* list();
    yield* TestClock.adjust("3 seconds");
    expect(first.pollUnsafe()?._tag).toBe("Failure");
    const second = yield* list();
    yield* flush;
    const privateRead = requests()[1];
    if (!privateRead) throw new Error("Expected a fresh answer");
    for (const profile of bots.slice(1)) bot(privateRead.subId, profile);
    caught(privateRead.subId);
    yield* flush;
    expect(second.pollUnsafe()?._tag).toBe("Failure");
  }));

for (const code of ["not_authorized", "permission_denied"]) {
  it.effect("honors " + code + " and does not probe the refused wire again", () =>
    Effect.gen(function* () {
      const { host, retry, requests, list } = yield* failed;
      const { read, id } = yield* retry;
      host.push({ type: "error", subId: id, code, message: "refused" });
      yield* flush;
      expect(yield* Effect.flip(Fiber.join(read))).toMatchObject({ reason: "forbidden" });
      const next = yield* list();
      yield* flush;
      expect(yield* Effect.flip(Fiber.join(next))).toMatchObject({ reason: "forbidden" });
      expect(requests()).toHaveLength(2);
    }));
}

it.effect("explicit scopes without orchestration read do not authorize a probe", () =>
  Effect.gen(function* () {
    const { list, requests } = yield* resumed(["settings:write"]);
    const first = yield* list();
    yield* TestClock.adjust("3 seconds");
    expect(first.pollUnsafe()?._tag).toBe("Failure");
    const second = yield* list();
    yield* flush;
    expect(yield* Effect.flip(Fiber.join(second))).toMatchObject({ reason: "forbidden" });
    expect(requests()).toHaveLength(1);
  }));

it.effect("fresh live profiles can still win over a stalled private answer", () =>
  Effect.gen(function* () {
    const { retry, bot, live, unsubscribed, list, requests } = yield* failed;
    const { read, id } = yield* retry;
    bot(id, bots[0]);
    for (const profile of bots) bot(live, { ...profile, name: "Live " + profile.name });
    yield* flush;
    expect(unsubscribed(id)).toBe(1);
    expect((yield* Fiber.join(read)).bots.map(b => b.name)).toEqual(["Live mapped", "Live dev", "Live ops"]);
    expect((yield* Fiber.join(yield* list())).bots).toHaveLength(3);
    expect(requests()).toHaveLength(2);
  }));

it.effect("a mismatched owner cannot start recovery or share a matching request", () =>
  Effect.gen(function* () {
    const { list, requests, retry, bot, caught } = yield* failed;
    const old = yield* list({ ...expected, generation: "1" });
    yield* flush;
    expect(requests()).toHaveLength(1);
    const { id, read } = yield* retry;
    for (const profile of bots) bot(id, profile);
    caught(id);
    yield* TestClock.adjust("3 seconds");
    expect(old.pollUnsafe()?._tag).toBe("Failure");
    expect((yield* Fiber.join(read)).bots).toHaveLength(3);
    expect(requests()).toHaveLength(2);
  }));

for (const timing of ["before", "during"]) {
  it.effect("a profile edit sent " + timing + " the retry fences a stale reply even before its ack", () =>
    Effect.gen(function* () {
      const { host, client, list, requests, bot, caught, live } = yield* failed;
      const edit = client[channels.updateBot]({ botId: BotId.make("ops"), name: "Updated" })
        .pipe(Effect.forkScoped);
      if (timing === "before") yield* edit;
      yield* flush;
      const reader = yield* list();
      yield* flush;
      if (timing === "during") yield* edit;
      yield* flush;
      const update = host.sent.find(f => f.type === "update_bot");
      if (!update) throw new Error("Missing profile edit");
      if (timing === "before") expect(requests()).toHaveLength(1);
      else expect(requests()).toHaveLength(2);
      const probe = requests()[1];
      if (probe) {
        for (const profile of bots) bot(probe.subId, profile);
        caught(probe.subId);
      }
      yield* flush;
      expect(reader.pollUnsafe()).toBeUndefined();
      host.push({ type: "command_result", reqId: update.reqId, ok: true, value: { bot: { ...bots[1], name: "Updated" } } });
      for (const profile of bots) bot(live, profile.botId === "ops" ? { ...profile, name: "Updated" } : profile);
      yield* flush;
      expect((yield* Fiber.join(reader)).bots.map(b => b.name)).toContain("Updated");
    }));
}

for (const channel of ["shell", "status"]) {
  it.effect("a simultaneous " + channel + " refusal blocks the private answer and later probes", () =>
    Effect.gen(function* () {
      const { host, list, retry, live, requests, bot, caught } = yield* failed;
      const { id, read } = yield* retry;
      for (const profile of bots) bot(id, profile);
      const status = host.sent.find(f => f.type === "subscribe_host_status");
      if (!status) throw new Error("Expected live status");
      caught(id);
      host.push({
        type: "error", subId: channel === "shell" ? live : status.subId, code: "not_authorized", message: "denied",
      });
      yield* flush;
      expect(read.pollUnsafe()?._tag).toBe("Failure");
      expect(yield* Effect.flip(Fiber.join(read))).toMatchObject({ reason: "forbidden" });
      const next = yield* list();
      yield* flush;
      expect(next.pollUnsafe()?._tag).toBe("Failure");
      expect(requests()).toHaveLength(2);
    }));
}
