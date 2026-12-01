// The family fold equals v1's full foldLaunchedThreads (mesh-30 seam, launchFoldFamilies.ts).
import { expect, it } from "vitest";
import { foldLaunchedThreads, type LaunchFold } from "@goat/client-runtime/state/launch-fold";
import { resolveThreadPriorityRank } from "@goat/client-runtime/state/thread-list-priority";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { foldLaunchedThreadsByFamily } from "./launchFoldFamilies.ts";

const shape = (fold: LaunchFold<EnvironmentThreadShell>) => ({
  roots: fold.roots.map((t) => t.id),
  folded: fold.folded.map((t) => t.id),
  children: [...fold.childrenByParentKey].map(([k, v]) => [k, v.map((t) => t.id)]).sort(),
  parents: [...fold.parentKeyByKey].sort(),
  lifts: [...fold.liftByKey].sort(),
  states: [...fold.stateByKey].sort(),
  unseen: [...fold.unseenKeys].sort(),
});

// A small deterministic generator (no Math.random: the same worlds every run).
function* worlds() {
  const base = Object.values(demoWorld().threads).find((t) => t.card.kind === "user")!.card as unknown as Goat2SidebarCard;
  for (let seed = 1; seed <= 40; seed++) {
    let s = seed * 2654435761 >>> 0;
    const rnd = (n: number) => { s = (Math.imul(s, 1103515245) + 12345) >>> 0; return (s >>> 16) % n; };
    const n = 20 + rnd(60);
    const cards: Record<string, Goat2SidebarCard> = {};
    for (let i = 0; i < n; i++) {
      const parent = i > 0 && rnd(3) === 0 ? { threadId: "t" + rnd(i + 3) } : null; // sometimes a missing launcher
      const kind = parent !== null && i % 4 !== 0 ? "worker" : "user";
      const status = ["idle", "running", "queued", "needs_you", "failed"][rnd(5)]!;
      cards["t" + i] = { ...base, id: "t" + i, kind, botId: null, title: "T" + i, parent, status,
        needsYou: status === "needs_you" ? { kind: rnd(2) ? "approval" : "question", summary: "?" } : null,
        latestAnswerExcerpt: rnd(2) ? "done" : "", unread: rnd(3) === 0, pinnedAt: rnd(8) === 0 ? "2026-11-30T00:00:00.000Z" : undefined,
        updatedAt: new Date(Date.UTC(2026, 10, 30) + rnd(100000) * 1000).toISOString() } as Goat2SidebarCard;
    }
    // A loop (copied databases): t1 <- t2 <- t1.
    if (seed % 7 === 0 && n > 3) {
      cards["t1"] = { ...cards["t1"]!, kind: "worker", parent: { threadId: "t2" } };
      cards["t2"] = { ...cards["t2"]!, kind: "worker", parent: { threadId: "t1" } };
    }
    const shells = Object.values(cards).map((c) => cardShell(c, cards)!);
    // A visible subset (scope / search), the rest only in all.
    const visible = shells.filter((_, i) => rnd(6) !== 0);
    yield { visible, all: shells };
  }
}

it("folds exactly as v1's full foldLaunchedThreads on generated thread trees", () => {
  let worldsWithFolds = 0;
  for (const { visible, all } of worlds()) {
    const now = "2026-11-30T12:00:00.000Z";
    const unseen = (t: EnvironmentThreadShell) => resolveThreadPriorityRank({ thread: t, wokeAt: null, hasChildAttention: false }) === 2;
    const full = foldLaunchedThreads({ visible, all, now, unseen });
    const family = foldLaunchedThreadsByFamily({ visible, all, now, unseen });
    expect(shape(family)).toEqual(shape(full));
    if (full.folded.length > 0) worldsWithFolds++;
  }
  expect(worldsWithFolds).toBeGreaterThan(30);
});

it("folds worker children under their visible parent with approval lift, and keeps orphan worker children in roots", () => {
  const base = Object.values(demoWorld().threads).find((t) => t.card.kind === "user")!.card as unknown as Goat2SidebarCard;
  const parent: Goat2SidebarCard = { ...base, id: "p1", kind: "user", botId: null, title: "Parent", parent: null, status: "idle", needsYou: null, pinnedAt: undefined };
  const childApproval: Goat2SidebarCard = {
    ...base,
    id: "w1",
    kind: "worker",
    botId: null,
    title: "Worker waiting on approval",
    parent: { threadId: "p1" },
    status: "needs_you",
    needsYou: { kind: "approval", summary: "Run tests?" },
    pinnedAt: undefined,
  };
  const orphan: Goat2SidebarCard = {
    ...base,
    id: "w-orphan",
    kind: "worker",
    botId: null,
    title: "Orphan worker",
    parent: { threadId: "missing-parent" },
    status: "running",
    needsYou: null,
    pinnedAt: undefined,
  };
  const cards = { [parent.id]: parent, [childApproval.id]: childApproval, [orphan.id]: orphan };
  const shells = [parent, childApproval, orphan].map((c) => cardShell(c, cards)!);
  const now = "2026-11-30T12:00:00.000Z";
  const unseen = (t: EnvironmentThreadShell) => resolveThreadPriorityRank({ thread: t, wokeAt: null, hasChildAttention: false }) === 2;
  const fold = foldLaunchedThreadsByFamily({ visible: shells, all: shells, now, unseen });
  const parentKey = `${shells[0]!.environmentId}:${parent.id}`;
  expect(fold.roots.map((t) => t.id)).toEqual(["p1", "w-orphan"]);
  expect(fold.folded.map((t) => t.id)).toEqual(["w1"]);
  expect(fold.childrenByParentKey.get(parentKey)?.map((t) => t.id)).toEqual(["w1"]);
  expect(fold.liftByKey.get(parentKey)).toBe("approval");
});
