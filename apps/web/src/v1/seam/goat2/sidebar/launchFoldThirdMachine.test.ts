// Machine C (a third machine) views a parent on Machine A and the child A launched on Machine B. Machine B's host
// wrote A's Pen 2 node id into launchedBy.environmentId (hosts before the device-id fix), while C holds A's cards
// under A's device id: the child must still fold under the parent, and an ambiguous launcher id must never fold.
import { describe, expect, it } from "vitest";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { matchesThreadParent, resolveLauncherOwnerKey, threadKey } from "../../../../host/threadIdentity.ts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { foldLaunchedThreadsByFamily } from "./launchFoldFamilies.ts";

const NOW = "2026-12-08T12:00:00.000Z";
const A = { nodeId: "3c8c75d1-0000-4000-8000-00000000000a", name: "mbp-hub" };
const B = { nodeId: "2cab16fe-0000-4000-8000-00000000000b", name: "lidge" };
const D = { nodeId: "9d9d9d9d-0000-4000-8000-00000000000d", name: "desktop-7ita50e" };
const A_PEN = "bta2tvttaaaaaaaaaaaaaaaaaa";

const base = Object.values(demoWorld().threads).find((t) => t.card.kind === "user")!.card as unknown as Goat2SidebarCard;

function card(id: string, extra: Partial<Goat2SidebarCard>): Goat2SidebarCard {
  return { ...base, id, kind: "user", botId: null, title: id, parent: null, launchedBy: null, status: "idle", needsYou: null, pinnedAt: undefined, archivedAt: null, ...extra } as Goat2SidebarCard;
}

function launched(id: string, machine: Goat2SidebarCard["machine"], environmentId: string | null, via = "thread_launch", extra: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard {
  return card(id, {
    machine,
    launchedBy: { kind: "launch", threadId: "thr_parent", environmentId, environmentLabel: "mbp-hub", threadTitle: "Parent", via },
    ...extra,
  });
}

function keyed(...list: Goat2SidebarCard[]): Record<string, Goat2SidebarCard> {
  return Object.fromEntries(list.map((c) => [threadKey(c.id, c.machine), c]));
}

function fold(cards: Record<string, Goat2SidebarCard>) {
  const all = Object.values(cards).map((c) => cardShell(c, cards)!) as EnvironmentThreadShell[];
  const visible = all.filter((s) => s.lineage.relationshipToParent !== "subagent");
  const result = foldLaunchedThreadsByFamily({ visible, all, now: NOW, unseen: () => false });
  return { roots: result.roots.map((t) => t.id).sort(), folded: result.folded.map((t) => t.id).sort() };
}

describe("launch fold seen from a third machine", () => {
  it("folds a cross-machine child whose launcher is named by its Pen node id under the parent held by device id", () => {
    const parent = card("thr_parent", { machine: A, title: "Parent" });
    const child = launched("thr_child", B, A_PEN);
    const cards = keyed(parent, child);
    expect(fold(cards)).toEqual({ roots: ["thr_parent"], folded: ["thr_child"] });
    expect(cardShell(child, cards)!.source.launchedBy).toMatchObject({ environmentId: A.nodeId, threadTitle: "Parent" });
    expect(resolveLauncherOwnerKey(child, child.launchedBy!, cards)).toBe(threadKey("thr_parent", A));
  });

  it("folds a child that names its launcher by device id (hosts with the fix) the same way", () => {
    const parent = card("thr_parent", { machine: A, title: "Parent" });
    const child = launched("thr_child", B, A.nodeId);
    expect(fold(keyed(parent, child))).toEqual({ roots: ["thr_parent"], folded: ["thr_child"] });
  });

  it("lists a running delegate_task child under the parent as a background task and a parent match", () => {
    const parent = card("thr_parent", { machine: A, title: "Parent" });
    const child = launched("thr_task", B, A_PEN, "delegate_task", { kind: "worker", status: "running" });
    const cards = keyed(parent, child);
    const tasks = cardShell(parent, cards)!.pendingBackgroundTasks.map((t) => t.taskId);
    expect(tasks).toContain("goat2-child:thr_task");
    expect(matchesThreadParent(child, threadKey("thr_parent", A), cards)).toBe(true);
  });

  it("keeps the fold on the launcher's own machine (local parent, Pen id of this machine)", () => {
    const parent = card("thr_parent", { machine: null, title: "Parent" });
    const child = launched("thr_child", B, A_PEN);
    const cards = keyed(parent, child);
    expect(fold(cards)).toEqual({ roots: ["thr_parent"], folded: ["thr_child"] });
    expect(resolveLauncherOwnerKey(child, child.launchedBy!, cards)).toBe("thr_parent");
  });

  it("keeps same-machine launches folding on the child's own machine", () => {
    const parent = card("thr_parent", { machine: A, title: "Parent" });
    const child = launched("thr_child", A, null);
    expect(fold(keyed(parent, child))).toEqual({ roots: ["thr_parent"], folded: ["thr_child"] });
  });

  it("never folds when two machines hold the launcher id (fails closed)", () => {
    const onA = card("thr_parent", { machine: A, title: "Parent on A" });
    const onD = card("thr_parent", { machine: D, title: "Parent on D" });
    const child = launched("thr_child", B, A_PEN);
    const cards = keyed(onA, onD, child);
    expect(fold(cards).roots).toContain("thr_child");
    expect(cardShell(child, cards)!.source.launchedBy).toMatchObject({ environmentId: A_PEN });
    expect(matchesThreadParent(child, threadKey("thr_parent", A), cards)).toBe(false);
    expect(matchesThreadParent(child, threadKey("thr_parent", D), cards)).toBe(false);
  });

  it("never re-homes a launcher named by a held machine's device id onto another machine", () => {
    const onD = card("thr_parent", { machine: D, title: "Parent on D" });
    const otherOnA = card("thr_other", { machine: A });
    const child = launched("thr_child", B, A.nodeId);
    const cards = keyed(onD, otherOnA, child);
    expect(fold(cards).roots).toContain("thr_child");
    expect(matchesThreadParent(child, threadKey("thr_parent", D), cards)).toBe(false);
  });

  it("never takes a launcher no machine holds for this machine", () => {
    const child = launched("thr_child", B, A_PEN, "delegate_task", { kind: "worker", status: "running" });
    const cards = keyed(child);
    expect(resolveLauncherOwnerKey(child, child.launchedBy!, cards)).toBe(threadKey("thr_parent", { nodeId: A_PEN }));
    expect(matchesThreadParent(child, "thr_parent", cards)).toBe(false);
    expect(cardShell(child, cards)!.source.launchedBy).toMatchObject({ environmentId: A_PEN });
  });
});

