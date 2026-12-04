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
