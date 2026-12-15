import { expect, it } from "@effect/vitest";
import {
  BotId,
  CHANNEL_GATEWAY_WS_METHODS as channels,
  EnvironmentId,
  ThreadId,
  ORCHESTRATION_V2_WS_METHODS as orchestration,
} from "@goat2/contracts";
import { Effect, Fiber, Queue, Stream } from "effect";
import * as TestClock from "effect/testing/TestClock";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { goatBotIngestInput } from "../state/channels.ts";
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
    command: frame => frame.type === "send_input"
      ? { type: "command_result", ok: true, value: { inputId: "accepted" } } : undefined,
    subscriptions: {
      subscribe_host_status: [],
      subscribe_thread: ({ threadId }) => [
        { type: "thread_event", threadId, line: {
          type: "thread.created", v: 1, seq: 1, at: "2026-12-15T00:00:00Z",
          kind: "bot", botId: "ops", parent: null, title: "Ops", projectId: "project", followUpMode: "steer",
          engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" },
            cwd: "/repo", runtimeMode: "full-access" },
        } },
        { type: "thread_caught_up", threadId, cursor: { epoch: "thread", seq: 1 } },
      ],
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
      after: cursor, includeRemote: true, subId: id,
    });
    return { read, id };
  });
  const unsubscribed = (subId: string) =>
    host.sent.filter(f => f.type === "unsubscribe" && f.subId === subId).length;
  return { host, client, live, shell, status, list, retry, requests, bot, caught, unsubscribed };
});

const message = {
  ...goatBotIngestInput({
    bot: { environmentId: EnvironmentId.make("machine"), threadId: ThreadId.make("home-ops") },
    text: "hello", clientMessageId: "synthetic", receivedAt: "2026-12-15T00:00:00Z",
  }),
  expectedPoolOwner: expected,
};

const failed = Effect.gen(function* () {
  const session = yield* resumed(["orchestration:read", "orchestration:operate"]);
  const first = yield* session.list();
  yield* TestClock.adjust("2999 millis");
  expect(first.pollUnsafe()).toBeUndefined();
  yield* flush;
  expect(yield* Effect.flip(Fiber.join(first))).toMatchObject({ reason: "delivery_failed" });
  yield* TestClock.adjust("5 seconds");
  expect(session.requests()).toHaveLength(1);
  return session;
});

it.effect("retry after empty persisted catch-up refreshes the live shell and opens and sends to the selected chat once", () =>
  Effect.gen(function* () {
    const { client, host, shell, list, retry, live, requests, bot, caught, unsubscribed } = yield* failed;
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
    const status = yield* client[channels.getBotStatus]({ botId: BotId.make("ops"), expectedPoolOwner: expected });
    expect(status.bot?.threadId).toBe("home-ops");
    if (!status.bot) throw new Error("Selected chat unavailable");
    const thread = yield* client[orchestration.subscribeThread]({ threadId: status.bot.threadId })
      .pipe(Stream.take(1), Stream.runCollect);
    expect(thread[0]).toMatchObject({ kind: "snapshot", projection: { thread: { id: "home-ops", title: "Ops" } } });
    const receipt = yield* client[channels.ingest](message);
    expect(receipt.inputId).toBe("accepted");
    expect(host.sent.filter(f => f.type === "send_input")).toEqual([
      expect.objectContaining({ threadId: "home-ops", expectedPoolOwner: expected, clientRequestId: "synthetic" }),
    ]);
    expect(unsubscribed(id)).toBe(0);
    expect(unsubscribed(live)).toBe(1);
    expect(host.sent.filter(f => f.type === "subscribe_host_status")).toHaveLength(1);
    expect(host.sent.some(f => f.type === "list_bots")).toBe(false);
    expect((yield* client[channels.listBots]({})).bots).toHaveLength(3);
    bot(id, { ...bots[1], name: "Live" });
    bot(live, { ...bots[1], name: "Obsolete" });
    yield* flush;
    expect((yield* Fiber.join(yield* list())).bots.find(b => b.botId === "ops")?.name).toBe("Live");
    expect(host.sent.filter(f => f.type === "send_input")).toHaveLength(1);
    expect(requests()).toHaveLength(2);
    yield* Fiber.interrupt(shell);
    expect(unsubscribed(id)).toBe(1);
    expect(unsubscribed(live)).toBe(1);
  }));

it.effect("canceling the first retry leaves its peer on the same live refresh", () =>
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
    expect(unsubscribed(id)).toBe(0);
    const next = yield* list();
    yield* flush;
    expect((yield* Fiber.join(next)).bots).toHaveLength(3);
    expect(requests()).toHaveLength(2);
  }));

it.effect("canceling the last reader releases the replacement and retains the live shell", () =>
  Effect.gen(function* () {
    const { retry, requests, live, unsubscribed } = yield* failed;
    const { read, id } = yield* retry;
    yield* Fiber.interrupt(read);
    expect(unsubscribed(id)).toBe(1);
    expect(unsubscribed(live)).toBe(0);
    yield* TestClock.adjust("10 seconds");
    expect(requests()).toHaveLength(2);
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
  "closed shell", "closed wire", "retired cursor", "replacement reset", "replacement remove", "replacement edit"]) {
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
        case "reset": case "replacement reset":
          host.push({ type: "cards_reset", subId: event === "reset" ? live : id, epoch: "new" });
          break;
        case "remove": case "replacement remove":
          host.push({ type: "bot_removed", subId: event === "remove" ? live : id, botId: "ops" });
          break;
        case "edit": case "replacement edit":
          bot(event === "edit" ? live : id, { ...bots[1], name: "Changed" });
          break;
        case "closed wire": host.drop(); break;
      }
      status(owner);
      yield* flush;
      yield* TestClock.adjust("3 seconds");
      expect(read.pollUnsafe()?._tag).toBe("Failure");
      expect(requests()).toHaveLength(2);
    }));
}

it.effect("a replacement cannot borrow the missing profile from the live shell", () =>
  Effect.gen(function* () {
    const { list, requests, bot, live, caught } = yield* resumed();
    bot(live, bots[0]);
    yield* flush;
    const first = yield* list();
    yield* TestClock.adjust("3 seconds");
    expect(first.pollUnsafe()?._tag).toBe("Failure");
    const second = yield* list();
    yield* flush;
    const replacement = requests()[1];
    if (!replacement) throw new Error("Expected a fresh answer");
    for (const profile of bots.slice(1)) bot(replacement.subId, profile);
    caught(replacement.subId);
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

it.effect("fresh live profiles can still win over a stalled replacement", () =>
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
    yield* flush;
    expect((yield* Fiber.join(read)).bots).toHaveLength(3);
    expect(old.pollUnsafe()).toBeUndefined();
    yield* TestClock.adjust("3 seconds");
    expect(old.pollUnsafe()?._tag).toBe("Failure");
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
  it.effect("a simultaneous " + channel + " refusal blocks the replacement and later probes", () =>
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

it.effect("canceling a sent profile command cannot authorize an overlapping retry", () =>
  Effect.gen(function* () {
    const { client, host, list, requests } = yield* resumed();
    const first = yield* list();
    const edit = yield* client[channels.updateBot]({ botId: BotId.make("ops"), name: "Edited" }).pipe(Effect.forkScoped);
    yield* flush;
    expect(host.sent.some(f => f.type === "update_bot")).toBe(true);
    yield* Fiber.interrupt(edit);
    yield* TestClock.adjust("3 seconds");
    expect(first.pollUnsafe()?._tag).toBe("Failure");
    yield* list();
    yield* flush;
    expect(requests()).toHaveLength(1);
  }));

for (const event of ["owner", "removal", "retired", "refused"]) {
  it.effect("a recovered chat cannot send through a stale shell after " + event, () =>
    Effect.gen(function* () {
      const { retry, bot, caught, client, host, status } = yield* failed;
      const { read, id } = yield* retry;
      for (const profile of bots) bot(id, profile);
      caught(id);
      yield* flush;
      expect((yield* Fiber.join(read)).bots).toHaveLength(3);
      if (event === "owner") status({ ...owner, generation: "3" });
      if (event === "removal") host.push({ type: "bot_removed", subId: id, botId: "ops" });
      if (event === "retired") retireGoat2ShellCursor("machine");
      if (event === "refused") host.push({ type: "error", subId: id, code: "not_authorized", message: "denied" });
      const send = yield* client[channels.ingest](message).pipe(Effect.forkScoped({ startImmediately: true }));
      yield* flush;
      expect(host.sent.some(frame => frame.type === "send_input")).toBe(false);
      expect(send.pollUnsafe()?._tag).toBe("Failure");
    }));
}

it.effect("a read grant can recover a list but cannot send input", () =>
  Effect.gen(function* () {
    const { host, client, list, retry, bot, caught } = yield* resumed(["orchestration:read"]);
    const initial = yield* list();
    yield* TestClock.adjust("3 seconds");
    expect(initial.pollUnsafe()?._tag).toBe("Failure");
    const { read, id } = yield* retry;
    for (const profile of bots) bot(id, profile);
    caught(id);
    expect((yield* Fiber.join(read)).bots).toHaveLength(3);
    expect(yield* Effect.flip(client[channels.ingest](message))).toMatchObject({ reason: "forbidden" });
    expect(host.sent.some(frame => frame.type === "send_input")).toBe(false);
  }));

for (const bad of ["cursor", "old epoch", "duplicate", "remote", "projection", "concurrent cursor"]) {
  it.effect("a bad replacement leaves the old shell live after " + bad, () =>
    Effect.gen(function* () {
      const { retry, host, list, live, bot, caught, unsubscribed } = yield* failed;
      const { read, id } = yield* retry;
      bot(id, bots[0]);
      bot(id, bad === "remote" ? { ...bots[1], sessionThreadId: "goat2-remote:peer:t" } : bots[1]);
      bot(id, bad === "projection" ? { ...bots[2], face: null } : bots[2]);
      if (bad === "duplicate") bot(id, bots[0]);
      if (bad === "concurrent cursor") {
        host.push({ type: "cards_caught_up", subId: live, cursor: { ...cursor, cardSeq: 38 } });
        yield* flush;
      }
      host.push({
        type: "cards_caught_up", subId: id,
        cursor: bad === "old epoch" ? { ...cursor, epoch: "old" } :
          bad === "cursor" ? { ...cursor, cardSeq: 36 } : cursor,
      });
      yield* flush;
      yield* TestClock.adjust("3 seconds");
      expect(read.pollUnsafe()?._tag).toBe("Failure");
      expect(unsubscribed(id)).toBe(1);
      expect(unsubscribed(live)).toBe(0);
      for (const profile of bots) bot(live, profile);
      caught(live);
      yield* flush;
      expect((yield* Fiber.join(yield* list())).bots).toHaveLength(3);
    }));
}

for (const order of ["broadcast first", "reply first", "unchanged tab"]) {
  it.effect("the recovered chat remains usable after " + order, () =>
    Effect.gen(function* () {
      const { retry, bot, caught, client, host, list, requests } = yield* failed;
      const { read, id } = yield* retry;
      const ops = { ...bots[1], chatTabs: [{ threadId: "tab" }] };
      for (const profile of bots) bot(id, profile.botId === "ops" ? ops : profile);
      caught(id);
      expect((yield* Fiber.join(read)).bots).toHaveLength(3);
      const changes = yield* Queue.unbounded<number>();
      yield* client[channels.subscribeTaskChanges]({}).pipe(
        Stream.runForEach(change => Queue.offer(changes, change.revision)), Effect.forkScoped,
      );
      yield* Queue.take(changes);
      const botId = BotId.make("ops");
      const edited = order === "unchanged tab" ? ops : { ...ops, name: "New" };
      const command = order === "unchanged tab"
        ? client[channels.botChatTab]({ botId, clientRequestId: "noop", action: { op: "reopen", threadId: ThreadId.make("tab") } }).pipe(Effect.asVoid)
        : client[channels.updateBot]({ botId, name: "New" }).pipe(Effect.asVoid);
      const result = yield* command.pipe(Effect.forkScoped);
      yield* flush;
      const edit = host.sent.find(f => f.type === "update_bot" || f.type === "bot_chat_tab");
      if (!edit) throw new Error("Missing profile command");
      if (order === "broadcast first") {
        bot(id, edited);
        yield* Queue.take(changes);
      }
      host.push({ type: "command_result", reqId: edit.reqId, ok: true, value: { botId, bot: edited, threadId: "tab" } });
      yield* Fiber.join(result);
      yield* Queue.take(changes);
      if (order === "reply first") {
        expect(yield* Effect.flip(client[channels.ingest](message))).toMatchObject({ reason: "delivery_failed" });
        expect(host.sent.some(f => f.type === "send_input")).toBe(false);
        bot(id, edited);
        yield* Queue.take(changes);
      }
      const status = yield* client[channels.getBotStatus]({ botId, expectedPoolOwner: expected });
      expect(status.bot?.threadId).toBe("home-ops");
      expect((yield* Fiber.join(yield* list())).bots.find(b => b.botId === botId)?.name).toBe(edited.name);
      expect((yield* client[channels.ingest](message)).inputId).toBe("accepted");
      expect(host.sent.filter(f => f.type === "send_input")).toHaveLength(1);
      expect(requests()).toHaveLength(2);
    }));
}

it.effect("a refused replacement cannot authorize status or send from the old partial shell", () =>
  Effect.gen(function* () {
    const { host, client, live, bot, list, retry } = yield* resumed();
    bot(live, bots[1]);
    yield* flush;
    const initial = yield* list();
    yield* TestClock.adjust("3 seconds");
    expect(initial.pollUnsafe()?._tag).toBe("Failure");
    const { read, id } = yield* retry;
    host.push({ type: "error", subId: id, code: "not_authorized", message: "denied" });
    expect(yield* Effect.flip(Fiber.join(read))).toMatchObject({ reason: "forbidden" });
    const send = yield* Effect.exit(client[channels.ingest](message));
    const status = yield* Effect.exit(client[channels.getBotStatus]({ botId: BotId.make("ops"), expectedPoolOwner: expected }));
    expect(host.sent.some(f => f.type === "send_input")).toBe(false);
    expect(send._tag).toBe("Failure");
    expect(status._tag).toBe("Failure");
  }));

it.effect("rejects an oversized replacement burst and retains the original stream", () =>
  Effect.gen(function* () {
    const { host, retry, live, bot, caught, unsubscribed, requests } = yield* failed;
    const { read, id } = yield* retry;
    for (let i = 0; i < 4100; i++) {
      host.push({ type: "bot_work_changed", subId: id, botId: "ops", rows: [] });
    }
    for (const profile of bots) bot(id, profile);
    caught(id);
    expect(yield* Effect.flip(Fiber.join(read))).toMatchObject({ reason: "delivery_failed" });
    expect(unsubscribed(id)).toBe(1);
    expect(unsubscribed(live)).toBe(0);
    expect(requests()).toHaveLength(2);
  }));
