import { describe, expect, it } from "vite-plus/test";

import {
  LOCAL_ACTIVITY_MAX_ROWS,
  LOCAL_ACTIVITY_RECENT_END_MS,
  buildLocalAgentActivity,
  buildLocalWatchSnapshot,
  localActivityPhase,
  type LocalActivityThread,
} from "./localAgentActivity";

const NOW = Date.parse("2026-12-12T10:00:00.000Z");

function thread(overrides: Partial<LocalActivityThread> & { readonly threadId: string }): LocalActivityThread {
  return {
    environmentId: "env-1",
    threadTitle: `Thread ${overrides.threadId}`,
    projectTitle: "goat",
    hasPendingApprovals: false,
    hasPendingUserInput: false,
    runStatus: null,
    runEndedAt: null,
    updatedAt: new Date(NOW - 60_000).toISOString(),
    ...overrides,
  };
}

describe("local agent activity snapshot (P9-3 Live Activity and Watch)", () => {
  it("reads each thread's phase from its run and its open asks", () => {
    expect(localActivityPhase(thread({ threadId: "a", hasPendingApprovals: true, runStatus: "waiting" }), NOW)).toBe(
      "waiting_for_approval",
    );
    expect(localActivityPhase(thread({ threadId: "b", hasPendingUserInput: true }), NOW)).toBe("waiting_for_input");
    expect(localActivityPhase(thread({ threadId: "c", runStatus: "running" }), NOW)).toBe("running");
    expect(localActivityPhase(thread({ threadId: "d", runStatus: "queued" }), NOW)).toBe("starting");
    const justEnded = new Date(NOW - 60_000).toISOString();
    expect(localActivityPhase(thread({ threadId: "e", runStatus: "failed", runEndedAt: justEnded }), NOW)).toBe("failed");
    expect(localActivityPhase(thread({ threadId: "f", runStatus: "completed", runEndedAt: justEnded }), NOW)).toBe(
      "completed",
    );
    const longAgo = new Date(NOW - LOCAL_ACTIVITY_RECENT_END_MS - 1).toISOString();
    expect(localActivityPhase(thread({ threadId: "g", runStatus: "completed", runEndedAt: longAgo }), NOW)).toBeNull();
    expect(localActivityPhase(thread({ threadId: "h", runStatus: "cancelled", runEndedAt: justEnded }), NOW)).toBeNull();
    expect(localActivityPhase(thread({ threadId: "i" }), NOW)).toBeNull();
  });

  it("puts asks first, counts every active thread and shows a bounded list", () => {
    const threads = [
      thread({ threadId: "done", runStatus: "completed", runEndedAt: new Date(NOW - 1_000).toISOString() }),
      thread({ threadId: "run-1", runStatus: "running", updatedAt: new Date(NOW - 5_000).toISOString() }),
      thread({ threadId: "run-2", runStatus: "running", updatedAt: new Date(NOW - 1_000).toISOString() }),
      thread({ threadId: "ask", hasPendingApprovals: true, runStatus: "waiting" }),
      thread({ threadId: "input", hasPendingUserInput: true, runStatus: "waiting" }),
      thread({ threadId: "idle" }),
    ];
    const activity = buildLocalAgentActivity(threads, NOW);
    expect(activity).not.toBeNull();
    expect(activity!.activeCount).toBe(4);
    expect(activity!.activities.map((row) => row.threadId)).toEqual(["ask", "input", "run-2", "run-1"]);
    expect(activity!.activities).toHaveLength(LOCAL_ACTIVITY_MAX_ROWS);
    expect(activity!.activities[0]).toMatchObject({
      environmentId: "env-1",
      phase: "waiting_for_approval",
      deepLink: "/threads/env-1/ask",
    });
    expect(activity!.updatedAt).toBe(new Date(NOW).toISOString());
  });

  it("has nothing to show when no thread is working, asking or just finished", () => {
    expect(buildLocalAgentActivity([thread({ threadId: "idle" })], NOW)).toBeNull();
    expect(buildLocalAgentActivity([], NOW)).toBeNull();
  });

  it("gives the Watch an action token only for an approval it can answer", () => {
    const activity = buildLocalAgentActivity(
      [
        thread({ threadId: "ask", hasPendingApprovals: true, runStatus: "waiting" }),
        thread({ threadId: "run", runStatus: "running" }),
      ],
      NOW,
    );
    const snapshot = buildLocalWatchSnapshot(
      activity,
      [{ environmentId: "env-1", threadId: "ask", requestId: "req-1", actionToken: "token-1" }],
      NOW,
    );
    expect(snapshot).toEqual({
      updatedAtMs: NOW,
      activeCount: 2,
      pendingApprovalCount: 1,
      items: [
        {
          environmentId: "env-1",
          threadId: "ask",
          title: "Thread ask",
          project: "goat",
          phase: "waiting_for_approval",
          status: "Approval",
          approvalId: "req-1",
          actionToken: "token-1",
        },
        {
          environmentId: "env-1",
          threadId: "run",
          title: "Thread run",
          project: "goat",
          phase: "running",
          status: "Working",
        },
      ],
    });
    expect(buildLocalWatchSnapshot(null, [], NOW)).toEqual({
      updatedAtMs: NOW,
      activeCount: 0,
      pendingApprovalCount: 0,
      items: [],
    });
  });
});
