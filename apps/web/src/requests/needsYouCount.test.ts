import { describe, expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { needsYouCount } from "./needsYouCount.ts";

const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "thread", id, "2026-11-29T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "~" }),
  ...patch,
});

describe("needsYouCount (structure/71)", () => {
  it("counts every open ask, a child's approval and sign-in included while its parent is running", () => {
    const parent = card("p", { kind: "bot", status: "running" });
    const approval = card("a", { parent: { threadId: parent.id } as ThreadCard["parent"], openAsks: 1, needsYou: { kind: "approval", summary: "run" } as ThreadCard["needsYou"] });
    const signin = card("s", { parent: { threadId: parent.id } as ThreadCard["parent"], openAsks: 1, needsYou: { kind: "signin", summary: "sign in" } as ThreadCard["needsYou"] });
    expect(needsYouCount([parent, approval, signin])).toBe(2);
  });
  it("keeps an archived thread's open asks", () => {
    expect(needsYouCount([card("x", { archivedAt: "2026-11-29T01:00:00Z", openAsks: 2 })])).toBe(2);
  });
  it("counts a resend on top of the asks, and an older host's needsYou as one", () => {
    expect(needsYouCount([card("r", { openAsks: 1, needsYou: { kind: "resend", summary: "resend?" } as ThreadCard["needsYou"] })])).toBe(2);
    expect(needsYouCount([card("o", { needsYou: { kind: "question", summary: "?" } as ThreadCard["needsYou"] })])).toBe(1);
  });
});
