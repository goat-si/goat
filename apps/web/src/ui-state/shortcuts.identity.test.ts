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
  const launch = (threadId: string, environmentId: string) => ({ kind: "launch" as const, threadId, environmentId, environmentLabel: null, threadTitle: null });
  const launched = { ...make("launched"), settledOverride: "active" as const, launchedBy: launch("child", "remote") };
  const missing = { ...make("missing"), settledOverride: "active" as const, launchedBy: launch("local-only", "absent") };
  const owner = threadKey(remote.id, machine);
  const cards = { parent: local, [owner]: remote, [threadKey(child.id, machine)]: child, "local-only": make("local-only") };
  const input = { activeThreadId: null, localNodeId: "here" };
  expect(deriveSidebarThreadIds({ ...input, cards })).toEqual([owner]);
  expect(deriveSidebarThreadIds({ ...input, cards: { ...cards, launched, missing } })).toEqual([owner, "missing"]);
  const task = { ...make("task"), machine, status: "running" as const, launchedBy: { ...launch("parent", "here"), via: "delegate_task" as const } };
  const project = { id: "p", title: "Project", workspaceRoot: "/work/p", defaultModelSelection: null, scripts: [], createdAt: local.updatedAt, updatedAt: local.updatedAt, deletedAt: null };
  const delegated = { ...input, projects: [project], cards: { parent: local, [threadKey(task.id, machine)]: task, other: { ...make("other"), settledOverride: "active" as const } } };
  expect(deriveSidebarThreadIds(delegated)).toEqual(["parent", "other"]);
  expect(deriveSidebarThreadIds({ ...delegated, scopeKeys: ["goat2-local:/work/p"] })).toEqual(["parent"]);
  const folded = { ...remote, launchedBy: launch("parent", "here") };
  expect(deriveSidebarThreadIds({ ...input, cards: { ...cards, [owner]: folded } })).toEqual(["parent"]);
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
