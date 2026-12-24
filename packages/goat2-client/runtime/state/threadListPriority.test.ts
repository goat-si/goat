import { describe, expect, it, vi } from "vitest";

import { scopeThreadRef, scopedThreadKey } from "../environment/scoped.ts";
import { HOME, OTHER, remoteTask, thread } from "./__tests__/launchFoldFixtures.ts";
import { markPriorityRead, resolveThreadPriorityRank, withFoldedUnseen } from "./threadListPriority.ts";

const unread = {
  notificationCompletedAt: "2026-10-27T11:00:00.000Z",
  lastVisitedAt: "2026-10-27T10:30:00.000Z",
};
const rank = (shell: ReturnType<typeof thread>, extra: Partial<typeof unread> = {}) =>
  resolveThreadPriorityRank({
    thread: { ...shell, ...extra },
    wokeAt: null,
    hasChildAttention: false,
  });

describe("resolveThreadPriorityRank", () => {
  it("gives a task.create child on another machine a Priority place only while it waits on a person", () => {
    expect(rank(remoteTask("task", { status: "running" }))).toBeNull();
    expect(rank(remoteTask("task"), unread)).toBeNull();
    expect(rank(remoteTask("task", { approval: true }))).toBe(0);
    expect(rank(remoteTask("task", { input: true, status: "running" }))).toBe(0);
  });

  it("keeps a Priority place for a thread an agent launched on another machine", () => {
    const lane = (status: "running" | "completed") =>
      thread("lane", {
        environmentId: OTHER,
        launchedBy: "parent",
        launcherEnvironment: HOME,
        via: "ssh_thread_launch",
        status,
      });
    expect(rank(lane("running"))).toBe(1);
    expect(rank(lane("completed"), unread)).toBe(2);
  });
});

describe("markPriorityRead", () => {
  const key = (id: string) => scopedThreadKey(scopeThreadRef(HOME, thread(id).id));

  it("marks every thread in one call and brings back the rows of the failed ones at once", async () => {
    const [row, first, second, other] = [thread("row"), thread("first"), thread("second"), thread("other")];
    const plan = withFoldedUnseen({ markRead: [other], releaseKeys: [key("other")] }, {
      rows: [row, other],
      unseenUnder: (rowKey) => (rowKey === key("row") ? [first, second] : []),
      canOperate: () => true,
      liftedOnly: () => true,
    });
    expect(plan.releaseKeys).toEqual([key("other"), key("row")]);
    const release = vi.fn();
    const restore = vi.fn();
    const markRead = vi.fn(async () => [first, second, other]);
    await markPriorityRead({ plan, release, restore, markRead });
    expect(release.mock.calls).toEqual([[[key("other"), key("row")]]]);
    expect(markRead.mock.calls).toEqual([[[other, first, second]]]);
    // Two failed children of one row bring that row back once.
    expect(restore.mock.calls).toEqual([[[key("row"), key("other")]]]);
  });

  it("restores nothing when every read was taken, and asks for none when there is nothing to read", async () => {
    const restore = vi.fn();
    const markRead = vi.fn(async () => []);
    await markPriorityRead({ plan: { markRead: [thread("a")], releaseKeys: [] }, release: vi.fn(), restore, markRead });
    await markPriorityRead({ plan: { markRead: [], releaseKeys: [key("a")] }, release: vi.fn(), restore, markRead });
    expect(markRead).toHaveBeenCalledTimes(1);
    expect(restore).not.toHaveBeenCalled();
  });
});
