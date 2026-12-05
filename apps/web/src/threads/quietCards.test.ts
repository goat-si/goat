import { describe, expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { quietCardsEqual, sameApartFromStreaming } from "./quietCards.ts";

// GOAT 1 sameApartFromStreaming (packages/client-runtime/src/state/threadShell.ts:117-142 @ 916b5ccc1b2), on cards.
const running = (patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard("t", "user", "Task", "2026-12-05T00:00:00.000Z", { botId: null, parent: null, model: "m", cwd: "/w" }),
  status: "running", appliedSeq: 4, cardSeq: 10, latestAnswerExcerpt: "First answer.", ...patch,
});
/** A card as a new frame decodes it: every nested object new. */
const wire = (card: ThreadCard): ThreadCard => JSON.parse(JSON.stringify(card)) as ThreadCard;

describe("quiet cards (sidebar keeps a running thread's card while only its streaming fields move)", () => {
  it("ignores a running thread's routine frame, nested objects decoded afresh", () => {
    const before = running();
    const after = wire({ ...before, updatedAt: "2026-12-05T00:00:09.000Z", appliedSeq: 9, cardSeq: 31, latestAnswerExcerpt: "Second answer." });
    expect(sameApartFromStreaming(before, after)).toBe(true);
    expect(quietCardsEqual({ t: before }, { t: after })).toBe(true);
  });

  it("counts the first answer, a status change, any other field, and threads that are not running", () => {
    const before = running({ latestAnswerExcerpt: "" });
    expect(sameApartFromStreaming(before, { ...before, latestAnswerExcerpt: "Now answered." })).toBe(false);
    expect(sameApartFromStreaming(running(), { ...running(), status: "needs_you" })).toBe(false);
    expect(sameApartFromStreaming(running(), { ...running(), title: "Renamed" })).toBe(false);
    expect(sameApartFromStreaming(running(), { ...running(), children: { running: 1, total: 1 } })).toBe(false);
    const idle = { ...running(), status: "idle" as const };
    expect(sameApartFromStreaming(idle, { ...idle, cardSeq: 99 })).toBe(false);
    expect(sameApartFromStreaming(running(), { ...running(), pinnedAt: "2026-12-05T00:00:01.000Z" })).toBe(false);
  });

  it("is not equal when a card is added or removed", () => {
    const a = running();
    const b = { ...running(), id: "u" };
    expect(quietCardsEqual({ t: a }, { t: a, u: b })).toBe(false);
    expect(quietCardsEqual({ t: a, u: b }, { t: a })).toBe(false);
    expect(quietCardsEqual({ t: a, u: b }, { t: a, v: b })).toBe(false);
  });
});

