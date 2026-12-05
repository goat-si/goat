import { expect, it } from "vitest";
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
