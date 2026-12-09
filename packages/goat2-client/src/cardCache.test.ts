import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { selectCachedCards, selectCachedThreads } from "./cardCache.ts";
import { threadKey } from "./threadIdentity.ts";

const card = (id: string, updatedAt: string, over: Record<string, unknown> = {}): ThreadCard =>
  ({ id, updatedAt, status: "idle", kind: "thread", ...over }) as unknown as ThreadCard;
const byKey = (cards: ThreadCard[]) => Object.fromEntries(cards.map((c) => [threadKey(c.id, c.machine), c]));

describe("selectCachedCards", () => {
  it("returns the same map at or under the cap", () => {
    const cards = byKey([card("a", "1"), card("b", "2")]);
    expect(selectCachedCards(cards, 2)).toBe(cards);
    expect(selectCachedCards({}, 0)).toEqual({});
  });

  it("keeps waiting, bot and pinned cards first, then running ones, then the newest of the rest", () => {
    const cards = byKey([
      card("old-idle", "2026-01-01"),
      card("new-idle", "2026-06-01"),
      card("running-old", "2026-01-02", { status: "running" }),
      card("running-new", "2026-05-01", { status: "running" }),
      card("needs", "2026-01-03", { status: "needs_you" }),
      card("bot", "2025-01-01", { kind: "bot" }),
      card("pinned", "2025-02-01", { pinnedAt: "2025-02-01" }),
      card("asks", "2025-03-01", { openAsks: 1 }),
      card("resends", "2025-04-01", { openResends: 2 }),
      card("zero-asks", "2026-07-01", { openAsks: 0, pinnedAt: null }),
    ]);
    expect(Object.keys(selectCachedCards(cards, 5))).toEqual(["needs", "resends", "asks", "pinned", "bot"]);
    expect(Object.keys(selectCachedCards(cards, 7))).toEqual(["needs", "resends", "asks", "pinned", "bot", "running-new", "running-old"]);
    expect(Object.keys(selectCachedCards(cards, 9))).toEqual([
      "needs", "resends", "asks", "pinned", "bot", "running-new", "running-old", "zero-asks", "new-idle",
    ]);
  });

  it("breaks updatedAt ties by id (descending) and keys remote cards by machine", () => {
    const machine = { nodeId: "n1", name: "N1" };
    const cards = byKey([card("a", "same"), card("b", "same"), card("c", "same", { machine })]);
    const picked = selectCachedCards(cards, 2);
    expect(Object.keys(picked)).toEqual([threadKey("c", machine), "b"]);
    expect(picked[threadKey("c", machine)]?.id).toBe("c");
  });
});

describe("selectCachedThreads", () => {
  const view = (threadId: string, lines: number) => ({ threadId, lines: Array.from({ length: lines }, (_, i) => i) });

  it("keeps threads with lines, newest card first, ties and cardless threads by id descending, up to the cap", () => {
    const cards = { a: card("a", "2026-01-01"), b: card("b", "2026-03-01"), c: card("c", "2026-02-01"), d: card("d", "2026-02-01") };
    const threads = [view("a", 1), view("b", 0), view("c", 2), view("d", 3), view("x", 1), view("y", 1)];
    expect(selectCachedThreads(threads, cards, 10).map((t) => t.threadId)).toEqual(["d", "c", "a", "y", "x"]);
    expect(selectCachedThreads(threads, cards, 2).map((t) => t.threadId)).toEqual(["d", "c"]);
    expect(selectCachedThreads(threads, cards, 0)).toEqual([]);
  });

  it("returns the same view objects", () => {
    const t = view("a", 1);
    expect(selectCachedThreads([t], {}, 1)[0]).toBe(t);
  });
});
