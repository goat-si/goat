import { expect, it, vi } from "vitest";
import type { GroupRollupSummary, HostFrame } from "@goat2/contracts-rs";
import { GroupRollupsFeed, type GroupRollups } from "./groupRollups.ts";

type Frame = Extract<HostFrame, { type: "group_rollups" }>;

const row = (groupKey: string, total: number, latestSeq: number): GroupRollupSummary =>
  ({ groupKey, kind: "thread", ownerThreadId: groupKey.slice(7), total, running: 0, needsYou: 0, failedUnread: 0, unread: total, latestSeq });
const frame = (over: Partial<Frame>): Frame => ({
  type: "group_rollups", subId: "c", epoch: "e1", seq: 1, rows: [],
  totals: { total: 0, running: 0, needsYou: 0, failedUnread: 0, unread: 0 }, groupCount: 0, ...over,
});
const refused = { type: "command_result" as const, reqId: "r", ok: false, error: { code: "invalid_request" as const, reason: "invalid_request", message: "its machine restarted", retryable: false } };

function setup() {
  const command = vi.fn(async () => refused);
  const feed = new GroupRollupsFeed(command);
  const seen: GroupRollups[] = [];
  const stop = feed.watch((rollups) => seen.push(rollups));
  return { command, feed, seen, stop, now: () => seen[seen.length - 1] };
}

it("replaces rows by machine and group, and total 0 removes one", () => {
  const { feed, now } = setup();
  feed.receive(frame({ reset: true, rows: [row("thread:a", 3, 1), row("thread:b", 1, 2)] }));
  feed.receive(frame({ nodeId: "m1", reset: true, rows: [row("thread:a", 9, 4)], stale: true }));
  feed.receive(frame({ seq: 3, rows: [row("thread:a", 4, 3), row("thread:b", 0, 3)] }));
  expect([...(now()?.get("")?.rows.values() ?? [])]).toEqual([row("thread:a", 4, 3)]);
  expect(now()?.get("m1")?.rows.get("thread:a")?.total).toBe(9);
  expect(now()?.get("m1")?.stale).toBe(true);
  expect(now()?.get("m2"), "a machine that has not reported is unknown").toBeUndefined();
});

it("never mixes rows of two epochs", () => {
  const { feed, now } = setup();
  feed.receive(frame({ reset: true, rows: [row("thread:a", 3, 1)] }));
  feed.receive(frame({ epoch: "e2", rows: [row("thread:z", 1, 1)] }));
  expect([...(now()?.get("")?.rows.keys() ?? [])]).toEqual(["thread:a"]);
  feed.receive(frame({ epoch: "e2", reset: true, rows: [row("thread:z", 1, 1)] }));
  expect([...(now()?.get("")?.rows.keys() ?? [])]).toEqual(["thread:z"]);
});

it("marks the row the person saw once, under its machine's epoch, and reports a refusal", async () => {
  const { command, feed } = setup();
  const machine = { nodeId: "m1", name: "M1" };
  feed.receive(frame({ nodeId: "m1", epoch: "far", reset: true, rows: [row("thread:a", 3, 8)] }));
  await expect(feed.markRead("thread:a", 8, machine)).rejects.toThrow("its machine restarted");
  expect(command.mock.calls).toEqual([[{ type: "mark_group_read", groupKey: "thread:a", untilSeq: 8, epoch: "far", machine }]]);
  await expect(feed.markRead("thread:a", 8), "this host has not reported").rejects.toThrow("not reported");
  expect(command).toHaveBeenCalledTimes(1);
});

it("drops one machine's rows at its reset and all of them when the connection ends", () => {
  const { feed, seen, stop } = setup();
  feed.receive(frame({ reset: true }));
  feed.receive(frame({ nodeId: "m1", reset: true }));
  feed.reset("m1");
  feed.onClosed();
  stop();
  feed.receive(frame({ reset: true }));
  expect(seen.map((rollups) => rollups.size)).toEqual([0, 1, 2, 1, 0]);
});
