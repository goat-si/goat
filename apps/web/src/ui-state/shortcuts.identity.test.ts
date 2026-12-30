import { expect, it, vi } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { deriveSidebarThreadIds } from "./shortcuts.ts";

it("keeps remote ancestor attention and shortcut identity separate from a local collision", () => {
  const machine = { nodeId: "remote", name: "Remote" };
  const make = (id: string) => blankCard(id, "user", id, "2026-12-01T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/" });
  const local = make("parent");
  const remote = { ...make("parent"), machine };
  const child = { ...make("child"), kind: "worker" as const, machine, parent: { threadId: "parent", byItemId: "i" }, needsYou: { kind: "approval", summary: "Approve" } };
  const ids = deriveSidebarThreadIds({ cards: { parent: local, [threadKey(remote.id, machine)]: remote, [threadKey(child.id, machine)]: child }, activeThreadId: null });
  expect(ids).toEqual([threadKey("parent", machine)]);
});

it("parses a settled row's sort time at most once while ordering shortcuts", () => {
  const cards = Array.from({ length: 32 }, (_, i) => blankCard(String(i), "user", "row", new Date((i * 17 % 32) * 1000).toISOString(), { botId: null, parent: null, model: "m", cwd: "/" }));
  const parse = vi.spyOn(Date, "parse");
  try {
    const ids = deriveSidebarThreadIds({ cards: Object.fromEntries(cards.map(card => [card.id, card])), activeThreadId: null, foldOpen: true, sortOrder: "updated_at" });
    expect(ids).toEqual(cards.toSorted((a, b) => b.updatedAt.localeCompare(a.updatedAt)).map(card => card.id));
    expect(parse.mock.calls.length).toBeLessThanOrEqual(cards.length);
  } finally { parse.mockRestore(); }
});
