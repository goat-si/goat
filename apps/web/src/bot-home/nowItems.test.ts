import { describe, expect, it } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import type { ThreadCard } from "../host/wire.ts";
import { NOW_STRIP_MAX, nowItems } from "./nowItems.ts";

const card = (id: string, patch: Partial<ThreadCard>): ThreadCard => ({
  ...blankCard(id, "user", id, "2026-11-30T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/w" }),
  cardSeq: 1,
  ...patch,
});
const asks = (id: string, at: string): ThreadCard => card(id, { status: "needs_you", needsYou: { kind: "question", summary: "Q " + id } as ThreadCard["needsYou"], needsYouAt: at });
const runs = (id: string, at: string): ThreadCard => card(id, { status: "running", lastActivityAt: at });
const map = (...cs: ThreadCard[]) => Object.fromEntries(cs.map((c) => [c.id, c]));

describe("nowItems (owner 2026-11-30: the bot home's Now strip)", () => {
  it("lists what needs the person first, oldest first, then running threads, most recently active first, at most three", () => {
    const items = nowItems(map(runs("r1", "2026-11-30T01:00:00Z"), asks("a2", "2026-11-30T02:00:00Z"), asks("a1", "2026-11-30T01:00:00Z"), runs("r2", "2026-11-30T03:00:00Z")));
    expect(items.map((i) => i.kind + ":" + i.card.id)).toEqual(["needs-you:a1", "needs-you:a2", "running:r2"]);
    expect(items[0]).toMatchObject({ question: "Q a1" });
    expect(NOW_STRIP_MAX).toBe(3);
  });
  it("is empty (the strip hides) when nothing needs the person and nothing runs; archived, fenced and side chats stay out", () => {
    expect(nowItems(map(card("idle", {}), card("done", { status: "failed" })))).toEqual([]);
    expect(nowItems(map(
      { ...asks("arch", "2026-11-30T01:00:00Z"), archivedAt: "2026-11-30T02:00:00Z" },
      { ...runs("fenced", "2026-11-30T01:00:00Z"), fenced: { at: "2026-11-30T01:00:00Z", reason: "log_write_failed" } } as ThreadCard,
      { ...runs("side", "2026-11-30T01:00:00Z"), sideChatOf: "main" },
    ))).toEqual([]);
  });
});
