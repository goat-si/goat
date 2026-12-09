// The Threads list leaves bot conversations out unless this device's "Show bot conversations in Threads" is on (S2e, D5).
import { describe, expect, it } from "vitest";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { listCardsOf } from "./ThreadMode.tsx";

function card(id: string, kind: ThreadCard["kind"], extra: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id, kind, title: id, projectId: null, botId: kind === "bot" ? "scout" : null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "~" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "followup", archivedAt: null, updatedAt: "2026-12-01T10:00:00.000Z", epoch: "e1", appliedSeq: 0, cardSeq: 1, ...extra,
  } as ThreadCard;
}

const cards = {
  "t-user": card("t-user", "user"),
  "t-bot": card("t-bot", "bot"),
  "t-bot-old": card("t-bot-old", "bot", { archivedAt: "2026-11-30T10:00:00.000Z" }),
  "t-user-old": card("t-user-old", "user", { archivedAt: "2026-11-30T10:00:00.000Z" }),
};
const ui = { readPositions: {}, firstSeenAnswers: {}, hostReadState: false, threadId: null };

describe("Threads list and bot conversations", () => {
  it("hides bot conversations by default, as before", () => {
    expect(Object.keys(listCardsOf(cards, ui, new Set()))).toEqual(["t-user"]);
    expect(Object.keys(listCardsOf(cards, ui, new Set(), false))).toEqual(["t-user"]);
  });

  it("shows active bot conversations only when this device opts in", () => {
    expect(Object.keys(listCardsOf(cards, ui, new Set(), true)).sort()).toEqual(["t-bot", "t-user"]);
  });
});

describe("Threads list and a bot's child threads (S2c-web, D5)", () => {
  const launchedBy = (threadId: string) =>
    ({ kind: "launch", threadId, environmentId: null, environmentLabel: null, threadTitle: null }) as NonNullable<ThreadCard["launchedBy"]>;
  const parentOf = (threadId: string) => ({ threadId, byItemId: "item-1" }) as ThreadCard["parent"];
  const family = {
    "t-user": card("t-user", "user"),
    "t-user-child": card("t-user-child", "user", { parent: parentOf("t-user") }),
    "t-bot": card("t-bot", "bot"),
    // A Slack conversation the bot started: no work kind (pre-S1b or a conversation), so it counts as the bot's.
    "t-slack": card("t-slack", "user", { launchedBy: launchedBy("t-bot") }),
    "t-slack-sub": card("t-slack-sub", "user", { parent: parentOf("t-slack") }),
    "t-general": card("t-general", "user", { botWorkKind: "general", launchedBy: launchedBy("t-bot") }),
    // Running coding work lives in the "Bots · N running" fold, its subagents with it.
    "t-coding-live": card("t-coding-live", "user", { botWorkKind: "coding", activeRunId: "run-1", launchedBy: launchedBy("t-bot") }),
    "t-coding-live-sub": card("t-coding-live-sub", "user", { parent: parentOf("t-coding-live") }),
    // Finished coding work is still the bot's: hidden while bot conversations are, listed when they are shown.
    "t-coding-done": card("t-coding-done", "user", { botWorkKind: "coding", launchedBy: launchedBy("t-bot") }),
    "t-coding-done-sub": card("t-coding-done-sub", "user", { parent: parentOf("t-coding-done") }),
  };

  it("keeps every bot conversation out by default: its children, its running coding work and its finished coding work", () => {
    // Before: a coding thread whose run ended (and its subagents) leaked into Priority/Threads after the fold's hold.
    expect(Object.keys(listCardsOf(family, ui, new Set())).sort()).toEqual(["t-user", "t-user-child"]);
    // The same once the fold's hold has ended (its membership is empty).
    expect(Object.keys(listCardsOf(family, ui, new Set(), false, family, new Set())).sort()).toEqual(["t-user", "t-user-child"]);
  });

  it("keeps a bot's finished coding work on another machine out by default, idle, failed or asking", () => {
    const peer = { nodeId: "n-peer", name: "lidge" };
    const remote = (id: string, extra: Partial<ThreadCard> = {}) => card(id, "user", {
      machine: peer, botWorkKind: "coding", launchedBy: { ...launchedBy("t-bot"), environmentId: "this-mac" }, ...extra,
    });
    const all = [card("t-bot", "bot"), card("t-user", "user"), remote("t-r1"), remote("t-r2", { status: "failed" }), remote("t-r3", { needsYou: { kind: "question" } as unknown as ThreadCard["needsYou"] }),
      card("t-r1-sub", "user", { machine: peer, parent: parentOf("t-r1") })];
    const cards = Object.fromEntries(all.map((c) => [threadKey(c.id, c.machine), c]));
    expect(Object.keys(listCardsOf(cards, ui, new Set(), false, cards, new Set(), "this-mac"))).toEqual(["t-user"]);
    // Shown: every one of them is listed (none runs, so the fold has none).
    expect(Object.keys(listCardsOf(cards, ui, new Set(), true, cards, new Set(), "this-mac")).sort())
      .toEqual(Object.keys(cards).sort());
  });

  it("lists every one of them when this device shows bot conversations, except what the fold shows", () => {
    // The fold still draws running coding work, so the list leaves it (and its subagents) to the fold: never in both.
    const inFold = new Set(["t-coding-live", "t-coding-live-sub"]);
    expect(Object.keys(listCardsOf(family, ui, new Set(), true)).sort()).toEqual(Object.keys(family).filter((k) => !inFold.has(k)).sort());
    // A thread the fold holds between two turns stays with the fold too.
    const held = { ...family, "t-coding-done": card("t-coding-done", "user", { botWorkKind: "coding", launchedBy: launchedBy("t-bot") }) };
    const shown = Object.keys(listCardsOf(held, ui, new Set(), true, held, new Set(["t-coding-done"])));
    expect(shown).not.toContain("t-coding-done");
    expect(shown).not.toContain("t-coding-done-sub");
    expect(shown).toContain("t-coding-live");
  });
});
