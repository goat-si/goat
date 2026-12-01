import { describe, expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { needsYouCount } from "./needsYouCount.ts";

const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "thread", id, "2026-11-29T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "~" }),
  ...patch,
});

describe("needsYouCount (docs/structure/71)", () => {
  it("counts every open ask, a child's approval and sign-in included while its parent is running", () => {
    const parent = card("p", { kind: "bot", status: "running" });
    const approval = card("a", { parent: { threadId: parent.id } as ThreadCard["parent"], openAsks: 1, needsYou: { kind: "approval", summary: "run" } as ThreadCard["needsYou"] });
    const signin = card("s", { parent: { threadId: parent.id } as ThreadCard["parent"], openAsks: 1, needsYou: { kind: "signin", summary: "sign in" } as ThreadCard["needsYou"] });
    expect(needsYouCount([parent, approval, signin])).toBe(2);
  });
  it("keeps an archived thread's open asks", () => {
    expect(needsYouCount([card("x", { archivedAt: "2026-11-29T01:00:00Z", openAsks: 2 })])).toBe(2);
  });
  it("counts open resends on top of the asks (card.openResends), and a waiting card without counts as one", () => {
    expect(needsYouCount([card("r", { openAsks: 1, openResends: 1, needsYou: { kind: "resend", summary: "resend?" } as ThreadCard["needsYou"] })])).toBe(2);
    // Two resends where the card's newest request is a question: both still count (the card showed only its newest before).
    expect(needsYouCount([card("q", { openAsks: 1, openResends: 2, needsYou: { kind: "question", summary: "?" } as ThreadCard["needsYou"] })])).toBe(3);
    expect(needsYouCount([card("o", { needsYou: { kind: "question", summary: "?" } as ThreadCard["needsYou"] })])).toBe(1);
    expect(needsYouCount([card("w", { status: "needs_you" })])).toBe(1);
  });
  it("never counts a usage limit (docs/structure/71 §1: the needs-you strip only)", () => {
    expect(needsYouCount([card("u", { status: "needs_you", needsYou: { kind: "usage_limit", summary: "Limit reached" } as ThreadCard["needsYou"] })])).toBe(0);
  });
});
