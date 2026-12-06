// The Threads list leaves bot conversations out unless this device's "Show bot conversations in Threads" is on (S2e, D5).
import { describe, expect, it } from "vitest";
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
    // Finished coding work is an ordinary thread again.
    "t-coding-done": card("t-coding-done", "user", { botWorkKind: "coding", launchedBy: launchedBy("t-bot") }),
    "t-coding-done-sub": card("t-coding-done-sub", "user", { parent: parentOf("t-coding-done") }),
  };

  it("keeps a bot's non-coding children and its running coding work out by default", () => {
    expect(Object.keys(listCardsOf(family, ui, new Set())).sort()).toEqual(["t-coding-done", "t-coding-done-sub", "t-user", "t-user-child"]);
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
