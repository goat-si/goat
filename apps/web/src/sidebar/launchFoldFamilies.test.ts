// The family fold equals v1's full foldLaunchedThreads (mesh-30 seam, launchFoldFamilies.ts).
import { expect, it } from "vitest";
import { foldLaunchedThreads, type LaunchFold } from "@goat2/client-runtime/state/launch-fold";
import { resolveThreadPriorityRank } from "@goat2/client-runtime/state/thread-list-priority";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { demoWorld } from "../host/demoWorld.ts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import {
  foldLaunchedThreadsByFamily,
  launchChildNeedsAttention,
  shownLaunchChildrenWithAttention,
} from "./launchFoldFamilies.ts";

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
      const relation = i > 0 ? rnd(4) : 0; // 0,1 = top-level, 2 = launchedBy, 3 = subagent parent
      const targetId = "t" + rnd(i + 3); // sometimes a missing launcher/parent
      const parent = relation === 3 ? { threadId: targetId } : null;
      const launchedBy =
        relation === 2
          ? {
              kind: "launch",
              threadId: targetId,
              environmentId: null,
              environmentLabel: null,
              threadTitle: null,
              via: "thread_launch",
            }
          : null;
      const kind = parent !== null ? "worker" : "user";
      const status = ["idle", "running", "queued", "needs_you", "failed"][rnd(5)]!;
      cards["t" + i] = { ...base, id: "t" + i, kind, botId: null, title: "T" + i, parent, launchedBy, status,
        needsYou: status === "needs_you" ? { kind: rnd(2) ? "approval" : "question", summary: "?" } : null,
        latestAnswerExcerpt: rnd(2) ? "done" : "", unread: rnd(3) === 0, pinnedAt: rnd(8) === 0 ? "2026-11-30T00:00:00.000Z" : undefined,
        updatedAt: new Date(Date.UTC(2026, 10, 30) + rnd(100000) * 1000).toISOString() } as Goat2SidebarCard;
    }
    // A loop (copied databases): t1 <- t2 <- t1.
    if (seed % 7 === 0 && n > 3) {
      cards["t1"] = {
        ...cards["t1"]!,
        kind: "user",
        parent: null,
        launchedBy: { kind: "launch", threadId: "t2", environmentId: null, environmentLabel: null, threadTitle: null, via: "thread_launch" },
      };
      cards["t2"] = {
        ...cards["t2"]!,
        kind: "user",
        parent: null,
        launchedBy: { kind: "launch", threadId: "t1", environmentId: null, environmentLabel: null, threadTitle: null, via: "thread_launch" },
      };
    }
    const all = Object.values(cards).map((c) => cardShell(c, cards)!);
    // Visible rows never include subagents (parent !== null), plus a subset for scope/search.
    const visible = all.filter((shell, i) => shell.lineage.relationshipToParent !== "subagent" && rnd(6) !== 0);
    yield { visible, all };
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

it("folds thread.launch children under their visible launcher with approval lift, and keeps orphan launches in roots", () => {
  const base = Object.values(demoWorld().threads).find((t) => t.card.kind === "user")!.card as unknown as Goat2SidebarCard;
  const parent: Goat2SidebarCard = { ...base, id: "p1", kind: "user", botId: null, title: "Parent", parent: null, status: "idle", needsYou: null, pinnedAt: undefined };
  const childApproval: Goat2SidebarCard = {
    ...base,
    id: "l1",
    kind: "user",
    botId: null,
    title: "Launched waiting on approval",
    parent: null,
    launchedBy: {
      kind: "launch",
      threadId: "p1",
      environmentId: null,
      environmentLabel: null,
      threadTitle: "Parent",
      via: "thread_launch",
    },
    status: "needs_you",
    needsYou: { kind: "approval", summary: "Run tests?" },
    pinnedAt: undefined,
  };
  const orphan: Goat2SidebarCard = {
    ...base,
    id: "l-orphan",
    kind: "user",
    botId: null,
    title: "Orphan launch",
    parent: null,
    launchedBy: {
      kind: "launch",
      threadId: "missing-launcher",
      environmentId: null,
      environmentLabel: null,
      threadTitle: "Gone",
      via: "thread_launch",
    },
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
  expect(fold.roots.map((t) => t.id)).toEqual(["p1", "l-orphan"]);
  expect(fold.folded.map((t) => t.id)).toEqual(["l1"]);
  expect(fold.childrenByParentKey.get(parentKey)?.map((t) => t.id)).toEqual(["l1"]);
  expect(fold.liftByKey.get(parentKey)).toBe("approval");
});

it("folds local->remote and remote->remote launches identically to v1's foldLaunchedThreads", () => {
  const base = Object.values(demoWorld().threads).find((t) => t.card.kind === "user")!.card as unknown as Goat2SidebarCard;
  const localRoot: Goat2SidebarCard = {
    ...base,
    id: "p-local",
    kind: "user",
    botId: null,
    title: "Local Root",
    parent: null,
    machine: undefined,
    status: "idle",
    needsYou: null,
    pinnedAt: undefined,
  };
  const remoteB: Goat2SidebarCard = {
    ...base,
    id: "r-peer-b",
    kind: "user",
    botId: null,
    title: "Remote Peer B",
    parent: null,
    machine: { nodeId: "peer-b", name: "Mac Studio" },
    launchedBy: {
      kind: "launch",
      threadId: localRoot.id,
      environmentId: "node-a",
      environmentLabel: "Laptop",
      threadTitle: localRoot.title,
      via: "thread_launch",
    },
    status: "running",
    needsYou: null,
    pinnedAt: undefined,
  };
  const remoteC: Goat2SidebarCard = {
    ...base,
    id: "r-peer-c",
    kind: "user",
    botId: null,
    title: "Remote Peer C",
    parent: null,
    machine: { nodeId: "peer-c", name: "Mac Mini" },
    launchedBy: {
      kind: "launch",
      threadId: remoteB.id,
      environmentId: "peer-b",
      environmentLabel: "Mac Studio",
      threadTitle: remoteB.title,
      via: "thread_launch",
    },
    status: "needs_you",
    needsYou: { kind: "question", summary: "Which target?" },
    pinnedAt: undefined,
  };
  const cards = { [localRoot.id]: localRoot, [remoteB.id]: remoteB, [remoteC.id]: remoteC };
  const shells = [localRoot, remoteB, remoteC].map((c) => cardShell(c, cards)!);
  const now = "2026-11-30T12:00:00.000Z";
  const unseen = (t: EnvironmentThreadShell) =>
    resolveThreadPriorityRank({ thread: t, wokeAt: null, hasChildAttention: false }) === 2;
  const full = foldLaunchedThreads({ visible: shells, all: shells, now, unseen });
  const family = foldLaunchedThreadsByFamily({ visible: shells, all: shells, now, unseen });
  expect(shape(family)).toEqual(shape(full));
  expect(family.roots.map((t) => t.id)).toEqual(["p-local"]);
  expect(family.folded.map((t) => t.id)).toEqual(["r-peer-b", "r-peer-c"]);
  expect(family.liftByKey.get(`${shells[0]!.environmentId}:p-local`)).toBe("input");
});

function makeChildShells(
  specs: ReadonlyArray<{
    readonly id: string;
    readonly status: Goat2SidebarCard["status"];
    readonly needsYou?: Goat2SidebarCard["needsYou"];
  }>,
): {
  readonly shells: readonly EnvironmentThreadShell[];
  readonly stateByKey: ReadonlyMap<string, "attention" | "working" | "finished">;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
} {
  const base = Object.values(demoWorld().threads).find((t) => t.card.kind === "user")!.card as unknown as Goat2SidebarCard;
  const parent: Goat2SidebarCard = { ...base, id: "p-root", kind: "user", botId: null, title: "Parent", parent: null, status: "idle", needsYou: null, pinnedAt: undefined };
  const cards: Record<string, Goat2SidebarCard> = { [parent.id]: parent };
  for (let i = 0; i < specs.length; i++) {
    const spec = specs[i]!;
    cards[spec.id] = {
      ...base,
      id: spec.id,
      kind: "worker",
      botId: null,
      title: spec.id,
      parent: { threadId: parent.id },
      status: spec.status,
      needsYou: spec.needsYou ?? null,
      pinnedAt: undefined,
      updatedAt: new Date(Date.UTC(2026, 10, 30, 12, specs.length - i)).toISOString(),
    };
  }
  const keyOf = (t: Pick<EnvironmentThreadShell, "environmentId" | "id">) => `${t.environmentId}:${t.id}`;
  const shells = specs.map((spec) => cardShell(cards[spec.id]!, cards)!);
  const stateByKey = new Map<string, "attention" | "working" | "finished">(
    specs.map((spec, idx) => [
      keyOf(shells[idx]!),
      spec.status === "needs_you" ? "attention" : spec.status === "running" ? "working" : "finished",
    ]),
  );
  return { shells, stateByKey, keyOf };
}

it("launchChildNeedsAttention detects pending approvals, user input, and attention state", () => {
  const { shells, stateByKey, keyOf } = makeChildShells([
    { id: "c-approval", status: "needs_you", needsYou: { kind: "approval", summary: "Run?" } },
    { id: "c-question", status: "needs_you", needsYou: { kind: "question", summary: "Which branch?" } },
    { id: "c-finished", status: "idle" },
  ]);
  expect(launchChildNeedsAttention(shells[0]!)).toBe(true);
  expect(launchChildNeedsAttention(shells[1]!)).toBe(true);
  expect(launchChildNeedsAttention(shells[2]!)).toBe(false);
  // Also honors lifted attention state via stateByKey even when the shell itself has no direct flag.
  const liftedState = new Map<string, "attention" | "working" | "finished">([
    ...stateByKey,
    [keyOf(shells[2]!), "attention"],
  ]);
  expect(launchChildNeedsAttention(shells[2]!, liftedState, keyOf)).toBe(true);
});

it("shownLaunchChildrenWithAttention keeps collapsed groups empty even with needs_you children", () => {
  const { shells, stateByKey, keyOf } = makeChildShells([
    { id: "n1", status: "needs_you", needsYou: { kind: "approval", summary: "Approve" } },
    { id: "n2", status: "needs_you", needsYou: { kind: "question", summary: "Ask" } },
  ]);
  expect(
    shownLaunchChildrenWithAttention(shells, {
      expanded: false,
      showAll: false,
      routeKeys: new Set(),
      stateByKey,
      keyOf,
    }),
  ).toEqual([]);
  expect(
    shownLaunchChildrenWithAttention(shells, {
      expanded: false,
      baseShown: shells,
      stateByKey,
      keyOf,
    }),
  ).toEqual([]);
});

it("shownLaunchChildrenWithAttention shows all 7 needs_you children without capping at 5 and hides only the 3 finished children", () => {
  const { shells, stateByKey, keyOf } = makeChildShells([
    { id: "n1", status: "needs_you", needsYou: { kind: "approval", summary: "1" } },
    { id: "n2", status: "needs_you", needsYou: { kind: "approval", summary: "2" } },
    { id: "n3", status: "needs_you", needsYou: { kind: "question", summary: "3" } },
    { id: "n4", status: "needs_you", needsYou: { kind: "approval", summary: "4" } },
    { id: "n5", status: "needs_you", needsYou: { kind: "approval", summary: "5" } },
    { id: "n6", status: "needs_you", needsYou: { kind: "question", summary: "6" } },
    { id: "n7", status: "needs_you", needsYou: { kind: "approval", summary: "7" } },
    { id: "f1", status: "idle" },
    { id: "f2", status: "idle" },
    { id: "f3", status: "idle" },
  ]);
  const direct = shownLaunchChildrenWithAttention(shells, {
    expanded: true,
    showAll: false,
    routeKeys: new Set(),
    stateByKey,
    keyOf,
  });
  expect(direct.map((t) => t.id)).toEqual(["n1", "n2", "n3", "n4", "n5", "n6", "n7"]);

  expect(shownLaunchChildrenWithAttention(shells, { expanded: true, attentionPrefix: 7 })).toEqual(direct);

  // Same result when called with useLaunchGroups's 5-item baseShown slice.
  const viaBase = shownLaunchChildrenWithAttention(shells, {
    expanded: true,
    baseShown: shells.slice(0, 5),
    stateByKey,
    keyOf,
  });
  expect(viaBase.map((t) => t.id)).toEqual(["n1", "n2", "n3", "n4", "n5", "n6", "n7"]);
});

it("shownLaunchChildrenWithAttention includes needs_you children past index 4 in original order with zero duplicates, preserves 5-item base window, showAll, and route reveal", () => {
  const { shells, stateByKey, keyOf } = makeChildShells([
    { id: "w1", status: "idle" },
    { id: "w2", status: "idle" },
    { id: "w3", status: "idle" },
    { id: "w4", status: "idle" },
    { id: "w5", status: "idle" },
    { id: "late-n1", status: "needs_you", needsYou: { kind: "approval", summary: "Late 1" } },
    { id: "w6", status: "idle" },
    { id: "w7-route", status: "idle" },
    { id: "late-n2", status: "needs_you", needsYou: { kind: "question", summary: "Late 2" } },
  ]);
  // Mixed order: base 5 + late-n1 + late-n2, zero duplicates, original order.
  const mixed = shownLaunchChildrenWithAttention(shells, {
    expanded: true,
    showAll: false,
    routeKeys: new Set(),
    stateByKey,
    keyOf,
  });
  expect(mixed.map((t) => t.id)).toEqual(["w1", "w2", "w3", "w4", "w5", "late-n1", "late-n2"]);

  // Open route child at index 7 keeps 0..7 plus late-n2 at index 8.
  const withRoute = shownLaunchChildrenWithAttention(shells, {
    expanded: true,
    showAll: false,
    routeKeys: new Set([keyOf(shells[7]!)]),
    stateByKey,
    keyOf,
  });
  expect(withRoute.map((t) => t.id)).toEqual([
    "w1",
    "w2",
    "w3",
    "w4",
    "w5",
    "late-n1",
    "w6",
    "w7-route",
    "late-n2",
  ]);

  // showAll returns every child unchanged.
  const allShown = shownLaunchChildrenWithAttention(shells, {
    expanded: true,
    showAll: true,
    routeKeys: new Set(),
    stateByKey,
    keyOf,
  });
  expect(allShown).toBe(shells);

  // 2 needs_you + 6 finished -> base cap of 5 shows 2 needs_you + 3 finished, hiding 3.
  const smallAttention = makeChildShells([
    { id: "a1", status: "needs_you", needsYou: { kind: "approval", summary: "1" } },
    { id: "a2", status: "needs_you", needsYou: { kind: "approval", summary: "2" } },
    { id: "d1", status: "idle" },
    { id: "d2", status: "idle" },
    { id: "d3", status: "idle" },
    { id: "d4", status: "idle" },
    { id: "d5", status: "idle" },
    { id: "d6", status: "idle" },
  ]);
  const shown5 = shownLaunchChildrenWithAttention(smallAttention.shells, {
    expanded: true,
    showAll: false,
    routeKeys: new Set(),
    stateByKey: smallAttention.stateByKey,
    keyOf: smallAttention.keyOf,
  });
  expect(shown5.map((t) => t.id)).toEqual(["a1", "a2", "d1", "d2", "d3"]);
});
