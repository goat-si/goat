import { describe, expect, it, vi } from "vite-plus/test";
import type { Notification } from "expo-notifications";

const harness = vi.hoisted(() => ({
  os: "android" as "android" | "ios",
  scheduled: [] as Array<{
    readonly identifier: string;
    readonly content: Record<string, unknown>;
    readonly trigger: unknown;
  }>,
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return harness.os;
    },
  },
}));
vi.mock("expo-notifications", () => ({
  AndroidImportance: { MIN: 1, LOW: 2, DEFAULT: 3, HIGH: 4, MAX: 5 },
  AndroidNotificationVisibility: { SECRET: -1, PRIVATE: 0, PUBLIC: 1 },
  scheduleNotificationAsync: vi.fn(async (request: (typeof harness.scheduled)[number]) => {
    harness.scheduled.push(request);
    return request.identifier;
  }),
}));

import { foregroundNotificationBehavior, shouldSuppressForegroundAlert } from "./foregroundNotificationBehavior";
import { createNotificationFatiguePolicy } from "./notificationFatiguePolicy";
import { sendTestNotification } from "./notificationPermissions";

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

describe("the Settings test notification (#5678)", () => {
  /** The request Settings › Send test notification schedules, as expo-notifications hands it to the handler. */
  async function deliveredTestAlert(os: "android" | "ios"): Promise<Notification> {
    harness.os = os;
    harness.scheduled.length = 0;
    await sendTestNotification({
      title: "GOAT test notification",
      body: "Alerts from your computers will look like this.",
    });
    expect(harness.scheduled).toHaveLength(1);
    const request = harness.scheduled[0]!;
    // Native serializers: Android's ChannelAwareTrigger.toBundle() is { channelId }; iOS reports a nil trigger as null.
    return {
      date: 0,
      request: { identifier: request.identifier, content: request.content, trigger: request.trigger },
    } as unknown as Notification;
  }

  const withRequest = (notification: Notification, change: Record<string, unknown>) =>
    ({ ...notification, request: { ...notification.request, ...change } }) as unknown as Notification;

  it("shows the alert the person asked for while GOAT is in front, on Android and iOS", async () => {
    for (const os of ["android", "ios"] as const) {
      const alert = await deliveredTestAlert(os);
      expect(foregroundNotificationBehavior(alert, true)).toMatchObject(SHOWN);
      expect(foregroundNotificationBehavior(alert, false)).toMatchObject(SHOWN);
    }
  });

  it("keeps pushes and other local alerts that copy it silent while GOAT is in front", async () => {
    const alert = await deliveredTestAlert("android");
    const { content } = alert.request;
    const fcm = withRequest(alert, {
      trigger: { type: "push", channelId: "needs_you", remoteMessage: { data: content.data } },
    });
    const apns = withRequest(alert, { trigger: { type: "push", payload: content.data } });
    const otherKind = withRequest(alert, { content: { ...content, data: { kind: "goat-bot-attention" } } });
    const otherIdentifier = withRequest(alert, { identifier: "goat-bot-attention-1" });
    for (const notification of [fcm, apns, otherKind, otherIdentifier]) {
      expect(foregroundNotificationBehavior(notification, true)).toMatchObject(HIDDEN);
    }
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
