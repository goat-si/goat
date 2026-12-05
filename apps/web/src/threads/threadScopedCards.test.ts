import { describe, expect, it } from "vitest";
import type { ThreadCard } from "../host/wire.ts";
import { blankCard } from "../host/fakeHost.ts";
import { threadScopedCardsEqual } from "./threadScopedCards.ts";

const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({ ...blankCard(id, "user", id, "2026-12-04T00:00:00.000Z", { botId: null, parent: null, model: "m", cwd: "/w" }), ...patch });
const launch = (threadId: string) => ({ kind: "launch" as const, threadId, environmentId: null, environmentLabel: null, threadTitle: null });
const touched = (c: ThreadCard): ThreadCard => ({ ...c, updatedAt: "2026-12-04T00:00:01.000Z" });

describe("threadScopedCardsEqual", () => {
  const open = card("open", { parent: { threadId: "parent" } as ThreadCard["parent"], launchedBy: launch("launcher") });
  const base: Record<string, ThreadCard> = {
    open, parent: card("parent"), launcher: card("launcher"), other: card("other"),
    child: card("child", { parent: { threadId: "open" } as ThreadCard["parent"] }),
    launched: card("launched", { launchedBy: launch("open") }),
    side: card("side", { sideChatOf: "open" }),
    sideChild: card("sideChild", { parent: { threadId: "side" } as ThreadCard["parent"] }),
    otherChild: card("otherChild", { launchedBy: launch("other") }),
  };
  const equal = threadScopedCardsEqual(open);
  const change = (key: string) => ({ ...base, [key]: touched(base[key]!) });

  it("keeps the map when only unrelated threads change", () => {
    expect(equal(base, change("other"))).toBe(true);
    expect(equal(base, change("otherChild"))).toBe(true);
  });
  it("updates for the open thread, the threads it names, and its children, launches and side chats", () => {
    for (const key of ["open", "parent", "launcher", "child", "launched", "side", "sideChild"]) expect(equal(base, change(key)), key).toBe(false);
  });
  it("updates when a card is added or removed, and when an unrelated card becomes related", () => {
    expect(equal(base, { ...base, fresh: card("fresh") })).toBe(false);
    const { other: _, ...without } = base;
    expect(equal(base, without)).toBe(false);
    expect(equal(base, { ...base, other: { ...base.other!, parent: { threadId: "open" } as ThreadCard["parent"] } })).toBe(false);
  });
  it("updates for every change on the new-thread draft", () => {
    expect(threadScopedCardsEqual(null)(base, change("other"))).toBe(false);
  });
});
