import { describe, expect, it } from "vitest";
import type { ThreadCard, ThreadGroup } from "@goat2/contracts-rs";
import { applyThreadGroupsFrame, orchestrationChangeCommand, resolveThreadGroup } from "./threadGroups.ts";

const group: ThreadGroup = {
  groupId: "g", ownerMachine: "home", createdBy: "person", rollbackOnEmpty: false,
  position: 0, revision: 1, createdAt: "", updatedAt: "",
  members: [{ machineId: "home", threadId: "same", role: "parent" }, { machineId: "away", threadId: "same", role: "child" }, { machineId: "gone", threadId: "missing", role: "member" }],
};
const local = { id: "same", status: "working", contextUsage: { usedTokens: 100, cost: { amount: 0.5, currency: "USD" } }, needsYou: { kind: "approval", summary: "Approve" }, pullRequests: [{ state: "open", url: "https://example.com/pr/1" }, { state: "closed", url: "https://example.com/pr/2" }] } as ThreadCard;
const remote = { id: "same", machine: { nodeId: "away", name: "Away" }, status: "idle", contextUsage: { usedTokens: 20, cost: { amount: 0.25, currency: "USD" } } } as ThreadCard;

describe("thread groups", () => {
  it("replaces snapshots only for the active subscription", () => {
    const groups = [group];
    expect(applyThreadGroupsFrame(groups, "s", { type: "thread_groups", subId: "old", groups: [] })).toBe(groups);
    expect(applyThreadGroupsFrame(groups, "s", { type: "thread_groups", subId: "s", groups: [] })).toEqual([]);
  });
  it("matches identical thread IDs by machine, retaining missing members", () => {
    const board = resolveThreadGroup(group, [remote, local]);
    expect(board.machines.map((m) => [m.machineId, m.members[0]?.card])).toEqual([["home", local], ["away", remote], ["gone", undefined]]);
    expect(board.statusCounts).toEqual({ working: 1, idle: 1 });
    expect(board.usedTokens).toBe(120);
    expect(board.costs).toEqual({ USD: 0.75 });
    expect(board.needsYou.map((m) => m.reason)).toEqual(["Approve"]);
    expect(board.pullRequests.map((p) => p.url)).toEqual(["https://example.com/pr/1"]);
  });
  it("builds typed command bodies without request identifiers", () => {
    expect(orchestrationChangeCommand({ op: "force_stop", input: { threadId: "same", runId: "r" } })).toEqual({ type: "orchestration_change", request: { op: "force_stop", input: { threadId: "same", runId: "r" } } });
  });
});

import { ThreadGroupsFeedController } from "./threadGroups.ts";
import type { ClientFrame } from "@goat2/contracts-rs";
import type { HostStatusSource } from "./fleetUsageFeed.ts";

type StatusCallback = Parameters<HostStatusSource["watch"]>[0];
/** A host status frame that says only whether the host keeps thread groups. */
const statusWith = (threadGroups: boolean) => ({ threadGroups }) as unknown as Parameters<StatusCallback>[0];

it("shares a capability-gated subscription, reconnects, and releases the last watcher", () => {
  const sent: ClientFrame[] = [];
  let status: StatusCallback = () => {};
  let id = 0;
  const feed = new ThreadGroupsFeedController((frame) => sent.push(frame), () => `s${++id}`, { watch: (cb) => { status = cb; return () => {}; } });
  feed.onOpen();
  const a = feed.watch(() => {});
  const b = feed.watch(() => {});
  status(statusWith(false), "status");
  expect(sent).toEqual([]);
  status(statusWith(true), "status");
  expect(sent).toEqual([{ type: "subscribe_thread_groups", subId: "s1" }]);
  a();
  expect(sent).toHaveLength(1);
  feed.onClosed();
  feed.onOpen();
  status(statusWith(true), "status");
  expect(sent[1]).toEqual({ type: "subscribe_thread_groups", subId: "s2" });
  b();
  expect(sent[2]).toEqual({ type: "unsubscribe", subId: "s2" });
});

it("subscribes when capability is known before the connection opens", () => {
  const sent: ClientFrame[] = [];
  const feed = new ThreadGroupsFeedController((frame) => sent.push(frame), () => "s1", {
    watch: (cb) => { cb(statusWith(true), "status"); return () => {}; },
  });
  const stop = feed.watch(() => {});
  expect(sent).toEqual([]);
  feed.onOpen();
  expect(sent).toEqual([{ type: "subscribe_thread_groups", subId: "s1" }]);
  stop();
});
