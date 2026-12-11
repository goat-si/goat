import { DEFAULT_HOST_NOTIFICATION_SETTINGS } from "@goat2/client/notifications";
import { describe, expect, it } from "vite-plus/test";

import { createNotificationFatiguePolicy } from "./notificationFatiguePolicy";

describe("notificationFatiguePolicy", () => {
  it("coalesces rapid non-urgent alerts per thread and deduplicates duplicate eventIds", () => {
    let nowMs = 1_700_000_000_000;
    const policy = createNotificationFatiguePolicy({
      now: () => nowMs,
      config: {
        coalesceWindowMs: 15_000,
        burstCapPerThread: 3,
        burstWindowMs: 120_000,
        quietEscalationDelayMs: 30_000,
        maxTrackedThreads: 16,
      },
    });

    const first = policy.evaluate({
      eventId: "ev-1",
      kind: "turn_completed",
      environmentId: "env-1",
      threadId: "thr-1",
    });
    expect(first.verdict).toBe("deliver");

    // Duplicate eventId is always coalesced/ignored.
    const dup = policy.evaluate({
      eventId: "ev-1",
      kind: "turn_completed",
      environmentId: "env-1",
      threadId: "thr-1",
    });
    expect(dup.verdict).toBe("coalesce");
    expect(dup.reason).toBe("duplicate_event");

    // Rapid second alert on same thread within 15s coalesces.
    nowMs += 5_000;
    const second = policy.evaluate({
      eventId: "ev-2",
      kind: "turn_completed",
      environmentId: "env-1",
      threadId: "thr-1",
    });
    expect(second.verdict).toBe("coalesce");
    expect(second.reason).toBe("coalesce_window");
    expect(second.coalescedCount).toBe(1);

    // Different thread is unaffected by thr-1's coalesce window.
    const otherThread = policy.evaluate({
      eventId: "ev-3",
      kind: "turn_completed",
      environmentId: "env-1",
      threadId: "thr-2",
    });
    expect(otherThread.verdict).toBe("deliver");
  });

  it("applies per-thread burst cap to noisy updates without ever dropping needs_you", () => {
    let nowMs = 1_700_000_000_000;
    const policy = createNotificationFatiguePolicy({
      now: () => nowMs,
      config: {
        coalesceWindowMs: 1_000,
        burstCapPerThread: 2,
        burstWindowMs: 60_000,
        quietEscalationDelayMs: 30_000,
        maxTrackedThreads: 16,
      },
    });

    expect(
      policy.evaluate({ eventId: "b-1", kind: "bot_reply", environmentId: "e1", threadId: "t1" })
        .verdict,
    ).toBe("deliver");
    nowMs += 2_000;
    expect(
      policy.evaluate({ eventId: "b-2", kind: "bot_reply", environmentId: "e1", threadId: "t1" })
        .verdict,
    ).toBe("deliver");
    nowMs += 2_000;
    // 3rd noisy alert inside burstWindowMs downgrades to deliver_quiet, 4th coalesces.
    const third = policy.evaluate({
      eventId: "b-3",
      kind: "bot_reply",
      environmentId: "e1",
      threadId: "t1",
    });
    expect(third.verdict).toBe("deliver_quiet");
    expect(third.reason).toBe("burst_cap_quiet");

    nowMs += 2_000;
    const fourth = policy.evaluate({
      eventId: "b-4",
      kind: "bot_reply",
      environmentId: "e1",
      threadId: "t1",
    });
    expect(fourth.verdict).toBe("coalesce");
    expect(fourth.reason).toBe("burst_cap_coalesce");

    // Urgent needs_you is exempt from non-urgent burst cap.
    nowMs += 100;
    const urgent = policy.evaluate({
      eventId: "u-1",
      kind: "needs_you",
      environmentId: "e1",
      threadId: "t1",
    });
    expect(urgent.verdict).toBe("deliver");
  });

  it("enforces quiet hours and supports one-shot quiet escalation for held needs_you", () => {
    // 23:30 UTC inside 22:00-07:00 UTC quiet window.
    let nowMs = Date.UTC(2026, 11, 11, 23, 30, 0);
    const hostSettings = {
      ...DEFAULT_HOST_NOTIFICATION_SETTINGS,
      heldEscalationSecs: 30,
      muteExemptNeedsYou: false,
      quietHours: {
        enabled: true,
        start: "22:00",
        end: "07:00",
        timezone: "UTC",
      },
    };
    const policy = createNotificationFatiguePolicy({
      now: () => nowMs,
      hostSettings,
    });

    const nonUrgent = policy.evaluate({
      eventId: "q-1",
      kind: "turn_completed",
      environmentId: "e1",
      threadId: "t1",
    });
    expect(nonUrgent.verdict).toBe("suppress_quiet_hours");

    // Held needs_you during quiet hours when muteExemptNeedsYou=false suppresses initially,
    // then escalates quietly once after heldEscalationSecs (30s).
    const held = policy.evaluate({
      eventId: "q-need-1",
      kind: "needs_you",
      environmentId: "e1",
      threadId: "t1",
      requestId: "req-1",
    });
    expect(held.verdict).toBe("suppress_quiet_hours");

    nowMs += 15_000;
    expect(policy.evaluatePendingEscalations()).toEqual([]);

    nowMs += 15_000;
    const escalated = policy.evaluatePendingEscalations();
    expect(escalated).toHaveLength(1);
    expect(escalated[0]).toMatchObject({
      requestId: "req-1",
      verdict: "deliver_quiet",
      reason: "quiet_escalation",
    });

    // Never repeats escalation for the same request.
    nowMs += 60_000;
    expect(policy.evaluatePendingEscalations()).toEqual([]);
  });
});
