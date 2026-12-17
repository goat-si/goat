import { it as effectIt } from "@effect/vitest";
import * as TestClock from "effect/testing/TestClock";
import {
  BotId,
  CHANNEL_GATEWAY_WS_METHODS,
  ProviderInstanceId,
} from "@goat2/contracts";
import type { BotProfile as Goat2BotProfile, ThreadCard } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import {
  applyGoat2BotsSnapshot,
  archiveGoat2Bot,
  createGoat2Bot,
  ensureGoat2Bot,
  getGoat2BotStatus,
  getGoat2CachedBots,
  listGoat2BotNotes,
  listGoat2Bots,
  registerGoat2BotMethods,
  restoreGoat2Bot,
  subscribeGoat2BotTaskChanges,
  toV1BotProfile,
  updateGoat2Bot,
  writeGoat2BotNotes,
} from "./botMethods.ts";
import { createGoat2ShellCursorStore, subscribeGoat2Shell } from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

const MAIN_BOT: Goat2BotProfile = {
  botId: "main",
  name: "GOAT Bot",
  purpose: "Coordinate tasks",
  face: { shape: "circle", color: "#2563EB", goat: true },
  role: "main",
  sessionThreadId: "t-bot-main",
  defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
  instructions: "Be concise.",
};

const MEMBER_BOT: Goat2BotProfile = {
  botId: "bot-ops",
  name: "Ops Helper",
  purpose: "Monitor deploys",
  face: { shape: "star", color: "#10B981", goat: false },
  role: "member",
  sessionThreadId: "t-bot-ops",
  defaultModelSelection: { instanceId: "codex", model: "gpt-5-mini" },
};

const BOT_CARD: ThreadCard = {
  id: "t-bot-main",
  kind: "bot",
  title: "GOAT Bot",
  projectId: null,
  botId: "main",
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  engineRef: null,
  status: "needs_you",
  needsYou: { kind: "question", summary: "Approve deploy?" },
  latestAnswerExcerpt: "",
  children: { running: 0, total: 0 },
  followUpMode: "queue",
  archivedAt: null,
  updatedAt: "2026-12-01T00:00:00.000Z",
  epoch: "ep-1",
  appliedSeq: 5,
  cardSeq: 1,
  openAsks: 2,
};

effectIt.effect("bounds a silent remote roster and ignores its late answer during a different Hub read", () =>
  Effect.gen(function* () {
    const requests = yield* Queue.unbounded<string>();
    const host = makeHostDouble({
      command(frame) {
        if (frame.type === "list_bots") Queue.offerUnsafe(requests, frame.reqId);
        return undefined;
      },
    });
    const wire = yield* makeGoat2Wire(host.socket);
    const read = (nodeId: string) => listGoat2Bots(wire, {
      expectedPoolOwner: { nodeId, clusterId: "cluster", generation: "1", rosterRevision: "2" },
    }).pipe(Effect.forkScoped);
    const first = yield* read("old");
    const before = yield* Queue.take(requests);
    yield* TestClock.adjust("3 seconds");
    expect(first.pollUnsafe()?._tag).toBe("Failure");
    expect(yield* Effect.flip(Fiber.join(first))).toMatchObject({ rosterProblem: "timeout" });
    expect(wire.awaitingReply).toBe(false);
    const second = yield* read("new");
    const after = yield* Queue.take(requests);
    const reply = (reqId: string, name: string) => host.push({
      type: "command_result", reqId, ok: true, value: { bots: [{ ...MAIN_BOT, name }] },
    });
    reply(before, "Stale");
    reply(after, "Current");
    expect((yield* Fiber.join(second)).bots.map(bot => bot.name)).toEqual(["Current"]);
    expect(getGoat2CachedBots(wire)).toEqual([]);
  }));

describe("GOAT 2 bot frames and channel bot methods", () => {
  it("rejects a stale initial roster overtaken by an update_bot reply before its first row", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const subscriptions = yield* Queue.unbounded<string>();
      const updated = { ...MAIN_BOT, name: "Updated" };
      const host = makeHostDouble({
        onSend(frame) {
          if (frame.type === "subscribe_cards") Queue.offerUnsafe(subscriptions, frame.subId);
        },
        command: () => ({ type: "command_result", ok: true, value: { bot: updated } }),
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const first = yield* listGoat2Bots(wire, {}).pipe(Effect.forkScoped);
      const subId = yield* Queue.take(subscriptions);
      const reply = yield* updateGoat2Bot(wire, { botId: BotId.make("main"), name: "Updated" });
      expect(reply.bot.name).toBe("Updated");
      host.push({ type: "bot_changed", subId, bot: MAIN_BOT });
      host.push({ type: "cards_caught_up", subId, cursor: { epoch: "old", cardSeq: 1 } });
      expect(yield* Effect.flip(Fiber.join(first))).toMatchObject({ reason: "delivery_failed" });
      expect(getGoat2CachedBots(wire)).toEqual([updated]);
      const retry = yield* listGoat2Bots(wire, {}).pipe(Effect.forkScoped);
      const fresh = yield* Queue.take(subscriptions);
      host.push({ type: "bot_changed", subId: fresh, bot: updated });
      host.push({ type: "cards_caught_up", subId: fresh, cursor: { epoch: "new", cardSeq: 2 } });
      expect((yield* Fiber.join(retry)).bots.map(bot => bot.name)).toEqual(["Updated"]);
    })));
  });

  it("rejects a malformed secondary member without replacing the local roster", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        command: () => ({
          type: "command_result", ok: true,
          value: { bots: [MAIN_BOT, { ...MEMBER_BOT, defaultModelSelection: { instanceId: "codex", model: "" } }] },
        }),
      });
      const wire = yield* makeGoat2Wire(host.socket);
      applyGoat2BotsSnapshot(wire, [{ ...MAIN_BOT, name: "Local" }]);
      const expectedPoolOwner = { nodeId: "hub", clusterId: "cluster", generation: "1", rosterRevision: "2" };
      expect(yield* Effect.flip(listGoat2Bots(wire, { expectedPoolOwner }))).toMatchObject({ reason: "delivery_failed", rosterProblem: "unavailable" });
      expect((yield* listGoat2Bots(wire, {})).bots.map(b => b.name)).toEqual(["Local"]);
      expect(host.sent.filter(f => f.type === "list_bots")).toEqual([
        expect.objectContaining({ machine: { nodeId: "hub", name: "hub" } }),
      ]);
    })));
  });

  it("reads the main bot's notes under the host's own main bot id (Library > Memory sends no id)", async () => {
    // A GOAT 2 host names its main bot "goat" (goat2-host-core bot/registry.rs) and refuses any other id with
    // bot_not_found, which the phone showed as "Couldn't load GOAT Bot's notes".
    const hostMain: Goat2BotProfile = { ...MAIN_BOT, botId: "goat" };
    const result = await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: { subscribe_cards: [
          { type: "bot_changed", bot: MEMBER_BOT },
          { type: "bot_changed", bot: hostMain },
          { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
        ] },
        command: (frame) =>
          frame.type === "list_bot_notes" && frame.botId === "goat"
            ? { type: "command_result", ok: true, value: { botId: "goat", notes: { revision: null, notes: [], truncated: false } } }
            : { type: "command_result", ok: false, error: { code: "not_found", reason: "bot_not_found", message: "bot not found", retryable: false } },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const notes = yield* registerGoat2BotMethods()[CHANNEL_GATEWAY_WS_METHODS.listBotNotes](wire, {});
      return { notes, sent: host.sent };
    })));
    expect(result.notes).toEqual({ revision: null, notes: [], truncated: false });
    expect(result.sent.filter((frame) => frame.type === "list_bot_notes")).toEqual([
      expect.objectContaining({ botId: "goat" }),
    ]);
  });

  it("maps chat tabs and sends tab actions", async () => {
    const bot = { ...MEMBER_BOT, chatTabs: [{ threadId: "tab-1" }, { threadId: "tab-2", closedAt: "2026-12-02T01:02:03.000Z" }] };
    expect(toV1BotProfile(bot, "machine").chatTabs).toEqual(bot.chatTabs);
    expect(toV1BotProfile(MEMBER_BOT, "machine")).not.toHaveProperty("chatTabs");
    const result = await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { botId: bot.botId, threadId: "tab-1", bot } }) });
      const wire = yield* makeGoat2Wire(host.socket);
      const value = yield* registerGoat2BotMethods()[CHANNEL_GATEWAY_WS_METHODS.botChatTab](wire, { botId: BotId.make(bot.botId), clientRequestId: "request", action: { op: "open" } });
      return { value, sent: host.sent };
    })));
    expect(result.value.threadId).toBe("tab-1");
    expect(result.sent).toEqual(expect.arrayContaining([expect.objectContaining({ type: "bot_chat_tab", botId: bot.botId, clientRequestId: "request", action: { op: "open" } })]));
  });
  it("reads the created bot from the local cards feed when create_bot returns only ids", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        command: () => ({
          type: "command_result", ok: true,
          value: { botId: MEMBER_BOT.botId, threadId: MEMBER_BOT.sessionThreadId },
        }),
        subscriptions: { subscribe_cards: [
          { type: "bot_changed", bot: MAIN_BOT },
          { type: "bot_changed", bot: MEMBER_BOT },
          { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
        ] },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      applyGoat2BotsSnapshot(wire, [MAIN_BOT]);
      const created = yield* createGoat2Bot(wire, {
        clientRequestId: "create", name: "Ops", avatar: null, purpose: "", defaultModelSelection: null,
      });
      expect(created.bot).toMatchObject({ botId: MEMBER_BOT.botId, sessionThreadId: MEMBER_BOT.sessionThreadId });
      expect(getGoat2CachedBots(wire)).toContainEqual(MEMBER_BOT);
      const creates = host.sent.filter((f) => f.type === "create_bot");
      expect(creates).toHaveLength(1);
      expect(creates[0]).not.toHaveProperty("machine");
    })));
  });

  it("does not open a different session for an ID-only create", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        command: () => ({
          type: "command_result", ok: true, value: { botId: MEMBER_BOT.botId, threadId: "different" },
        }),
        subscriptions: { subscribe_cards: [
          { type: "bot_changed", bot: MEMBER_BOT },
          { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
        ] },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      applyGoat2BotsSnapshot(wire, [MAIN_BOT, MEMBER_BOT]);
      const result = yield* Effect.flip(createGoat2Bot(wire, {
        clientRequestId: "mismatch", name: "Ops", avatar: null, purpose: "", defaultModelSelection: null,
      }));
      expect(result.reason).toBe("delivery_failed");
      expect(host.sent.filter((f) => f.type === "create_bot")).toHaveLength(1);
    })));
  });

  it("waits for an ID-only create's live bot_changed without opening another cards feed", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const commands = yield* Queue.unbounded<string>();
      const host = makeHostDouble({
        subscriptions: {
          subscribe_cards: [
            { type: "bot_changed", bot: MAIN_BOT },
            { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
          ],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
        command: (frame) => {
          if (frame.type !== "create_bot") return undefined;
          Queue.offerUnsafe(commands, frame.reqId);
          return { type: "command_result", ok: true, value: { botId: MEMBER_BOT.botId, threadId: MEMBER_BOT.sessionThreadId } };
        },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const events = yield* Queue.unbounded<unknown>();
      yield* subscribeGoat2Shell(wire, {}, { cursorStore: createGoat2ShellCursorStore(), cardUpdateBatchMs: 0 }).pipe(
        Stream.runForEach((event) => Queue.offer(events, event)), Effect.forkScoped,
      );
      yield* Queue.take(events);
      yield* Queue.take(events);
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      const create = yield* createGoat2Bot(wire, {
        clientRequestId: "live", name: "Ops", avatar: null, purpose: "", defaultModelSelection: null,
      }).pipe(Effect.forkScoped);
      yield* Queue.take(commands);
      host.push({ type: "bot_changed", subId: sub?.subId, bot: MEMBER_BOT });
      expect((yield* Fiber.join(create)).bot.botId).toBe(MEMBER_BOT.botId);
      expect(host.sent.filter((f) => f.type === "subscribe_cards")).toHaveLength(1);
    })));
  });

  it("inherits the main bot model when creating without a model", async () => {
    const result = await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: { subscribe_cards: [
          { type: "bot_changed", bot: MEMBER_BOT },
          { type: "bot_changed", bot: MAIN_BOT },
          { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
        ] },
        command: () => ({ type: "command_result", ok: true, value: { bot: MEMBER_BOT } }),
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const created = yield* createGoat2Bot(wire, {
        clientRequestId: "inherit", name: "Ops", avatar: null, purpose: "", defaultModelSelection: null,
      });
      return { created, sent: host.sent };
    })));
    expect(result.created.bot.botId).toBe(MEMBER_BOT.botId);
    expect(result.sent).toEqual(expect.arrayContaining([
      expect.objectContaining({ type: "create_bot", modelSelection: MAIN_BOT.defaultModelSelection }),
    ]));
  });

  it("rejects creation without a model when no bots exist", async () => {
    const result = await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ subscriptions: { subscribe_cards: [
        { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
      ] } });
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* Effect.flip(createGoat2Bot(wire, {
        clientRequestId: "empty", name: "Ops", avatar: null, purpose: "", defaultModelSelection: null,
      }));
    })));
    expect(result.reason).toBe("invalid_input");
  });

  it("uses a member model if the snapshot has no main bot", async () => {
    const sent = await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        subscriptions: { subscribe_cards: [
          { type: "bot_changed", bot: MEMBER_BOT },
          { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
        ] },
        command: () => ({ type: "command_result", ok: true, value: { bot: MEMBER_BOT } }),
      });
      const wire = yield* makeGoat2Wire(host.socket);
      yield* createGoat2Bot(wire, {
        clientRequestId: "member", name: "Ops", avatar: null, purpose: "", defaultModelSelection: null,
      });
      return host.sent;
    })));
    expect(sent).toEqual(expect.arrayContaining([
      expect.objectContaining({ type: "create_bot", modelSelection: MEMBER_BOT.defaultModelSelection }),
    ]));
  });
  it("tracks bot_changed / bot_removed on subscribe_cards and exposes roster, status, and task-change stream", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          let cardsSubId = "";
          const host = makeHostDouble({
            subscriptions: {
              subscribe_cards: (frame) => {
                cardsSubId = frame.subId;
                return [
                  { type: "bot_changed", bot: MAIN_BOT },
                  { type: "bot_changed", bot: MEMBER_BOT },
                  { type: "card_changed", card: BOT_CARD },
                  { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
                ];
              },
              subscribe_projects: [{ type: "projects", projects: [] }],
              subscribe_inbox: [{ type: "inbox", items: [] }],
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          const shellQueue = yield* Queue.unbounded<unknown>();
          const shellFiber = yield* subscribeGoat2Shell(
            wire,
            {},
            { cursorStore: createGoat2ShellCursorStore(), cardUpdateBatchMs: 0 },
          ).pipe(
            Stream.runForEach((item) => Queue.offer(shellQueue, item)),
            Effect.forkScoped,
          );

          // Wait for snapshot + synchronized
          yield* Queue.take(shellQueue);
          yield* Queue.take(shellQueue);

          const taskChangesQueue = yield* Queue.unbounded<{ readonly revision: number }>();
          const taskFiber = yield* subscribeGoat2BotTaskChanges(wire).pipe(
            Stream.runForEach((evt) => Queue.offer(taskChangesQueue, evt)),
            Effect.forkScoped,
          );
          const initialRev = yield* Queue.take(taskChangesQueue);

          const roster1 = yield* listGoat2Bots(wire, {});
          const ensured = yield* ensureGoat2Bot(wire, {});
          const status = yield* getGoat2BotStatus(wire, {});

          host.push({ type: "bot_removed", subId: cardsSubId, botId: "bot-ops" });
          const nextRev = yield* Queue.take(taskChangesQueue);
          const roster2 = yield* listGoat2Bots(wire, {});

          yield* Fiber.interrupt(taskFiber);
          yield* Fiber.interrupt(shellFiber);
          return { roster1, roster2, ensured, status, initialRev, nextRev };
        }),
      ),
    );

    expect(result.roster1.bots.map((b) => b.botId)).toEqual(["main", "bot-ops"]);
    expect(result.roster1.bots[0]).toMatchObject({
      botId: "main",
      role: "main",
      name: "GOAT Bot",
      instructions: "Be concise.",
      sessionThreadId: "t-bot-main",
    });
    expect(result.roster1.bots[1]).toMatchObject({
      botId: "bot-ops",
      role: "member",
      color: "#10B981",
      avatar: "star",
    });
    expect(result.ensured).toMatchObject({ threadId: "t-bot-main" });
    expect(result.status).toMatchObject({ bot: { threadId: "t-bot-main" }, waitingCount: 2 });
    expect(result.nextRev.revision).toBeGreaterThan(result.initialRev.revision);
    expect(result.roster2.bots.map((b) => b.botId)).toEqual(["main"]);
  });

  it("maps createBot, updateBot, listBotNotes, and writeGoat2BotNotes onto wire commands", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "create_bot") {
                return { type: "command_result", ok: true, value: { bot: MEMBER_BOT } };
              }
              if (frame.type === "update_bot") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    bot: {
                      ...MEMBER_BOT,
                      name: frame.name ?? MEMBER_BOT.name,
                      defaultModelSelection: frame.defaultModelSelection ?? MEMBER_BOT.defaultModelSelection,
                      instructions: frame.instructions ?? MEMBER_BOT.instructions ?? "",
                    },
                  },
                };
              }
              if (frame.type === "list_bot_notes" || frame.type === "write_bot_notes") {
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    notes: {
                      revision: "sha-1",
                      notes: [{ index: 0, date: "2026-12-01", text: "Deploy at noon" }],
                      truncated: false,
                    },
                  },
                };
              }
              return { type: "command_result", ok: true };
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          const created = yield* createGoat2Bot(wire, {
            clientRequestId: "bot-create-1",
            name: "Ops Helper",
            avatar: "star",
            purpose: "Monitor deploys",
            color: "#10B981",
            defaultModelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5-mini" },
          });
          const updated = yield* updateGoat2Bot(wire, {
            botId: BotId.make("bot-ops"),
            name: "Ops Lead",
            defaultModelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
            instructions: "Always verify rollouts.",
          });
          const notes = yield* listGoat2BotNotes(wire, { botId: BotId.make("bot-ops") });
          const written = yield* writeGoat2BotNotes(wire, {
            botId: "bot-ops",
            text: "Deploy at noon",
            expectedRevision: "sha-0",
          });
          return { created, updated, notes, written, sent: host.sent };
        }),
      ),
    );

    expect(result.created.bot.botId).toBe("bot-ops");
    expect(result.updated.bot).toMatchObject({
      name: "Ops Lead",
      defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
      instructions: "Always verify rollouts.",
    });
    expect(result.notes.notes).toHaveLength(1);
    expect(result.written.revision).toBe("sha-1");
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "create_bot", clientRequestId: "bot-create-1", name: "Ops Helper" }),
        expect.objectContaining({
          type: "update_bot",
          botId: "bot-ops",
          defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
          instructions: "Always verify rollouts.",
        }),
        expect.objectContaining({ type: "list_bot_notes", botId: "bot-ops" }),
        expect.objectContaining({ type: "write_bot_notes", botId: "bot-ops", expectedRevision: "sha-0" }),
      ]),
    );
  });

  it("refuses clearing defaultModelSelection to null instead of sending a silent no-op update_bot", async () => {
    const res = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true }) });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const err = yield* Effect.flip(
            updateGoat2Bot(wire, {
              botId: BotId.make("main"),
              defaultModelSelection: null,
            }),
          );
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(res.err.reason).toBe("invalid_input");
    expect(res.sent).toHaveLength(0);
  });

  it("sets and clears the paired bot's work machine and reports ignored writes", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        command: (frame) => {
          const bot = frame.type === "update_bot" && frame.defaultWorkMachineId === "desk"
            ? { ...MEMBER_BOT, defaultWorkMachineId: "desk" }
            : MEMBER_BOT;
          return { type: "command_result", ok: true, value: { bot } };
        },
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const botId = BotId.make(MEMBER_BOT.botId);
      const saved = yield* updateGoat2Bot(wire, { botId, defaultWorkMachineId: "desk" });
      expect(saved.bot.defaultWorkMachineId).toBe("desk");
      const cleared = yield* updateGoat2Bot(wire, { botId, defaultWorkMachineId: null });
      expect(cleared.bot).not.toHaveProperty("defaultWorkMachineId");
      yield* updateGoat2Bot(wire, { botId, name: "Ops" });
      const ignored = yield* Effect.flip(updateGoat2Bot(wire, { botId, defaultWorkMachineId: "other" }));
      expect(ignored).toMatchObject({ reason: "delivery_failed", deliverableProblem: expect.stringMatching(/update/i) });
      const updates = host.sent.filter((f) => f.type === "update_bot");
      expect(updates.map((f) => f.defaultWorkMachineId)).toEqual(["desk", null, undefined, "other"]);
      expect(updates[2]).not.toHaveProperty("defaultWorkMachineId");
      expect(updates[0]).not.toHaveProperty("machine");
    })));
  });

  it("sends excludeSharedMemory in update_bot only when given and reads it back from the host's bot", async () => {
    expect(toV1BotProfile(MEMBER_BOT, "machine")).not.toHaveProperty("excludeSharedMemory");
    expect(
      toV1BotProfile({ ...MEMBER_BOT, excludeSharedMemory: true }, "machine").excludeSharedMemory,
    ).toBe(true);
    const res = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) =>
              frame.type === "update_bot"
                ? {
                    type: "command_result",
                    ok: true,
                    value: {
                      bot: {
                        ...MEMBER_BOT,
                        ...(frame.excludeSharedMemory === true ? { excludeSharedMemory: true } : {}),
                      },
                    },
                  }
                : { type: "command_result", ok: true },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const isolated = yield* updateGoat2Bot(wire, {
            botId: BotId.make("bot-ops"),
            excludeSharedMemory: true,
          });
          const shared = yield* updateGoat2Bot(wire, {
            botId: BotId.make("bot-ops"),
            excludeSharedMemory: false,
          });
          const renamed = yield* updateGoat2Bot(wire, { botId: BotId.make("bot-ops"), name: "Ops" });
          return { isolated, shared, renamed, sent: host.sent.filter((f) => f.type === "update_bot") };
        }),
      ),
    );
    expect(res.isolated.bot.excludeSharedMemory).toBe(true);
    expect(res.shared.bot).not.toHaveProperty("excludeSharedMemory");
    expect(res.sent.map((frame) => (frame as { excludeSharedMemory?: boolean }).excludeSharedMemory)).toEqual([
      true,
      false,
      undefined,
    ]);
    expect(res.sent[2]).not.toHaveProperty("excludeSharedMemory");
  });

  it("preserves and sends a bot runtime mode", async () => {
    expect(toV1BotProfile({ ...MEMBER_BOT, runtimeMode: "auto" }, "machine")).toHaveProperty("runtimeMode", "auto");
    const result = await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ command: (frame) => frame.type === "update_bot"
        ? { type: "command_result", ok: true, value: { bot: { ...MEMBER_BOT, ...(frame.runtimeMode !== undefined ? { runtimeMode: frame.runtimeMode } : {}) } } }
        : { type: "command_result", ok: true } });
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      const updated = yield* updateGoat2Bot(wire, { botId: BotId.make("bot-ops"), runtimeMode: "auto" });
      return { updated, sent: host.sent };
    })));
    expect(result.sent).toContainEqual(expect.objectContaining({ type: "update_bot", runtimeMode: "auto" }));
    expect(result.updated.bot.runtimeMode).toBe("auto");
  });

  it("maps archivedAt to state: 'deleted' and wires channel.deleteBot / channel.restoreBot to archive_bot / restore_bot", async () => {
    const active = toV1BotProfile(MEMBER_BOT, "machine");
    expect(active.state).toBe("active");
    const archived = toV1BotProfile(
      { ...MEMBER_BOT, archivedAt: "2026-12-02T01:02:03.000Z" },
      "machine",
    );
    expect(archived.state).toBe("deleted");

    const methods = registerGoat2BotMethods();
    expect(typeof methods[CHANNEL_GATEWAY_WS_METHODS.deleteBot]).toBe("function");
    expect(typeof methods[CHANNEL_GATEWAY_WS_METHODS.restoreBot]).toBe("function");

    const res = await run(
      Effect.scoped(
        Effect.gen(function* () {
          let failBusy = false;
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "archive_bot") {
                if (failBusy) {
                  return {
                    type: "command_result",
                    ok: false,
                    error: {
                      code: "conflict",
                      reason: "bot_busy",
                      message: "Bot has active runs",
                      retryable: false,
                    },
                  };
                }
                return {
                  type: "command_result",
                  ok: true,
                  value: { bot: { ...MEMBER_BOT, archivedAt: "2026-12-02T01:02:03.000Z" } },
                };
              }
              if (frame.type === "restore_bot") {
                return {
                  type: "command_result",
                  ok: true,
                  value: { bot: MEMBER_BOT },
                };
              }
              return { type: "command_result", ok: true };
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          // A command reply updates one row. Start with an authoritative roster.
          applyGoat2BotsSnapshot(wire, [MAIN_BOT, MEMBER_BOT]);
          const archivedRes = yield* archiveGoat2Bot(wire, { botId: BotId.make("bot-ops") });
          const afterArchive = yield* listGoat2Bots(wire, {});
          const restoredRes = yield* restoreGoat2Bot(wire, { botId: BotId.make("bot-ops") });
          const afterRestore = yield* listGoat2Bots(wire, {});

          failBusy = true;
          const busyErr = yield* Effect.flip(
            archiveGoat2Bot(wire, { botId: BotId.make("bot-ops") }),
          );
          return { archivedRes, afterArchive, restoredRes, afterRestore, busyErr, sent: host.sent };
        }),
      ),
    );

    expect(res.archivedRes.bot.state).toBe("deleted");
    expect(res.afterArchive.bots.find((b) => b.botId === "bot-ops")?.state).toBe("deleted");
    expect(res.restoredRes.bot.state).toBe("active");
    expect(res.afterRestore.bots.find((b) => b.botId === "bot-ops")?.state).toBe("active");
    expect(res.busyErr.reason).toBe("bot_busy");
    expect(res.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "archive_bot", botId: "bot-ops" }),
        expect.objectContaining({ type: "restore_bot", botId: "bot-ops" }),
      ]),
    );
  });

  it("waits for initial cards_caught_up snapshot in listGoat2Bots without returning an empty race or hanging on wire close", async () => {
    // 1. Shell subscription in flight: listGoat2Bots waits until cards_caught_up arrives.
    const delayedRes = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            onSend: (frame, { push }) => {
              if (frame.type === "subscribe_cards") {
                const subId = frame.subId;
                // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
                setTimeout(() => {
                  push({ type: "bot_changed", subId, bot: MAIN_BOT });
                  push({ type: "bot_changed", subId, bot: MEMBER_BOT });
                  push({ type: "card_changed", subId, card: BOT_CARD });
                  push({ type: "cards_caught_up", subId, cursor: { epoch: "1", cardSeq: 1 } });
                }, 40);
              }
            },
            subscriptions: {
              subscribe_projects: [{ type: "projects", projects: [] }],
              subscribe_inbox: [{ type: "inbox", items: [] }],
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const shellFiber = yield* subscribeGoat2Shell(
            wire,
            {},
            { cursorStore: createGoat2ShellCursorStore(), cardUpdateBatchMs: 0 },
          ).pipe(Stream.runDrain, Effect.forkScoped);
          // Let the forked shell fiber open subscribe_cards while the 40ms snapshot is still in flight.
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep("5 millis");
          const roster = yield* listGoat2Bots(wire, {});
          yield* Fiber.interrupt(shellFiber);
          return { roster, cardsSubCount: host.sent.filter((f) => f.type === "subscribe_cards").length };
        }),
      ),
    );
    expect(delayedRes.roster.bots.map((b) => b.botId)).toEqual(["main", "bot-ops"]);
    expect(delayedRes.cardsSubCount).toBe(1);

    // 2. Standalone listGoat2Bots (no shell started): bootstraps via one-shot subscribe_cards.
    const standaloneRes = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            subscriptions: {
              subscribe_cards: [
                { type: "bot_changed", bot: MAIN_BOT },
                { type: "card_changed", card: BOT_CARD },
                { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 1 } },
              ],
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const roster = yield* listGoat2Bots(wire, {});
          return { roster, sent: host.sent };
        }),
      ),
    );
    expect(standaloneRes.roster.bots.map((b) => b.botId)).toEqual(["main"]);
    expect(standaloneRes.sent.some((f) => f.type === "unsubscribe")).toBe(true);

    // 3. Wire closes while waiting for initial snapshot -> fails cleanly with adapter_unavailable.
    const closedErr = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            onSend: (frame, { drop }) => {
              if (frame.type === "subscribe_cards") {
                // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
                setTimeout(() => drop(1006, "closed mid-snapshot"), 15);
              }
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          return yield* Effect.flip(listGoat2Bots(wire, {}));
        }),
      ),
    );
    expect(closedErr.reason).toBe("adapter_unavailable");
  });

  it("resolves canonical projectId in botRefFor instead of bare 'goat2-folder:'", async () => {
    const PROJECT_BOT_CARD: ThreadCard = {
      ...BOT_CARD,
      id: "t-bot-ops",
      botId: "bot-ops",
      projectId: "proj-real-42",
      engine: { ...BOT_CARD.engine, cwd: "/work/app" },
    };
    const res = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            subscriptions: {
              subscribe_cards: [
                { type: "bot_changed", bot: MAIN_BOT },
                { type: "bot_changed", bot: MEMBER_BOT },
                { type: "card_changed", card: BOT_CARD },
                { type: "card_changed", card: PROJECT_BOT_CARD },
                { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 2 } },
              ],
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          const mainRef = yield* ensureGoat2Bot(wire, {});
          const opsStatus = yield* getGoat2BotStatus(wire, { botId: BotId.make("bot-ops") });
          return { mainRef, opsStatus };
        }),
      ),
    );
    expect(res.mainRef.projectId).toBe("goat2-folder:/repo");
    expect(res.opsStatus.bot?.projectId).toBe("proj-real-42");

    // Fallback when no card metadata exists yet: never bare "goat2-folder:".
    const fallbackRes = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            subscriptions: {
              subscribe_cards: [
                { type: "bot_changed", bot: MAIN_BOT },
                { type: "cards_caught_up", cursor: { epoch: "1", cardSeq: 0 } },
              ],
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          return yield* ensureGoat2Bot(wire, {});
        }),
      ),
    );
    expect(fallbackRes.projectId).toBe("goat2-folder:/");
    expect(fallbackRes.projectId).not.toBe("goat2-folder:");
  });
});

it("round trips a main profile edit, preserves its photo on rename and restores the selected preset on removal", async () => {
  const image = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
  await run(Effect.scoped(Effect.gen(function* () {
    let profile = MAIN_BOT;
    const host = makeHostDouble({ command: (frame) => {
      if (frame.type !== "update_bot") throw new Error("Unexpected command");
      profile = { ...profile, name: frame.name ?? profile.name, purpose: frame.purpose ?? profile.purpose,
        face: frame.face ?? profile.face };
      return { type: "command_result", ok: true, value: { bot: profile } };
    } });
    const wire = yield* makeGoat2Wire(host.socket);
    yield* wire.hello;
    applyGoat2BotsSnapshot(wire, [MAIN_BOT]);
    const botId = BotId.make("main");
    yield* updateGoat2Bot(wire, { botId, avatarImageUrl: image, avatarCrop: "rounded" });
    yield* updateGoat2Bot(wire, { botId, name: "Review", purpose: "Check builds" });
    expect((yield* listGoat2Bots(wire, {})).bots[0]).toMatchObject({
      name: "Review", purpose: "Check builds", avatarImageUrl: image, avatarCrop: "rounded",
    });
    yield* updateGoat2Bot(wire, { botId, avatar: "bean", avatarImageUrl: null });
    const updated = (yield* listGoat2Bots(wire, {})).bots[0];
    expect(updated?.avatar).toBe("bean");
    expect(updated?.avatarImageUrl).toBeUndefined();
    expect(updated?.avatarCrop).toBeUndefined();
  })));
});

describe("updateGoat2Bot through a secondary (a phone paired to a machine that is not the Hub)", () => {
  const owner = { clusterId: "cluster", nodeId: "hub-node", generation: "7", rosterRevision: "4" };
  const model = { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5-mini" };

  it("sends only the model, naming the Hub and the owner the phone saw, and keeps the answer out of this host's bots", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const saved: Goat2BotProfile = { ...MAIN_BOT, defaultModelSelection: { instanceId: "codex", model: "gpt-5-mini" } };
      const host = makeHostDouble({
        command: (frame) =>
          frame.type === "update_bot" ? { type: "command_result", ok: true, value: { bot: saved } } : undefined,
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const reply = yield* updateGoat2Bot(wire, {
        botId: BotId.make("main"),
        defaultModelSelection: model,
        expectedPoolOwner: { ...owner },
      });
      const sent = host.sent.filter((frame) => frame.type === "update_bot");
      expect(sent).toHaveLength(1);
      expect(sent[0]).toMatchObject({
        botId: "main",
        defaultModelSelection: { instanceId: "codex", model: "gpt-5-mini" },
        machine: { nodeId: "hub-node", name: "hub-node" },
        expectedPoolOwner: owner,
      });
      expect(Object.keys(sent[0]!).sort()).toEqual(
        ["botId", "clientRequestId", "defaultModelSelection", "expectedPoolOwner", "machine", "reqId", "type"],
      );
      expect(reply.bot.defaultModelSelection).toMatchObject({ model: "gpt-5-mini" });
      expect(getGoat2CachedBots(wire)).toEqual([]);

      // Anything beyond the model is refused before a frame leaves.
      for (const extra of [{ name: "Renamed" }, { instructions: "Other" }, { finalConfirm: true }, { defaultWorkMachineId: "desk" }]) {
        const refused = yield* Effect.flip(
          updateGoat2Bot(wire, { botId: BotId.make("main"), defaultModelSelection: model, expectedPoolOwner: owner, ...extra }),
        );
        expect(refused).toMatchObject({ reason: "invalid_input" });
      }
      const noModel = yield* Effect.flip(updateGoat2Bot(wire, { botId: BotId.make("main"), expectedPoolOwner: owner }));
      expect(noModel).toMatchObject({ reason: "invalid_input" });
      expect(host.sent.filter((frame) => frame.type === "update_bot")).toHaveLength(1);
    })));
  });

  it("keeps the plain local update when the owner is the paired host itself", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        command: (frame) =>
          frame.type === "update_bot" ? { type: "command_result", ok: true, value: { bot: MAIN_BOT } } : undefined,
      });
      const wire = yield* makeGoat2Wire(host.socket);
      yield* updateGoat2Bot(wire, {
        botId: BotId.make("main"),
        defaultModelSelection: model,
        expectedPoolOwner: { ...owner, nodeId: "machine" },
      });
      const sent = host.sent.find((frame) => frame.type === "update_bot");
      expect(sent).not.toHaveProperty("machine");
      expect(sent).not.toHaveProperty("expectedPoolOwner");
    })));
  });
});

describe("updateGoat2Bot through a secondary keeps the paired host's refusal", () => {
  it("passes an older Hub's remote_outdated words through as the problem", async () => {
    await run(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({
        command: (frame) =>
          frame.type === "update_bot"
            ? {
                type: "command_result",
                ok: false,
                error: {
                  code: "failed_precondition",
                  reason: "remote_outdated",
                  message: "Hub runs an older GOAT 2; update it to set up its bots and channels from this machine",
                  retryable: false,
                },
              }
            : undefined,
      });
      const wire = yield* makeGoat2Wire(host.socket);
      const error = yield* Effect.flip(
        updateGoat2Bot(wire, {
          botId: BotId.make("main"),
          defaultModelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5-mini" },
          expectedPoolOwner: { clusterId: "cluster", nodeId: "hub-node", generation: "7", rosterRevision: "4" },
        }),
      );
      expect(error).toMatchObject({
        reason: "delivery_failed",
        deliverableProblem: "Hub runs an older GOAT 2; update it to set up its bots and channels from this machine",
      });
    })));
  });
});
