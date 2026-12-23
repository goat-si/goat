import { describe, expect, it } from "vitest";

import { foldLaunchedThreads, launchAncestorKeys, summarizeLaunchGroup } from "./launchFold.ts";
import { HOME, NOW, OTHER, ids, key, remoteTask, thread } from "./__tests__/launchFoldFixtures.ts";
import type { LaunchFoldThread } from "./launchFold.ts";

function fold(visible: readonly LaunchFoldThread[], hidden: readonly LaunchFoldThread[] = []) {
  return foldLaunchedThreads({ visible, all: [...visible, ...hidden], now: NOW });
}

describe("foldLaunchedThreads", () => {
  it("folds threads another thread launched under that thread and keeps people's threads on top", () => {
    const result = fold([
      thread("coordinator"),
      thread("lane-1", { launchedBy: "coordinator" }),
      thread("lane-2", { launchedBy: "coordinator", via: "create_threads" }),
      thread("mine"),
    ]);
    expect(ids(result.roots)).toEqual(["coordinator", "mine"]);
    expect(ids(result.childrenByParentKey.get(key("coordinator")) ?? [])).toEqual([
      "lane-1",
      "lane-2",
    ]);
    expect(ids(result.folded)).toEqual(["lane-1", "lane-2"]);
  });

  it("leaves task.create children, promoted threads and subagents to their own models", () => {
    const result = fold([
      thread("coordinator"),
      thread("task", { launchedBy: "coordinator", via: "delegate_task" }),
      thread("promoted", { launchedBy: "coordinator", kind: "promotion" }),
      thread("subagent", { launchedBy: "coordinator", subagentOf: "coordinator" }),
    ]);
    expect(ids(result.roots)).toEqual(["coordinator", "task", "promoted", "subagent"]);
  });

  it("keeps a launched thread on top when its launcher has no row", () => {
    const result = fold(
      [thread("orphan", { launchedBy: "archived" }), thread("unknown", { launchedBy: "gone" })],
      [thread("archived")],
    );
    expect(ids(result.roots)).toEqual(["orphan", "unknown"]);
    expect(result.parentKeyByKey.size).toBe(0);
  });

  it("keeps a grandchild on top when its launcher is hidden, instead of reparenting it", () => {
    const result = fold(
      [thread("root"), thread("grandchild", { launchedBy: "middle" })],
      [thread("middle", { launchedBy: "root" })],
    );
    expect(ids(result.roots)).toEqual(["root", "grandchild"]);
  });

  it("folds a thread a subagent launched under the row that owns the subagent", () => {
    const result = fold(
      [thread("owner"), thread("lane", { launchedBy: "helper" })],
      [thread("helper", { subagentOf: "owner" })],
    );
    expect(ids(result.childrenByParentKey.get(key("owner")) ?? [])).toEqual(["lane"]);
  });

  it("nests a grandchild under its own visible launcher", () => {
    const result = fold([
      thread("root"),
      thread("child", { launchedBy: "root" }),
      thread("grandchild", { launchedBy: "child" }),
    ]);
    expect(ids(result.roots)).toEqual(["root"]);
    expect(ids(result.childrenByParentKey.get(key("child")) ?? [])).toEqual(["grandchild"]);
    expect(launchAncestorKeys(result, key("grandchild"))).toEqual([key("child"), key("root")]);
  });

  it("only the natural launcher follows a hidden subagent to its owner", () => {
    const owner = thread("owner");
    const helper = thread("helper", { subagentOf: "owner" });
    const launched = thread("launched", { launchedBy: "helper" });
    const moved = { ...thread("moved", { launchedBy: "owner" }), organizedParentThreadId: "helper" };
    const pinned = { ...thread("pinned", { pinned: true }), organizedParentThreadId: "owner" };
    const result = fold([owner, launched, moved, pinned], [helper]);
    expect(ids(result.roots)).toEqual(["owner", "moved", "pinned"]);
    expect(ids(result.childrenByParentKey.get(key("owner")) ?? [])).toEqual(["launched"]);
  });

  it("rechecks equal-size sibling swaps and refreshes shells without mutating old groups", () => {
    const left = thread("left");
    const right = thread("right");
    const a = { ...thread("a"), organizedParentThreadId: "left" };
    const b = { ...thread("b"), organizedParentThreadId: "right" };
    const c = thread("c", { launchedBy: "right" });
    const previous = fold([left, right, a, b, c]);
    const aMoved = { ...a, organizedParentThreadId: "right" };
    const bMoved = { ...b, organizedParentThreadId: "left" };
    const visible = [left, right, aMoved, bMoved, c];
    const moved = foldLaunchedThreads({ previous, visible, all: visible, now: NOW });
    expect(ids(moved.childrenByParentKey.get(key("left")) ?? [])).toEqual(["b"]);
    expect(ids(moved.childrenByParentKey.get(key("right")) ?? [])).toEqual(["a", "c"]);
    const refreshed = { ...aMoved };
    const updated = [left, right, c, refreshed, bMoved];
    const next = foldLaunchedThreads({ previous: moved, visible: updated, all: updated, now: NOW });
    expect(next.childrenByParentKey.get(key("right"))?.[0]).toBe(refreshed);
    expect(moved.childrenByParentKey.get(key("right"))?.[0]).toBe(aMoved);
    expect(next.childrenByParentKey.get(key("left"))).toBe(moved.childrenByParentKey.get(key("left")));
  });

  it("folds across machines only when the launcher's environment is loaded here", () => {
    const remote = thread("remote-lane", {
      environmentId: OTHER,
      launchedBy: "coordinator",
      launcherEnvironment: HOME,
      via: "ssh_thread_launch",
    });
    expect(ids(fold([thread("coordinator"), remote]).roots)).toEqual(["coordinator"]);
    expect(ids(fold([remote]).roots)).toEqual(["remote-lane"]);
  });

  it("folds a task.create child on another machine under its parent, lifting only its requests", () => {
    const result = fold([
      thread("parent"),
      remoteTask("running", { status: "running" }),
      remoteTask("done"),
    ]);
    expect(ids(result.roots)).toEqual(["parent"]);
    expect(ids(result.childrenByParentKey.get(key("parent")) ?? [])).toEqual(["running", "done"]);
    expect(result.liftByKey.has(key("parent"))).toBe(false);
    const asking = fold([thread("parent"), remoteTask("asking", { approval: true })]);
    expect(asking.liftByKey.get(key("parent"))).toBe("approval");
    expect(ids(fold([remoteTask("orphan", { status: "running" })]).roots)).toEqual(["orphan"]);
  });

  it("keeps a remote task.create child under a snoozed or settled parent unless a person must answer it", () => {
    const snoozed = fold([
      thread("parent", { snoozedUntil: "2026-10-28T00:00:00.000Z" }),
      remoteTask("running", { status: "running" }),
      remoteTask("asking", { input: true }),
    ]);
    expect(ids(snoozed.roots)).toEqual(["parent", "asking"]);
    const settled = fold([thread("parent", { settled: true }), remoteTask("done")]);
    expect(ids(settled.roots)).toEqual(["parent"]);
  });

  it("keeps a pinned launched thread where the person put it", () => {
    const result = fold([thread("root"), thread("pinned", { launchedBy: "root", pinned: true })]);
    expect(ids(result.roots)).toEqual(["root", "pinned"]);
  });

  it("does not hide live work under a snoozed launcher", () => {
    const snoozedUntil = "2026-10-28T00:00:00.000Z";
    const result = fold([
      thread("root", { snoozedUntil }),
      thread("running", { launchedBy: "root", status: "running" }),
      thread("done", { launchedBy: "root" }),
    ]);
    expect(ids(result.roots)).toEqual(["root", "running"]);
    expect(ids(result.childrenByParentKey.get(key("root")) ?? [])).toEqual(["done"]);
  });

  it("keeps unsettled finished work out of a settled launcher's closed shelf, but folds live work", () => {
    const result = fold([
      thread("root", { settled: true }),
      thread("running", { launchedBy: "root", status: "running" }),
      thread("done-unsettled", { launchedBy: "root" }),
      thread("done-settled", { launchedBy: "root", settled: true }),
    ]);
    expect(ids(result.roots)).toEqual(["root", "done-unsettled"]);
    expect(ids(result.childrenByParentKey.get(key("root")) ?? [])).toEqual([
      "running",
      "done-settled",
    ]);
    expect(result.liftByKey.get(key("root"))).toBe("working");
  });

  it("keeps every thread on a launch loop at the top level", () => {
    const result = fold([
      thread("a", { launchedBy: "b" }),
      thread("b", { launchedBy: "a" }),
      thread("c", { launchedBy: "a" }),
    ]);
    expect(ids(result.roots)).toEqual(["a", "b"]);
    expect(ids(result.childrenByParentKey.get(key("a")) ?? [])).toEqual(["c"]);
  });

  it("orders children by who needs a person, then running work, then finished, newest launch first", () => {
    const at = (minute: number) => `2026-10-27T10:0${minute}:00.000Z`;
    const result = fold([
      thread("root"),
      thread("done-early", { launchedBy: "root", createdAt: at(1) }),
      thread("running-late", { launchedBy: "root", status: "running", createdAt: at(5) }),
      thread("asking", { launchedBy: "root", input: true, createdAt: at(4) }),
      thread("running-early", { launchedBy: "root", status: "queued", createdAt: at(2) }),
      thread("done-late", { launchedBy: "root", createdAt: at(3) }),
    ]);
    expect(ids(result.childrenByParentKey.get(key("root")) ?? [])).toEqual([
      "asking",
      "running-late",
      "running-early",
      "done-late",
      "done-early",
    ]);
  });

  it("orders a child the user prompted above newer launches in the same state", () => {
    const at = (minute: number) => `2026-10-27T10:0${minute}:00.000Z`;
    const result = fold([
      thread("root"),
      thread("launched-late", { launchedBy: "root", createdAt: at(5) }),
      thread("prompted", { launchedBy: "root", createdAt: at(1), promptedAt: at(7) }),
      thread("launched-early", { launchedBy: "root", createdAt: at(3) }),
    ]);
    expect(ids(result.childrenByParentKey.get(key("root")) ?? [])).toEqual([
      "prompted",
      "launched-late",
      "launched-early",
    ]);
  });

  it("lifts the most urgent descendant state onto every ancestor", () => {
    const result = fold([
      thread("root"),
      thread("child", { launchedBy: "root", status: "running" }),
      thread("grandchild", { launchedBy: "child", approval: true }),
      thread("quiet", { launchedBy: "root" }),
    ]);
    expect(result.liftByKey.get(key("root"))).toBe("approval");
    expect(result.liftByKey.get(key("child"))).toBe("approval");
    expect(result.liftByKey.has(key("quiet"))).toBe(false);
  });

  it("summarizes a group as counts and per-child states", () => {
    expect(summarizeLaunchGroup(["working", "attention", "finished"])).toEqual({
      count: 3,
      running: 1,
      attention: 1,
      states: ["working", "attention", "finished"],
    });
  });

  it("keeps live work deeper in a group out of a snoozed launcher", () => {
    const result = fold([
      thread("root", { snoozedUntil: "2026-10-28T00:00:00.000Z" }),
      thread("middle", { launchedBy: "root" }),
      thread("grandchild", { launchedBy: "middle", status: "running" }),
    ]);
    expect(ids(result.roots)).toEqual(["root", "middle"]);
    expect(ids(result.childrenByParentKey.get(key("middle")) ?? [])).toEqual(["grandchild"]);
    expect(result.stateByKey.get(key("middle"))).toBe("working");
  });

  it("carries a launched thread's subagent request to its launcher", () => {
    const result = foldLaunchedThreads({
      visible: [thread("root"), thread("lane", { launchedBy: "root" })],
      all: [],
      now: NOW,
      delegatedAttentionByKey: new Map([[key("lane"), "approval"]]),
    });
    expect(result.liftByKey.get(key("root"))).toBe("approval");
    expect(result.stateByKey.get(key("lane"))).toBe("attention");
  });

  it("gives coding work its own row and request when the GOAT Bot thread above it has no row", () => {
    const session = thread("goat-bot-session:s");
    const observer = thread("observer", { subagentOf: "goat-bot-session:s" });
    const coding = thread("coding", { launchedBy: "observer", approval: true });
    const unrelated = thread("unrelated");
    const hidden = fold([coding, unrelated], [session, observer]);
    expect(ids(hidden.roots)).toEqual(["coding", "unrelated"]);
    expect(hidden.stateByKey.get(key("coding"))).toBe("attention");
    expect(hidden.liftByKey.has(key("unrelated"))).toBe(false);
    const shown = fold([session, coding, unrelated], [observer]);
    expect(shown.parentKeyByKey.get(key("coding"))).toBe(key("goat-bot-session:s"));
    expect(shown.liftByKey.get(key("goat-bot-session:s"))).toBe("approval");
  });

  it("folds every thread launched by subagents of one owner, however deep the subagent chain", () => {
    const chain = Array.from({ length: 50 }, (_, index) =>
      thread(`agent-${index}`, { subagentOf: index === 0 ? "owner" : `agent-${index - 1}` }),
    );
    const launched = chain.map((agent) => thread(`work-${agent.id}`, { launchedBy: agent.id }));
    const result = fold([thread("owner"), ...launched], chain);
    expect(ids(result.roots)).toEqual(["owner"]);
    expect(result.childrenByParentKey.get(key("owner"))).toHaveLength(50);
  });

  it("nests a long launch chain level by level without dropping a thread", () => {
    const depth = 2_000;
    const threads = Array.from({ length: depth }, (_, index) =>
      thread(
        `level-${index}`,
        index === 0 ? { status: "running" } : { launchedBy: `level-${index - 1}` },
      ),
    );
    const result = fold(threads);
    expect(ids(result.roots)).toEqual(["level-0"]);
    expect(result.folded).toHaveLength(depth - 1);
    expect(result.parentKeyByKey.get(key(`level-${depth - 1}`))).toBe(key(`level-${depth - 2}`));
  });

  it("places threads by the lifecycle the list gives them when it overrides stored state", () => {
    const launcher = thread("launcher", { settled: true });
    // Stored as settled, but the list shows the child as active (a queued message, say).
    const child = thread("child", { launchedBy: "launcher", settled: true });
    const stored = foldLaunchedThreads({ visible: [launcher, child], all: [], now: NOW });
    expect(stored.parentKeyByKey.get(key("child"))).toBe(key("launcher"));
    const listed = foldLaunchedThreads({
      visible: [launcher, child],
      all: [],
      now: NOW,
      settled: (entry) => entry.id !== child.id && entry.settledOverride === "settled",
    });
    expect(ids(listed.roots)).toEqual(["launcher", "child"]);
  });
});
