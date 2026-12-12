import { describe, expect, it, vi } from "vite-plus/test";
import type { Notification } from "expo-notifications";

import { foregroundNotificationBehavior, shouldSuppressForegroundAlert } from "./foregroundNotificationBehavior";
import { createNotificationFatiguePolicy } from "./notificationFatiguePolicy";

const notificationWith = (data: Record<string, unknown>) =>
  ({ request: { identifier: "n", content: { data } } }) as unknown as Notification;

const SHOWN = { shouldShowBanner: true, shouldShowList: true, shouldPlaySound: true };
const LIST_ONLY = { shouldShowBanner: false, shouldShowList: true, shouldPlaySound: false };
const HIDDEN = { shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false };

// Every alert kind the phone can get: the push doorbells, the computer's socket alerts (local: true), GOAT Bot
// attention alerts and older thread deep links.
const ALERTS: ReadonlyArray<Record<string, unknown>> = [
  { v: 1, kind: "bot_reply", eventId: "e-1", environmentId: "env-1", threadId: "thread-1", botId: "main" },
  { v: 1, kind: "turn_completed", eventId: "e-2", environmentId: "env-1", threadId: "thread-2" },
  { v: 1, kind: "turn_failed", eventId: "e-3", environmentId: "env-1", threadId: "thread-3" },
  { v: 1, kind: "needs_you", eventId: "e-4", environmentId: "env-1", threadId: "thread-4", requestId: "r" },
  { v: 1, kind: "needs_you", eventId: "e-5" },
  { v: 1, kind: "bot_reply", eventId: "e-6", environmentId: "env-1", threadId: "thread-1", local: true },
  { kind: "goat-bot-attention", environmentId: "env-1", botId: "main", taskId: "task" },
  { deepLink: "/threads/env-1/thread-7" },
];

describe("alerts while the person is in the app", () => {
  it("never drop a banner, list entry or sound over the app, whatever the alert", () => {
    for (const data of ALERTS) {
      expect(shouldSuppressForegroundAlert({ appActive: true, data })).toBe(true);
      expect(foregroundNotificationBehavior(notificationWith(data), true)).toMatchObject(HIDDEN);
    }
  });

  it("show normally once the app is not in front", () => {
    for (const data of ALERTS) {
      expect(shouldSuppressForegroundAlert({ appActive: false, data })).toBe(false);
      expect(foregroundNotificationBehavior(notificationWith(data), false)).toMatchObject(SHOWN);
    }
  });

  it("never count an alert hidden in the app toward a thread's budget", () => {
    const fatigue = { evaluate: vi.fn() };
    for (const data of ALERTS) foregroundNotificationBehavior(notificationWith(data), true, fatigue);
    expect(fatigue.evaluate).not.toHaveBeenCalled();
  });
});

describe("silent dismiss pushes", () => {
  it("are always suppressed, on FCM content.data and on the iOS APNs trigger.payload", () => {
    const fcmDismiss = notificationWith({
      v: "1",
      kind: "dismiss",
      eventId: "ev-fcm",
      threadId: "thr-1",
      environmentId: "env-1",
      badge: "0",
    });
    const none = { shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false, shouldSetBadge: false };
    expect(foregroundNotificationBehavior(fcmDismiss, true)).toEqual(none);
    expect(foregroundNotificationBehavior(fcmDismiss, false)).toEqual(none);
    expect(shouldSuppressForegroundAlert({ appActive: false, data: { kind: "dismiss" } })).toBe(true);

    const apnsDismiss = {
      request: {
        identifier: "apns-dismiss",
        content: { badge: 1 },
        trigger: {
          type: "push",
          payload: {
            aps: { badge: 1 },
            v: 1,
            kind: "dismiss",
            eventId: "ev-apns",
            threadId: "thr-1",
            environmentId: "env-1",
          },
        },
      },
    } as unknown as Notification;
    expect(foregroundNotificationBehavior(apnsDismiss, false)).toEqual(none);
  });
});

describe("alerts out of the app and the notification fatigue policy (P9-3)", () => {
  const doorbell = (kind: string, eventId: string, threadId = "thread-2") =>
    notificationWith({ v: 1, kind, eventId, environmentId: "env-1", threadId });

  it("drops a repeated event, keeps a fast follow-up on the same thread in the list only, and never holds back an ask", () => {
    let nowMs = 1_000_000;
    const fatigue = createNotificationFatiguePolicy({ now: () => nowMs });
    expect(foregroundNotificationBehavior(doorbell("turn_completed", "e-1"), false, fatigue)).toMatchObject(SHOWN);
    expect(foregroundNotificationBehavior(doorbell("turn_completed", "e-1"), false, fatigue)).toMatchObject(HIDDEN);
    nowMs += 1_000;
    expect(foregroundNotificationBehavior(doorbell("bot_reply", "e-2"), false, fatigue)).toMatchObject(LIST_ONLY);
    expect(foregroundNotificationBehavior(doorbell("needs_you", "e-3"), false, fatigue)).toMatchObject(SHOWN);
    // Another thread has its own budget.
    expect(foregroundNotificationBehavior(doorbell("bot_reply", "e-4", "thread-3"), false, fatigue)).toMatchObject(SHOWN);
  });

  it("never counts a silent dismiss, and leaves alerts that are not doorbells to their own rules", () => {
    const fatigue = { evaluate: vi.fn() };
    foregroundNotificationBehavior(
      notificationWith({ v: 1, kind: "dismiss", eventId: "d", threadId: "thread-2", environmentId: "env-1" }),
      false,
      fatigue,
    );
    expect(
      foregroundNotificationBehavior(notificationWith({ kind: "goat-bot-attention", environmentId: "env-1" }), false, fatigue),
    ).toMatchObject(SHOWN);
    expect(fatigue.evaluate).not.toHaveBeenCalled();
  });
});
