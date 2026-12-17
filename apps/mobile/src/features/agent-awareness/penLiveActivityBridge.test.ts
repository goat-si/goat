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
    modelTitle: "Assistant",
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
    await bridge.flush();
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

  it("serializes delayed updates so a slow running update never overwrites an urgent approval or clear", async () => {
    const clock = createFakeClock();
    const appliedOrder: Array<string> = [];
    const resolvers: Array<() => void> = [];
    let started = false;
    const ended: Array<unknown> = [];

    const active = {
      getId: () => "la-serial",
      update: vi.fn((props: AgentActivityProps) => {
        const label = `${props.activities[0]?.phase}:${props.activities[0]?.status}`;
        return new Promise<void>((resolve) => {
          resolvers.push(() => {
            appliedOrder.push(label);
            resolve();
          });
        });
      }),
      end: vi.fn(async (policy?: unknown) => {
        ended.push(policy);
        appliedOrder.push("cleared");
      }),
      getPushToken: vi.fn(async () => null),
      addPushTokenListener: vi.fn(() => ({ remove: () => {} })),
    } as unknown as LiveActivity<AgentActivityProps>;

    const bridge = createPenLiveActivityBridge({
      now: clock.now,
      timers: clock,
      isSupported: () => true,
      getActivities: () => (started ? [active] : []),
      startActivity: () => {
        started = true;
        return active;
      },
      updateActivity: (activity, props, staleDate) => activity.update(props, staleDate),
      endActivity: (activity, policy) => activity.end(policy),
    });

    await bridge.publish(makeSnapshot([makeRow({ status: "Start" })]));
    clock.advance(LIVE_ACTIVITY_PROGRESS_COALESCE_MS + 100);

    // Kick off a slow running update and let it enter updateActivity natively (in-flight).
    const slowRunning = bridge.publish(makeSnapshot([makeRow({ phase: "running", status: "Slow" })]));
    await Promise.resolve();
    expect(resolvers).toHaveLength(1);

    // Urgent approval arrives while slowRunning is still in-flight.
    const urgentApproval = bridge.publish(
      makeSnapshot([makeRow({ phase: "waiting_for_approval", status: "Approve now" })]),
    );
    // Clear arrives right after approval while slowRunning is still in-flight.
    const clearOp = bridge.clear("immediate");

    // Still only the first in-flight update should have started natively until it settles.
    expect(resolvers).toHaveLength(1);
    resolvers[0]!();
    await slowRunning;

    // Because clearOp superseded urgentApproval before urgentApproval ran, urgentApproval is dropped
    // and clearOp runs strictly AFTER slowRunning finishes.
    await urgentApproval;
    await clearOp;
    expect(appliedOrder).toEqual(["running:Slow", "cleared"]);
    expect(ended).toHaveLength(1);

    // After clear, a new snapshot with the same content is NOT blocked by stale signature.
    started = false;
    await bridge.publish(makeSnapshot([makeRow({ phase: "running", status: "Slow" })]));
    expect(started).toBe(true);

    bridge.dispose();
  });

  it("does not drop a return-to-A update while a slow B update is in flight (A -> slow B -> A)", async () => {
    const clock = createFakeClock();
    const appliedStatuses: Array<string> = [];
    const resolvers: Array<() => void> = [];
    let started = false;

    const active = {
      getId: () => "la-aba",
      update: vi.fn((props: AgentActivityProps) => {
        const status = props.activities[0]?.status ?? "";
        return new Promise<void>((resolve) => {
          resolvers.push(() => {
            appliedStatuses.push(status);
            resolve();
          });
        });
      }),
      end: vi.fn(async () => {}),
      getPushToken: vi.fn(async () => null),
      addPushTokenListener: vi.fn(() => ({ remove: () => {} })),
    } as unknown as LiveActivity<AgentActivityProps>;

    const bridge = createPenLiveActivityBridge({
      now: clock.now,
      timers: clock,
      isSupported: () => true,
      getActivities: () => (started ? [active] : []),
      startActivity: (props) => {
        started = true;
        appliedStatuses.push(props.activities[0]?.status ?? "");
        return active;
      },
      updateActivity: (activity, props, staleDate) => activity.update(props, staleDate),
      endActivity: (activity, policy) => activity.end(policy),
    });

    const stateA = makeSnapshot([makeRow({ phase: "waiting_for_approval", status: "State A" })]);
    const stateB = makeSnapshot([makeRow({ phase: "failed", status: "State B" })]);

    // Initial state A starts activity.
    await bridge.publish(stateA);
    expect(appliedStatuses).toEqual(["State A"]);

    // State B starts in-flight (delayed).
    const slowB = bridge.publish(stateB);
    await Promise.resolve();
    expect(resolvers).toHaveLength(1);

    // State A arrives again while B is still in-flight: must NOT be dropped against old lastFlushedSignature.
    const returnToA = bridge.publish(stateA);

    // Settle slow B, then settle return-to-A.
    resolvers[0]!();
    await slowB;
    await Promise.resolve();
    expect(resolvers).toHaveLength(2);
    resolvers[1]!();
    await returnToA;

    expect(appliedStatuses).toEqual(["State A", "State B", "State A"]);
    bridge.dispose();
  });

  it("flushes a recurring identical approval immediately when a coalesced running update is in flight", async () => {
    const clock = createFakeClock();
    const resolvers: Array<() => void> = [];
    const appliedStatuses: Array<string> = [];
    let started = false;
    const active = {
      id: "la-recurring-approval",
      update: vi.fn((props: AgentActivityProps) => {
        const status = props.activities[0]?.status ?? "";
        return new Promise<void>((resolve) => {
          resolvers.push(() => {
            appliedStatuses.push(status);
            resolve();
          });
        });
      }),
      end: vi.fn(async () => {}),
      getPushToken: vi.fn(async () => null),
      addPushTokenListener: vi.fn(() => ({ remove: () => {} })),
    } as unknown as LiveActivity<AgentActivityProps>;

    const bridge = createPenLiveActivityBridge({
      now: clock.now,
      timers: clock,
      isSupported: () => true,
      getActivities: () => (started ? [active] : []),
      startActivity: (props) => {
        started = true;
        appliedStatuses.push(props.activities[0]?.status ?? "");
        return active;
      },
      updateActivity: (activity, props, staleDate) => activity.update(props, staleDate),
      endActivity: (activity, policy) => activity.end(policy),
    });

    const approvalA = makeSnapshot([makeRow({ phase: "waiting_for_approval", status: "Approve tool" })]);
    const runningB = makeSnapshot([makeRow({ phase: "running", status: "Running step" })]);

    await bridge.publish(approvalA);
    clock.advance(2_100);
    // Elapsed >= 2s window -> runningB submits via the non-urgent elapsed path and stays in flight.
    const slowRunning = bridge.publish(runningB);
    await Promise.resolve();
    expect(resolvers).toHaveLength(1);

    // Same approvalA returns while runningB is in flight -> must flush immediately (0 timers queued).
    const returnApproval = bridge.publish(approvalA);
    expect(clock.pendingCount()).toBe(0);

    resolvers[0]?.();
    await slowRunning;
    await Promise.resolve();
    expect(resolvers).toHaveLength(2);
    resolvers[1]?.();
    await returnApproval;

    expect(appliedStatuses).toEqual(["Approve tool", "Running step", "Approve tool"]);
    bridge.dispose();
  });
});
