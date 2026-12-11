import { describe, expect, it, vi } from "vite-plus/test";
import type { Notification } from "expo-notifications";

import { foregroundNotificationBehavior, shouldSuppressForegroundAlert } from "./foregroundNotificationBehavior";
import { createNotificationFatiguePolicy } from "./notificationFatiguePolicy";

const VIEWING = "/threads/env-1/thread-1";
const notificationWith = (data: Record<string, unknown>) =>
  ({ request: { identifier: "n", content: { data } } }) as unknown as Notification;

describe("shouldSuppressForegroundAlert", () => {
  const botReply = { v: 1, kind: "bot_reply", eventId: "e", environmentId: "env-1", threadId: "thread-1" };

  it("suppresses a bot reply for the exact thread on screen while the app is active", () => {
    expect(shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: botReply })).toBe(true);
  });

  it("never silences a bot reply without an environment, since thread ids can repeat across machines", () => {
    const { environmentId: _env, ...threadOnly } = botReply;
    expect(shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: threadOnly })).toBe(false);
  });

  it("does not throw on ids that cannot be URI-encoded", () => {
    expect(() =>
      shouldSuppressForegroundAlert({
        appActive: true,
        threadOnScreen: VIEWING,
        data: { ...botReply, threadId: "\uD800", environmentId: "env-1" },
      }),
    ).not.toThrow();
  });

  it("shows bot replies for another thread, another environment or no thread", () => {
    const shows = (data: Record<string, unknown>) =>
      shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data });
    expect(shows({ ...botReply, threadId: "thread-2" })).toBe(false);
    expect(shows({ ...botReply, environmentId: "env-2" })).toBe(false);
    expect(shows({ v: 1, kind: "bot_reply", eventId: "e", botId: "main" })).toBe(false);
  });

  it("suppresses needs_you only when viewing the exact matching thread or Inbox while active", () => {
    const needsYou = { ...botReply, kind: "needs_you" };
    expect(
      shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: needsYou }),
    ).toBe(true);
    expect(
      shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: null, onInboxScreen: true, data: needsYou }),
    ).toBe(true);
    // Different thread or missing environment still shows.
    expect(
      shouldSuppressForegroundAlert({
        appActive: true,
        threadOnScreen: VIEWING,
        data: { ...needsYou, threadId: "thread-2" },
      }),
    ).toBe(false);
    expect(
      shouldSuppressForegroundAlert({
        appActive: true,
        threadOnScreen: VIEWING,
        data: { v: 1, kind: "needs_you", eventId: "e" },
      }),
    ).toBe(false);
    // Background app never suppresses even on Inbox.
    expect(
      shouldSuppressForegroundAlert({ appActive: false, threadOnScreen: null, onInboxScreen: true, data: needsYou }),
    ).toBe(false);
  });

  it("suppresses turn_completed and turn_failed only for the exact thread on screen while active", () => {
    const turnDone = { ...botReply, kind: "turn_completed" };
    const turnFail = { ...botReply, kind: "turn_failed" };
    expect(shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: turnDone })).toBe(true);
    expect(shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: turnFail })).toBe(true);
    expect(
      shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: { ...turnDone, threadId: "other" } }),
    ).toBe(false);
    expect(
      shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: null, onInboxScreen: true, data: turnDone }),
    ).toBe(false);
  });

  it("shows everything when the app is not active or no thread is on screen", () => {
    expect(shouldSuppressForegroundAlert({ appActive: false, threadOnScreen: VIEWING, data: botReply })).toBe(false);
    expect(shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: null, data: botReply })).toBe(false);
  });

  it("keeps the legacy deep-link rule for agent notifications", () => {
    expect(shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: { deepLink: VIEWING } })).toBe(true);
    expect(
      shouldSuppressForegroundAlert({ appActive: true, threadOnScreen: VIEWING, data: { deepLink: "/threads/env-1/other" } }),
    ).toBe(false);
  });
});

describe("foregroundNotificationBehavior", () => {
  it("hides banner, list and sound for a suppressed alert and shows them otherwise", () => {
    const same = foregroundNotificationBehavior(
      notificationWith({ v: 1, kind: "bot_reply", eventId: "e", environmentId: "env-1", threadId: "thread-1" }),
      VIEWING,
    );
    expect(same).toMatchObject({ shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false });
    const sameNeedsYou = foregroundNotificationBehavior(
      notificationWith({ v: 1, kind: "needs_you", eventId: "e", environmentId: "env-1", threadId: "thread-1" }),
      VIEWING,
    );
    expect(sameNeedsYou).toMatchObject({ shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false });
    const otherNeedsYou = foregroundNotificationBehavior(
      notificationWith({ v: 1, kind: "needs_you", eventId: "e", environmentId: "env-1", threadId: "thread-2" }),
      VIEWING,
    );
    expect(otherNeedsYou).toMatchObject({ shouldShowBanner: true, shouldShowList: true, shouldPlaySound: true });
    const inboxNeedsYou = foregroundNotificationBehavior(
      notificationWith({ v: 1, kind: "needs_you", eventId: "e" }),
      null,
      true,
      true,
    );
    expect(inboxNeedsYou).toMatchObject({ shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false });
  });

  it("unconditionally suppresses silent dismiss pushes on both FCM content.data and iOS APNs trigger.payload", () => {
    const fcmDismiss = notificationWith({
      v: "1",
      kind: "dismiss",
      eventId: "ev-fcm",
      threadId: "thr-1",
      environmentId: "env-1",
      badge: "0",
    });
    expect(foregroundNotificationBehavior(fcmDismiss, null, true, false)).toEqual({
      shouldShowBanner: false,
      shouldShowList: false,
      shouldPlaySound: false,
      shouldSetBadge: false,
    });
    expect(foregroundNotificationBehavior(fcmDismiss, null, false, false)).toEqual({
      shouldShowBanner: false,
      shouldShowList: false,
      shouldPlaySound: false,
      shouldSetBadge: false,
    });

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
    expect(foregroundNotificationBehavior(apnsDismiss, null, true, false)).toEqual({
      shouldShowBanner: false,
      shouldShowList: false,
      shouldPlaySound: false,
      shouldSetBadge: false,
    });
  });
});

describe("foreground alerts and the notification fatigue policy (P9-3)", () => {
  const doorbell = (kind: string, eventId: string, threadId = "thread-2") =>
    notificationWith({ v: 1, kind, eventId, environmentId: "env-1", threadId });
  const SHOWN = { shouldShowBanner: true, shouldShowList: true, shouldPlaySound: true };
  const LIST_ONLY = { shouldShowBanner: false, shouldShowList: true, shouldPlaySound: false };
  const HIDDEN = { shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false };

  it("drops a repeated event, keeps a fast follow-up on the same thread in the list only, and never holds back an ask", () => {
    let nowMs = 1_000_000;
    const fatigue = createNotificationFatiguePolicy({ now: () => nowMs });
    expect(foregroundNotificationBehavior(doorbell("turn_completed", "e-1"), VIEWING, true, false, fatigue)).toMatchObject(SHOWN);
    expect(foregroundNotificationBehavior(doorbell("turn_completed", "e-1"), VIEWING, true, false, fatigue)).toMatchObject(HIDDEN);
    nowMs += 1_000;
    expect(foregroundNotificationBehavior(doorbell("bot_reply", "e-2"), VIEWING, true, false, fatigue)).toMatchObject(LIST_ONLY);
    expect(foregroundNotificationBehavior(doorbell("needs_you", "e-3"), VIEWING, true, false, fatigue)).toMatchObject(SHOWN);
    // Another thread has its own budget.
    expect(foregroundNotificationBehavior(doorbell("bot_reply", "e-4", "thread-3"), VIEWING, true, false, fatigue)).toMatchObject(SHOWN);
  });

  it("never counts an alert already silenced for the thread on screen or a silent dismiss", () => {
    const fatigue = { evaluate: vi.fn() };
    foregroundNotificationBehavior(doorbell("bot_reply", "e-on-screen", "thread-1"), VIEWING, true, false, fatigue);
    foregroundNotificationBehavior(
      notificationWith({ v: 1, kind: "dismiss", eventId: "d", threadId: "thread-2", environmentId: "env-1" }),
      VIEWING,
      true,
      false,
      fatigue,
    );
    expect(fatigue.evaluate).not.toHaveBeenCalled();
  });

  it("leaves alerts that are not doorbells to their own rules", () => {
    const fatigue = { evaluate: vi.fn() };
    expect(
      foregroundNotificationBehavior(notificationWith({ kind: "goat-bot-attention", environmentId: "env-1" }), VIEWING, true, false, fatigue),
    ).toMatchObject(SHOWN);
    expect(fatigue.evaluate).not.toHaveBeenCalled();
  });
});
