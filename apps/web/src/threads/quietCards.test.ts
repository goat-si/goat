import { describe, expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { quietCardsEqual, quietForSidebar, sameApartFromStreaming } from "./quietCards.ts";
import { listCardsOf } from "./ThreadMode.tsx";
import { excerptKey } from "./readState.ts";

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

  // PERF-P0-05: a running thread the list folds out of sight may also move its context usage, unless the same frame
  // moves what read state reads (readState.ts isThreadUnread: the answer, a later applied seq).
  it("holds a folded thread's context usage unless the frame moves its read state", () => {
    const before = running({ contextUsage: { usedTokens: 1 } as NonNullable<ThreadCard["contextUsage"]> });
    const usage = (patch: Partial<ThreadCard>) => wire({ ...before, contextUsage: { usedTokens: 2 } as NonNullable<ThreadCard["contextUsage"]>, cardSeq: 11, ...patch });
    expect(quietForSidebar(before, usage({}), true)).toBe(true);
    expect(quietForSidebar(before, usage({ appliedSeq: 3 }), true)).toBe(true);
    expect(quietForSidebar(before, usage({}), false)).toBe(false);
    expect(quietForSidebar(before, usage({ latestAnswerExcerpt: "Second answer." }), true)).toBe(false);
    expect(quietForSidebar(before, usage({ appliedSeq: 5 }), true)).toBe(false);
    expect(quietForSidebar(before, usage({ status: "needs_you" }), true)).toBe(false);
    expect(quietCardsEqual({ t: before }, { t: usage({}) }, new Set(["t"]))).toBe(true);
    expect(quietCardsEqual({ t: before }, { t: usage({}) })).toBe(false);
  });
});


describe("the sidebar's read marks with quiet cards (light check P2 on 4be333cdd)", () => {
  it("decides unread on the live card: reading a running thread clears its mark while its row keeps the quiet card", () => {
    const quiet = { ...running({ latestAnswerExcerpt: "First answer." }), id: "t" };
    const live = { ...quiet, latestAnswerExcerpt: "Third answer.", appliedSeq: 12, cardSeq: 40 };
    // The person opened the running thread after its third answer, then went elsewhere: the read mark holds that answer.
    const ui = { readPositions: { t: { seq: 12, excerpt: excerptKey("Third answer.") } }, firstSeenAnswers: {}, hostReadState: false, threadId: null };
    const shown = listCardsOf({ t: quiet }, ui, new Set(), false, { t: live });
    expect(shown.t?.unread ?? false).toBe(false);
    expect(shown.t?.latestAnswerExcerpt).toBe("First answer.");
    // Without the live card (before this fix) the quiet card's older answer read as unread.
    expect(listCardsOf({ t: quiet }, ui, new Set(), false).t?.unread).toBe(true);
  });
});

