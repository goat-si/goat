import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { latestOpenThreadOf } from "./addProject.ts";

const card = (id: string, projectId: string, updatedAt: string, more: Partial<ThreadCard> = {}): ThreadCard =>
  ({ id, kind: "user", projectId, parent: null, archivedAt: null, updatedAt, ...more }) as unknown as ThreadCard;

describe("latestOpenThreadOf", () => {
  it("picks the newest thread in the project that is neither settled nor snoozed", () => {
    const cards = {
      a: card("a", "app", "2026-11-28T01:00:00Z"),
      b: card("b", "app", "2026-11-28T02:00:00Z"),
      c: card("c", "other", "2026-11-28T03:00:00Z"),
    };
    expect(latestOpenThreadOf(cards, "app")?.id).toBe("b");
    expect(latestOpenThreadOf({ ...cards, b: card("b", "app", "2026-11-28T02:00:00Z", { settledOverride: "settled" }) }, "app")?.id).toBe("a");
    expect(latestOpenThreadOf({ ...cards, b: card("b", "app", "2026-11-28T02:00:00Z", { snoozedUntil: "2999-01-01T00:00:00Z" }) }, "app")?.id).toBe("a");
    const settled = { settledOverride: "settled" } as Partial<ThreadCard>;
    expect(latestOpenThreadOf({ a: card("a", "app", "2026-11-28T01:00:00Z", settled), b: card("b", "app", "2026-11-28T02:00:00Z", settled) }, "app")).toBeNull();
  });

  it("side chats, children and archived threads are never the project's latest thread", () => {
    const cards = {
      side: card("side", "app", "2026-11-28T05:00:00Z", { sideChatOf: "main" } as Partial<ThreadCard>),
      child: card("child", "app", "2026-11-28T04:00:00Z", { parent: { threadId: "main", byItemId: "x" } } as Partial<ThreadCard>),
      old: card("old", "app", "2026-11-28T03:00:00Z", { archivedAt: "2026-11-28T03:30:00Z" }),
      main: card("main", "app", "2026-11-28T01:00:00Z"),
    };
    expect(latestOpenThreadOf(cards, "app")?.id).toBe("main");
  });
});

