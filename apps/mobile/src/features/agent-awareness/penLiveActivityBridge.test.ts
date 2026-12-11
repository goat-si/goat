import { describe, expect, it, vi } from "vite-plus/test";
import type { LiveActivity } from "expo-widgets";

import type { AgentActivityProps, AgentActivityRowProps } from "../../widgets/AgentActivity";
import {
  LIVE_ACTIVITY_LOW_POWER_COALESCE_MS,
  LIVE_ACTIVITY_PROGRESS_COALESCE_MS,
  createPenLiveActivityBridge,
} from "./penLiveActivityBridge";

function makeRow(overrides: Partial<AgentActivityRowProps> = {}): AgentActivityRowProps {
  return {
    environmentId: "env-1",
    threadId: "thread-1",
    projectTitle: "GOAT",
    threadTitle: "Refactor bridge",
    modelTitle: "Codex",
    phase: "running",
    status: "Working",
    updatedAt: "2026-12-11T10:00:00.000Z",
    deepLink: "/threads/env-1/thread-1",
    ...overrides,
  };
}

function makeSnapshot(
  rows: ReadonlyArray<AgentActivityRowProps>,
  overrides: Partial<AgentActivityProps> = {},
): AgentActivityProps {
  const activeCount = rows.filter(
    (row) => row.phase !== "completed" && row.phase !== "failed" && row.phase !== "stale",
  ).length;
  return {
    title: "Agents",
    subtitle: "",
    activeCount,
    updatedAt: "2026-12-11T10:00:00.000Z",
    activities: rows,
    ...overrides,
  };
}

function createFakeLiveActivity(id: string) {
  const updates: Array<{ readonly props: AgentActivityProps; readonly staleDate?: Date }> = [];
  const ends: Array<unknown> = [];
  const instance = {
    getId: () => id,
    update: vi.fn(async (props: AgentActivityProps, staleDate?: Date) => {
      updates.push({ props, ...(staleDate ? { staleDate } : {}) });
    }),
    end: vi.fn(async (policy?: unknown) => {
      ends.push(policy);
    }),
    getPushToken: vi.fn(async () => null),
    addPushTokenListener: vi.fn(() => ({ remove: () => {} })),
  } as unknown as LiveActivity<AgentActivityProps>;
  return { instance, updates, ends };
}

function createFakeClock(initialMs = 1_700_000_000_000) {
  let nowMs = initialMs;
  let nextId = 1;
  const timers = new Map<number, { readonly atMs: number; readonly fn: () => void }>();
  return {
    now: () => nowMs,
    setTimeout: (fn: () => void, ms: number) => {
      const id = nextId++;
      timers.set(id, { atMs: nowMs + Math.max(0, ms), fn });
      return id;
    },
    clearTimeout: (handle: unknown) => {
      timers.delete(handle as number);
    },
    advance(ms: number) {
      const target = nowMs + ms;
      while (true) {
        let earliestId: number | null = null;
        let earliestAt = Infinity;
        for (const [id, entry] of timers) {
          if (entry.atMs <= target && entry.atMs < earliestAt) {
            earliestAt = entry.atMs;
            earliestId = id;
          }
        }
        if (earliestId === null) break;
        const entry = timers.get(earliestId)!;
        timers.delete(earliestId);
        nowMs = entry.atMs;
        entry.fn();
      }
      nowMs = target;
    },
    pendingCount: () => timers.size,
  };
}

describe("penLiveActivityBridge", () => {
  it("coalesces rapid running updates over >=2000ms and deduplicates identical snapshots", async () => {
    const clock = createFakeClock();
    const active = createFakeLiveActivity("la-1");
    const started: Array<AgentActivityProps> = [];
    const bridge = createPenLiveActivityBridge({
      now: clock.now,
      timers: clock,
      isSupported: () => true,
      getActivities: () => (started.length > 0 ? [active.instance] : []),
      startActivity: (props) => {
        started.push(props);
        return active.instance;
      },
      updateActivity: (activity, props, staleDate) => activity.update(props, staleDate),
      endActivity: (activity, policy) => activity.end(policy),
    });

    // Initial active snapshot starts the Live Activity immediately.
    await bridge.publish(makeSnapshot([makeRow({ status: "Step 1" })]));
    expect(started).toHaveLength(1);
    expect(active.updates).toHaveLength(0);

    // Three rapid progress updates within < 2000ms coalesce into one trailing update.
    clock.advance(400);
    await bridge.publish(makeSnapshot([makeRow({ status: "Step 2" })]));
    clock.advance(400);
    await bridge.publish(makeSnapshot([makeRow({ status: "Step 3" })]));
    clock.advance(400);
    await bridge.publish(makeSnapshot([makeRow({ status: "Step 4" })]));
    expect(active.updates).toHaveLength(0);
    expect(clock.pendingCount()).toBe(1);

    // Just before the 2000ms mark, still not flushed.
    clock.advance(LIVE_ACTIVITY_PROGRESS_COALESCE_MS - 1_201);
    expect(active.updates).toHaveLength(0);

    // Crossing the >=2000ms boundary flushes the latest coalesced snapshot once.
    clock.advance(1);
    await Promise.resolve();
    expect(active.updates).toHaveLength(1);
    expect(active.updates[0]?.props.activities[0]?.status).toBe("Step 4");

    // Publishing an identical snapshot after the window is deduplicated.
    clock.advance(LIVE_ACTIVITY_PROGRESS_COALESCE_MS + 100);
    await bridge.publish(makeSnapshot([makeRow({ status: "Step 4" })]));
    expect(active.updates).toHaveLength(1);

    bridge.dispose();
  });

  it("flushes waiting_for_approval, failed, and completed at 0ms and cancels pending progress timer", async () => {
    const clock = createFakeClock();
    const active = createFakeLiveActivity("la-2");
    let started = false;
    const bridge = createPenLiveActivityBridge({
      now: clock.now,
      timers: clock,
      isSupported: () => true,
      getActivities: () => (started ? [active.instance] : []),
      startActivity: () => {
        started = true;
        return active.instance;
      },
      updateActivity: (activity, props, staleDate) => activity.update(props, staleDate),
      endActivity: (activity, policy) => activity.end(policy),
    });

    await bridge.publish(makeSnapshot([makeRow({ phase: "running", status: "Working" })]));
    clock.advance(300);
    // Queue a coalesced running update.
    await bridge.publish(makeSnapshot([makeRow({ phase: "running", status: "Reading files" })]));
    expect(clock.pendingCount()).toBe(1);
    expect(active.updates).toHaveLength(0);

    // Urgent approval arrives 100ms later -> 0ms immediate flush, pending progress timer cancelled.
    clock.advance(100);
    await bridge.publish(
      makeSnapshot([makeRow({ phase: "waiting_for_approval", status: "Approve bash" })]),
    );
    expect(clock.pendingCount()).toBe(0);
    expect(active.updates).toHaveLength(1);
    expect(active.updates[0]?.props.activities[0]?.phase).toBe("waiting_for_approval");

    // Failed transition flushes at 0ms too.
    clock.advance(50);
    await bridge.publish(makeSnapshot([makeRow({ phase: "failed", status: "Failed" })]));
    expect(active.updates).toHaveLength(2);
    expect(active.updates[1]?.props.activities[0]?.phase).toBe("failed");

    // Completed transition flushes at 0ms too.
    clock.advance(50);
    await bridge.publish(makeSnapshot([makeRow({ phase: "completed", status: "Done" })]));
    expect(active.updates).toHaveLength(3);
    expect(active.updates[2]?.props.activities[0]?.phase).toBe("completed");

    bridge.dispose();
  });

  it("widens progress coalescing in Low Power Mode while keeping 0ms flush for approval", async () => {
    const clock = createFakeClock();
    const active = createFakeLiveActivity("la-3");
    let started = false;
    const bridge = createPenLiveActivityBridge({
      now: clock.now,
      timers: clock,
      isSupported: () => true,
      isLowPowerMode: () => true,
      getActivities: () => (started ? [active.instance] : []),
      startActivity: () => {
        started = true;
        return active.instance;
      },
      updateActivity: (activity, props, staleDate) => activity.update(props, staleDate),
      endActivity: (activity, policy) => activity.end(policy),
    });

    await bridge.publish(makeSnapshot([makeRow({ status: "Step 1" })]));
    clock.advance(2_500);
    await bridge.publish(makeSnapshot([makeRow({ status: "Step 2" })]));
    // Still inside Low Power Mode coalesce window (5000ms).
    expect(active.updates).toHaveLength(0);

    clock.advance(LIVE_ACTIVITY_LOW_POWER_COALESCE_MS - 2_500);
    await Promise.resolve();
    expect(active.updates).toHaveLength(1);

    // Approval still flushes at 0ms even under Low Power Mode.
    clock.advance(100);
    await bridge.publish(
      makeSnapshot([makeRow({ phase: "waiting_for_approval", status: "Approve deploy" })]),
    );
    expect(active.updates).toHaveLength(2);
    expect(active.updates[1]?.props.activities[0]?.phase).toBe("waiting_for_approval");

    bridge.dispose();
  });
});
