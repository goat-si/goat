import {
  BotId,
  ProviderInstanceId,
} from "@goat/contracts";
import type { BotProfile as Goat2BotProfile, ThreadCard } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import {
  createGoat2Bot,
  ensureGoat2Bot,
  getGoat2BotStatus,
  listGoat2BotNotes,
  listGoat2Bots,
  subscribeGoat2BotTaskChanges,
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

describe("GOAT 2 bot frames and channel bot methods", () => {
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
});
