import { expect, it, vi } from "vitest";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { foldedUnseenUnder, launchAncestorKeys } from "@goat2/client-runtime/state/launch-fold";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { resolveThreadPriorityRank } from "@goat2/client-runtime/state/thread-list-priority";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { blankCard } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { deriveSidebarPartition, deriveSidebarShells, type SidebarPartitionResult } from "./sidebarPartitionCache.ts";

const at = "2026-12-11T12:00:00.000Z";
const key = (id: string, machine: string = GOAT2_ENVIRONMENT_ID) => scopedThreadKey(scopeThreadRef(machine, id));
const keyOf = (row: Pick<EnvironmentThreadShell, "id" | "environmentId">) => key(row.id, row.environmentId);
const launch = (threadId: string) => ({ kind: "launch", via: "thread_launch", threadId });
function card(id: string, patch: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard {
  return {
    ...blankCard(id, "user", id, at, { botId: null, parent: null, model: "gpt-6", cwd: "/work", projectId: "project" }),
    createdAt: at, ...patch,
  };
}
function partition(cards: Goat2SidebarCard[], previous: SidebarPartitionResult | null = null, scoped = false) {
  const data = Object.fromEntries(cards.map((c) => [threadKey(c.id, c.machine), c]));
  return deriveSidebarPartition({
    previous, shellsData: deriveSidebarShells(data, keyOf), keyOf,
    scopedKeys: scoped ? new Set([GOAT2_ENVIRONMENT_ID + ":project"]) : null,
    projectScopeKey: scoped ? "project" : null,
    sidebarThreadSortOrder: "updated_at", releaseVersion: 0,
    holds: { current: new Map() }, releasedKeys: { current: new Set() }, releasingKeys: { current: new Map() },
    ownRank: (thread) => resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false }),
  });
}

it("moves a 191-child subtree without changing its real launch, then detaches and restores it", () => {
  const original = card("original");
  const destination = card("destination");
  const branch = card("branch", { launchedBy: launch("original") });
  const leaves = Array.from({ length: 191 }, (_, i) => card("leaf-" + i, { launchedBy: launch("branch") }));
  const siblings = Array.from({ length: 1119 }, (_, i) => card("sibling-" + i, { launchedBy: launch("destination") }));
  const rest = Array.from({ length: 187 }, (_, i) => card("other-" + i));
  const cards = [original, destination, ...leaves, ...siblings, ...rest];
  const first = partition([...cards, branch]);
  expect(first.visible).toHaveLength(1500);
  expect(first.fold.childrenByParentKey.get(key("destination"))).toHaveLength(1119);
  expect(first.fold.childrenByParentKey.get(key("branch"))).toHaveLength(191);
  expect(first.fold.parentKeyByKey.get(key("branch"))).toBe(key("original"));
  const moved = partition([...cards, { ...branch, organizedParentThreadId: "destination" }], first);
  expect(launchAncestorKeys(moved.fold, key("leaf-190"))).toEqual([key("branch"), key("destination")]);
  expect(moved.fold.childrenByParentKey.has(key("original"))).toBe(false);
  expect(moved.fold.childrenByParentKey.get(key("destination"))).toHaveLength(1120);
  expect(moved.fold.childrenByParentKey.get(key("branch")) === first.fold.childrenByParentKey.get(key("branch"))).toBe(true);
  expect(moved.launchSummaryByParentKey.get(key("branch"))).toBe(first.launchSummaryByParentKey.get(key("branch")));
  expect(moved.launchSummaryByParentKey.get(key("destination"))?.count).toBe(1120);
  expect(moved.launchSummaryByParentKey.has(key("original"))).toBe(false);
  const shell = moved.inputsKey.shellsData.shellByKey.get(key("branch"));
  expect(shell?.source.launchedBy?.threadId).toBe("original");
  expect(shell?.lineage.parentThreadId).toBeNull();
  const detached = partition([...cards, { ...branch, organizedParentThreadId: null }], moved);
  expect(launchAncestorKeys(detached.fold, key("leaf-190"))).toEqual([key("branch")]);
  expect(detached.fold.roots.map((row) => row.id)).toContain("branch");
  const restored = partition([...cards, branch], detached);
  expect(launchAncestorKeys(restored.fold, key("leaf-190"))).toEqual([key("branch"), key("original")]);
});

it("scopes manual parents to the child's machine, with no fallback for missing or filtered parents", () => {
  const machine = { nodeId: "peer", name: "Peer" };
  const parent = card("parent", { projectId: "elsewhere" });
  const child = card("child", { organizedParentThreadId: "parent" });
  const peerChild = { ...child, machine };
  const first = partition([parent, child, peerChild]);
  expect(first.fold.parentKeyByKey.get(key("child"))).toBe(key("parent"));
  expect(first.fold.parentKeyByKey.has(key("child", "peer"))).toBe(false);
  const both = partition([parent, child, peerChild, { ...parent, machine }], first);
  expect(both.fold.parentKeyByKey.get(key("child", "peer"))).toBe(key("parent", "peer"));
  const scoped = partition([parent, child, peerChild, { ...parent, machine }], both, true);
  expect(scoped.fold.roots.map(keyOf)).toEqual([key("child")]);
  expect(scoped.fold.childrenByParentKey.size).toBe(0);
  expect(scoped.launchSummaryByParentKey.size).toBe(0);
  const loop = partition([{ ...parent, organizedParentThreadId: "child" }, child], scoped);
  expect(loop.fold.parentKeyByKey.size).toBe(0);
});

it("lifts requests, running work, unread failures and read changes through organized ancestors", () => {
  const root = card("root");
  const middle = card("middle", { organizedParentThreadId: "root" });
  const leaf = card("leaf", { launchedBy: launch("middle") });
  const first = partition([root, middle, { ...leaf, status: "needs_you", needsYou: { kind: "approval", summary: "Allow?" } }]);
  expect(first.fold.liftByKey.get(key("root"))).toBe("approval");
  expect(first.rankOf.get(key("root"))).toBe(0);
  expect(first.dotStateByKey.get(key("middle"))).toBe("attention");
  expect(first.launchSummaryByParentKey.get(key("root"))).toMatchObject({ attention: 1, running: 0 });
  const running = partition([root, middle, { ...leaf, status: "running" }], first);
  expect(running.rankOf.get(key("root"))).toBe(1);
  expect(running.dotStateByKey.get(key("middle"))).toBe("working");
  expect(running.launchSummaryByParentKey.get(key("root"))).toMatchObject({ attention: 0, running: 1 });
  const failed = partition([root, middle, { ...leaf, status: "failed", unread: true }], running);
  expect(failed.rankOf.get(key("root"))).toBe(2);
  expect(foldedUnseenUnder(failed.fold, key("root")).map(keyOf)).toEqual([key("leaf")]);
  expect(failed.dotStateByKey.get(key("middle"))).toBe("failed");
  expect(failed.launchSummaryByParentKey.get(key("root"))?.dotStates).toEqual(["failed"]);
  const read = partition([root, middle, { ...leaf, status: "failed", unread: false }], failed);
  expect(read.dotStateByKey.get(key("middle"))).toBe("finished");
  expect(read.launchSummaryByParentKey.get(key("root"))?.dotStates).toEqual(["finished"]);
  expect(read.fold.unseenKeys.size).toBe(0);
  expect(read.rankOf.has(key("root"))).toBe(false);
});

it("orders tied children once, skips unchanged families and invalidates on prompt and state changes", () => {
  const parent = card("parent");
  const children = Array.from({ length: 1119 }, (_, i) => card("tied-" + String(i).padStart(4, "0"), { launchedBy: launch("parent") }));
  const other = card("other");
  const task = card("task", { launchedBy: launch("other") });
  const compare = String.prototype.localeCompare;
  const spy = vi.spyOn(String.prototype, "localeCompare");
  let comparisons = 0;
  spy.mockImplementation(function (this: string, right: string) {
    if (this.includes(":tied-") && right.includes(":tied-")) comparisons++;
    return compare.call(this, right);
  });
  try {
    const first = partition([parent, ...children, other, task]);
    expect(comparisons).toBe(children.length - 1);
    comparisons = 0;
    const next = partition([parent, ...children, other, { ...task, status: "running" }], first);
    expect(comparisons).toBe(0);
    const rows = (result: SidebarPartitionResult) => result.fold.childrenByParentKey.get(key("parent"));
    expect(rows(first) === rows(next)).toBe(true);
    expect(next.launchSummaryByParentKey.get(key("parent"))).toBe(first.launchSummaryByParentKey.get(key("parent")));
    const edited = { ...children[0]!, title: "Renamed", updatedAt: "2026-12-12T13:00:00.000Z" };
    const renamed = partition([parent, edited, ...children.slice(1)], next);
    expect(comparisons).toBe(0);
    expect(rows(renamed)?.[0]?.title).toBe("Renamed");
    expect(renamed.launchSummaryByParentKey.get(key("parent")) === next.launchSummaryByParentKey.get(key("parent"))).toBe(true);
    const newest = { ...children.at(-1)!, latestUserMessageAt: "2026-12-12T12:00:00.000Z" };
    const prompted = partition([parent, ...children.slice(0, -1), newest], renamed);
    expect(rows(prompted)?.[0]?.id).toBe(newest.id);
    const busy = { ...children[1]!, status: "running" };
    const live = partition([parent, children[0]!, busy, ...children.slice(2, -1), newest], prompted);
    expect(rows(live)?.[0]?.id).toBe(busy.id);
    expect(rows(first)?.[0]?.id).toBe("tied-0000");
  } finally {
    spy.mockRestore();
  }
});

it("reevaluates a nested snoozed parent when its timer expires without a card update", () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(at));
  try {
    const root = card("root");
    const middle = card("middle", { organizedParentThreadId: "root", snoozedUntil: "2026-12-11T12:00:01.000Z" });
    const work = card("work", { organizedParentThreadId: "middle", status: "running" });
    const before = partition([root, middle, work]);
    expect(before.fold.parentKeyByKey.get(key("middle"))).toBe(key("root"));
    expect(before.fold.parentKeyByKey.has(key("work"))).toBe(false);
    vi.advanceTimersByTime(1500);
    const after = deriveSidebarPartition({
      ...before.inputsKey, previous: before, scopedKeys: null, keyOf,
      holds: { current: new Map() }, releasedKeys: { current: new Set() }, releasingKeys: { current: new Map() },
      ownRank: (thread) => resolveThreadPriorityRank({ thread, wokeAt: null, hasChildAttention: false }),
    });
    expect(launchAncestorKeys(after.fold, key("work"))).toEqual([key("middle"), key("root")]);
  } finally {
    vi.useRealTimers();
  }
});
