import { describe, expect, it, vi } from "vite-plus/test";

import {
  createMobileNotificationDismissCoordinator,
  type AuthoritativeEnvironmentSnapshot,
  type MobileNotificationDismissPort,
  type PresentedNotificationLike,
} from "./notificationDismissSync";

function createFakeNotifications(initial: ReadonlyArray<PresentedNotificationLike> = []) {
  const presented = new Map<string, PresentedNotificationLike>(
    initial.map((item) => [item.request.identifier, item]),
  );
  const dismissedIds: Array<string> = [];
  const badgeHistory: Array<number> = [];

  const port: MobileNotificationDismissPort = {
    getPresentedNotificationsAsync: vi.fn(async () => [...presented.values()]),
    dismissNotificationAsync: vi.fn(async (identifier: string) => {
      dismissedIds.push(identifier);
      presented.delete(identifier);
    }),
    setBadgeCountAsync: vi.fn(async (count: number) => {
      badgeHistory.push(count);
      return true;
    }),
  };

  return {
    port,
    presented,
    dismissedIds,
    badgeHistory,
    add(item: PresentedNotificationLike) {
      presented.set(item.request.identifier, item);
    },
  };
}

function fcmNotification(
  id: string,
  data: Record<string, unknown>,
  options: { readonly date?: number; readonly threadIdentifier?: string } = {},
): PresentedNotificationLike {
  return {
    ...(options.date === undefined ? {} : { date: options.date }),
    request: {
      identifier: id,
      content: {
        data,
        ...(options.threadIdentifier === undefined
          ? {}
          : { threadIdentifier: options.threadIdentifier }),
      },
    },
  };
}

function apnsNotification(
  id: string,
  payload: Record<string, unknown>,
  options: { readonly date?: number; readonly threadIdentifier?: string; readonly badge?: number } = {},
): PresentedNotificationLike {
  return {
    ...(options.date === undefined ? {} : { date: options.date }),
    request: {
      identifier: id,
      content: {
        ...(options.threadIdentifier === undefined
          ? {}
          : { threadIdentifier: options.threadIdentifier }),
        ...(options.badge === undefined ? {} : { badge: options.badge }),
      },
      trigger: {
        type: "push",
        payload,
      },
    },
  };
}

describe("createMobileNotificationDismissCoordinator", () => {
  it("dismisses matching delivered notifications on live WS NotificationDismissed with #4931 ask/read semantics and syncs iOS badge incl. 0-clear", async () => {
    const fake = createFakeNotifications([
      fcmNotification("n-reply-a", {
        v: "1",
        kind: "bot_reply",
        eventId: "e1",
        environmentId: "env-1",
        threadId: "thr-a",
      }),
      apnsNotification(
        "n-ask-a",
        {
          aps: { badge: 2, "thread-id": "env-1:thr-a" },
          v: 1,
          kind: "needs_you",
          eventId: "e2",
          environmentId: "env-1",
          threadId: "thr-a",
        },
        { threadIdentifier: "env-1:thr-a" },
      ),
      fcmNotification("n-bot-req-1", {
        kind: "goat-bot-attention",
        environmentId: "env-1",
        taskId: "thr-a",
        requestId: "req-1",
      }),
      fcmNotification("n-other-env", {
        v: "1",
        kind: "bot_reply",
        eventId: "e3",
        environmentId: "env-2",
        threadId: "thr-a",
      }),
    ]);

    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });
    coordinator.setPairedEnvironments(["env-1", "env-2"]);
    coordinator.setEnvironmentConnected("env-1", true);

    // 1. thread_read while 1 ask is still open: drops non-ask reply on env-1, keeps env-1 asks & env-2 reply.
    await coordinator.handleWsDismissal("env-1", {
      sequence: 1,
      threadId: "thr-a",
      reason: "thread_read",
      threadOpenAsks: 1,
      badgeCount: 1,
    });
    expect(fake.dismissedIds).toEqual(["n-reply-a"]);
    expect([...fake.presented.keys()].sort()).toEqual(["n-ask-a", "n-bot-req-1", "n-other-env"]);
    expect(fake.badgeHistory).toEqual([1]);

    // 2. request_resolved with req-1 while another ask stays open (threadOpenAsks=1):
    //    dismisses req-1 specifically, keeps thread-level ask doorbell n-ask-a.
    await coordinator.handleWsDismissal("env-1", {
      sequence: 2,
      threadId: "thr-a",
      requestId: "req-1",
      reason: "request_resolved",
      threadOpenAsks: 1,
      badgeCount: 1,
    });
    expect(fake.dismissedIds).toEqual(["n-reply-a", "n-bot-req-1"]);
    expect([...fake.presented.keys()].sort()).toEqual(["n-ask-a", "n-other-env"]);
    expect(fake.badgeHistory).toEqual([1]);

    // 3. Last ask resolves (threadOpenAsks=0, badgeCount=0): clears n-ask-a and clears iOS badge to 0.
    //    env-2's notification for the same threadId is untouched (strict environment isolation).
    await coordinator.handleWsDismissal("env-1", {
      sequence: 3,
      threadId: "thr-a",
      requestId: "req-2",
      reason: "request_resolved",
      threadOpenAsks: 0,
      badgeCount: 0,
    });
    expect(fake.dismissedIds).toEqual(["n-reply-a", "n-bot-req-1", "n-ask-a"]);
    expect([...fake.presented.keys()]).toEqual(["n-other-env"]);
    expect(fake.badgeHistory).toEqual([1, 0]);
  });

  it("fences stale/duplicate WS sequences without dropping distinct concurrent request dismissals and resets cleanly across sessions", async () => {
    const fake = createFakeNotifications([
      fcmNotification("n-req-a", {
        kind: "goat-bot-attention",
        environmentId: "env-1",
        taskId: "thr-1",
        requestId: "req-a",
      }),
      fcmNotification("n-req-b", {
        kind: "goat-bot-attention",
        environmentId: "env-1",
        taskId: "thr-1",
        requestId: "req-b",
      }),
      fcmNotification("n-ask-1", {
        v: "1",
        kind: "needs_you",
        eventId: "e-ask",
        environmentId: "env-1",
        threadId: "thr-1",
      }),
    ]);

    const onGapDetected = vi.fn();
    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
      onGapDetected,
    });
    coordinator.setPairedEnvironments(["env-1"]);
    coordinator.setEnvironmentConnected("env-1", true);

    // Out-of-order from an older host: seq 2 (req-b, openAsks=1, badge=1) arrives BEFORE seq 1 (req-a, openAsks=2, badge=2).
    await coordinator.handleWsDismissal("env-1", {
      sequence: 2,
      threadId: "thr-1",
      requestId: "req-b",
      reason: "request_resolved",
      threadOpenAsks: 1,
      badgeCount: 1,
    });
    expect(fake.dismissedIds).toEqual(["n-req-b"]);
    expect(fake.badgeHistory).toEqual([1]);

    // Older seq 1 for a DISTINCT request req-a still dismisses req-a, but NEVER regresses badge from 1 -> 2!
    await coordinator.handleWsDismissal("env-1", {
      sequence: 1,
      threadId: "thr-1",
      requestId: "req-a",
      reason: "request_resolved",
      threadOpenAsks: 2,
      badgeCount: 2,
    });
    expect(fake.dismissedIds).toEqual(["n-req-b", "n-req-a"]);
    expect(fake.badgeHistory).toEqual([1]);

    // Stale seq 1 with openAsks=0 arriving after seq 2 must NOT sweep thread-level ask n-ask-1!
    await coordinator.handleWsDismissal("env-1", {
      sequence: 1,
      threadId: "thr-1",
      reason: "thread_read",
      threadOpenAsks: 0,
      badgeCount: 0,
    });
    expect(fake.presented.has("n-ask-1")).toBe(true);
    expect(fake.badgeHistory).toEqual([1]);

    // Sequence gap (2 -> 10) triggers gap callback for authoritative reconciliation.
    await coordinator.handleWsDismissal("env-1", {
      sequence: 10,
      threadId: "thr-1",
      reason: "thread_read",
      threadOpenAsks: 0,
      badgeCount: 0,
    });
    expect(onGapDetected).toHaveBeenCalledWith("env-1");
    expect(fake.presented.has("n-ask-1")).toBe(false);
    expect(fake.badgeHistory).toEqual([1, 0]);

    // Host restart / new WS session resets sequence fence so seq 1 is accepted again.
    fake.add(
      fcmNotification("n-after-restart", {
        v: "1",
        kind: "turn_completed",
        eventId: "e-new",
        environmentId: "env-1",
        threadId: "thr-2",
      }),
    );
    coordinator.resetEnvironmentSession("env-1");
    await coordinator.handleWsDismissal("env-1", {
      sequence: 1,
      threadId: "thr-2",
      reason: "thread_read",
      threadOpenAsks: 0,
      badgeCount: 0,
    });
    expect(fake.presented.has("n-after-restart")).toBe(false);
  });

  it("handles APNs badge-only and FCM data-only silent dismiss pushes safely with dedup, live revalidation, and fail-closed missing env", async () => {
    const fake = createFakeNotifications([
      apnsNotification(
        "n-old-ask",
        {
          aps: { alert: { title: "GOAT", body: "Needs you" }, badge: 2 },
          v: 1,
          kind: "needs_you",
          eventId: "e-old",
          environmentId: "env-1",
          threadId: "thr-1",
        },
        { date: 1000, threadIdentifier: "env-1:thr-1" },
      ),
      apnsNotification(
        "n-newer-ask",
        {
          aps: { alert: { title: "GOAT", body: "Needs you again" }, badge: 1 },
          v: 1,
          kind: "needs_you",
          eventId: "e-new",
          environmentId: "env-1",
          threadId: "thr-2",
        },
        { date: 5000, threadIdentifier: "env-1:thr-2" },
      ),
    ]);

    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });
    coordinator.setPairedEnvironments(["env-1"]);

    // Disconnected FCM data-only dismiss for thr-1 with badge "1" dismisses n-old-ask and sets badge 1.
    const handled1 = await coordinator.handleSilentDismissPush(
      fcmNotification(
        "push-d1",
        {
          v: "1",
          kind: "dismiss",
          eventId: "ev-dismiss-1",
          environmentId: "env-1",
          threadId: "thr-1",
          badge: "1",
        },
        { date: 2000 },
      ),
    );
    expect(handled1).toBe(true);
    expect(fake.dismissedIds).toEqual(["n-old-ask"]);
    expect(fake.badgeHistory).toEqual([1]);

    // Duplicate eventId is ignored idempotently.
    const handledDup = await coordinator.handleSilentDismissPush(
      fcmNotification("push-d1-dup", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-dismiss-1",
        environmentId: "env-1",
        threadId: "thr-1",
        badge: "0",
      }),
    );
    expect(handledDup).toBe(false);
    expect(fake.badgeHistory).toEqual([1]);

    // Delayed silent push (date 2000) for thr-2 MUST NOT dismiss a strictly newer alert (date 5000)!
    await coordinator.handleSilentDismissPush(
      apnsNotification(
        "push-d2-late",
        {
          aps: { badge: 0 },
          v: 1,
          kind: "dismiss",
          eventId: "ev-dismiss-2",
          environmentId: "env-1",
          threadId: "thr-2",
        },
        { date: 2000, badge: 0 },
      ),
    );
    expect(fake.presented.has("n-newer-ask")).toBe(true);

    // When connected and live state proves thr-2 still has an open ask, silent push does NOT dismiss n-newer-ask
    // and does NOT clobber live authoritative badge count!
    coordinator.setEnvironmentConnected("env-1", true);
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 1,
      allConnectedFeedsLoaded: true,
      environments: new Map<string, AuthoritativeEnvironmentSnapshot>([
        [
          "env-1",
          {
            feedLoaded: true,
            shellsLoaded: true,
            openAskThreadIds: new Set(["thr-2"]),
            openRequestIds: new Set(["req-open"]),
            threads: new Map(),
          },
        ],
      ]),
    });
    await coordinator.handleSilentDismissPush(
      fcmNotification(
        "push-d3-stale",
        {
          v: "1",
          kind: "dismiss",
          eventId: "ev-dismiss-3",
          environmentId: "env-1",
          threadId: "thr-2",
          badge: "0",
        },
        { date: 9000 },
      ),
    );
    expect(fake.presented.has("n-newer-ask")).toBe(true);
    expect(fake.badgeHistory.at(-1)).toBe(1);

    // Multi-env fail-closed: a push omitting environmentId NEVER dismisses any notification when >1 env paired.
    coordinator.setPairedEnvironments(["env-1", "env-2"]);
    coordinator.setEnvironmentConnected("env-1", false);
    fake.add(
      fcmNotification("n-no-env", {
        v: "1",
        kind: "bot_reply",
        eventId: "e-no-env",
        threadId: "thr-x",
      }),
    );
    await coordinator.handleSilentDismissPush(
      fcmNotification("push-no-env", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-no-env",
        threadId: "thr-x",
      }),
    );
    expect(fake.presented.has("n-no-env")).toBe(true);
  });

  it("reconciles missed background notifications fail-closed on reconnect/resume only when feed/shell is loaded", async () => {
    const fake = createFakeNotifications([
      fcmNotification(
        "n-ask-resolved",
        {
          v: "1",
          kind: "needs_you",
          eventId: "e-1",
          environmentId: "env-1",
          threadId: "thr-done",
        },
        { date: 1000 },
      ),
      fcmNotification(
        "n-ask-still-open",
        {
          v: "1",
          kind: "needs_you",
          eventId: "e-2",
          environmentId: "env-1",
          threadId: "thr-open",
        },
        { date: 1000 },
      ),
      fcmNotification(
        "n-reply-read",
        {
          v: "1",
          kind: "bot_reply",
          eventId: "e-3",
          environmentId: "env-1",
          threadId: "thr-read",
        },
        { date: 1000 },
      ),
      fcmNotification(
        "n-reply-unread",
        {
          v: "1",
          kind: "bot_reply",
          eventId: "e-4",
          environmentId: "env-1",
          threadId: "thr-unread",
        },
        { date: 1000 },
      ),
      fcmNotification(
        "n-remote-resolved",
        {
          v: "1",
          kind: "needs_you",
          eventId: "e-5",
          environmentId: "env-1",
          threadId: "goat2-remote:peer-node:thr-remote-1",
        },
        { date: 1000 },
      ),
    ]);

    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });
    coordinator.setPairedEnvironments(["env-1"]);
    coordinator.setEnvironmentConnected("env-1", true);

    // Before feed/shells load: fail closed — dismiss NOTHING and do NOT prematurely clear badge to 0!
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 0,
      allConnectedFeedsLoaded: false,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: false,
            shellsLoaded: false,
            openAskThreadIds: new Set(),
            openRequestIds: new Set(),
            threads: new Map(),
          },
        ],
      ]),
    });
    expect(fake.dismissedIds).toEqual([]);
    expect(fake.badgeHistory).toEqual([]);

    // Feed loaded, but thread shells still unloaded: MUST preserve thread-level ask doorbells without requestId!
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 1,
      allConnectedFeedsLoaded: false,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: true,
            shellsLoaded: false,
            openAskThreadIds: new Set(["thr-open"]),
            openRequestIds: new Set(["req-open"]),
            threads: new Map(),
          },
        ],
      ]),
    });
    expect(fake.dismissedIds).toEqual([]);
    expect(fake.badgeHistory).toEqual([]);

    // Once feed & shells load: dismiss resolved asks & authoritatively read replies, keep open asks & unread replies.
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 1,
      allConnectedFeedsLoaded: true,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: true,
            shellsLoaded: true,
            openAskThreadIds: new Set(["thr-open"]),
            openRequestIds: new Set(["req-open"]),
            threads: new Map([
              ["thr-read", { hasPendingAsk: false, lastVisitedAtMs: 5000, latestActivityAtMs: 2000, markedUnread: false }],
              ["thr-unread", { hasPendingAsk: false, lastVisitedAtMs: 500, latestActivityAtMs: 2000, markedUnread: false }],
            ]),
          },
        ],
      ]),
    });
    expect(fake.dismissedIds.sort()).toEqual(["n-ask-resolved", "n-remote-resolved", "n-reply-read"]);
    expect([...fake.presented.keys()].sort()).toEqual(["n-ask-still-open", "n-reply-unread"]);
    expect(fake.badgeHistory).toEqual([1]);
  });

  it("never calls setBadgeCountAsync on Android so BadgeHelper.cancelAll() cannot destroy ongoing t3-agent-activity", async () => {
    const fake = createFakeNotifications([
      fcmNotification("n-android-1", {
        v: "1",
        kind: "needs_you",
        eventId: "e-a1",
        environmentId: "env-1",
        threadId: "thr-1",
      }),
    ]);

    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "android",
      notifications: fake.port,
    });
    coordinator.setPairedEnvironments(["env-1"]);
    coordinator.setEnvironmentConnected("env-1", true);

    await coordinator.handleWsDismissal("env-1", {
      sequence: 1,
      threadId: "thr-1",
      reason: "request_resolved",
      threadOpenAsks: 0,
      badgeCount: 0,
    });
    expect(fake.dismissedIds).toEqual(["n-android-1"]);
    expect(fake.badgeHistory).toEqual([]);
    expect(fake.port.setBadgeCountAsync).not.toHaveBeenCalled();
  });

  it("clears iOS badge to 0 when all paired environments are removed and swallows badge API errors safely", async () => {
    const fake = createFakeNotifications();
    vi.mocked(fake.port.setBadgeCountAsync)
      .mockRejectedValueOnce(new Error("badge permission denied"))
      .mockResolvedValue(true);

    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });
    coordinator.setPairedEnvironments(["env-1"]);
    await coordinator.handleSilentDismissPush(
      fcmNotification("push-1", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-1",
        environmentId: "env-1",
        threadId: "thr-1",
        badge: "3",
      }),
    );
    // Error was swallowed without throwing, and badge did not lock lastAppliedBadge on failure.
    await coordinator.setPairedEnvironments([]);
    expect(fake.port.setBadgeCountAsync).toHaveBeenLastCalledWith(0);
  });

  it("normalizes iOS UNNotification.date seconds against millisecond lastVisitedAtMs watermarks", async () => {
    const fake = createFakeNotifications([
      apnsNotification(
        "n-ios-seconds-read",
        {
          v: 1,
          kind: "bot_reply",
          eventId: "e-ios-sec",
          environmentId: "env-1",
          threadId: "thr-sec",
        },
        { date: 1_765_000_000 }, // iOS Unix seconds
      ),
    ]);
    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });
    coordinator.setPairedEnvironments(["env-1"]);
    coordinator.setEnvironmentConnected("env-1", true);
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 0,
      allConnectedFeedsLoaded: true,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: true,
            shellsLoaded: true,
            openAskThreadIds: new Set(),
            openRequestIds: new Set(),
            threads: new Map([
              [
                "thr-sec",
                {
                  hasPendingAsk: false,
                  lastVisitedAtMs: 1_765_000_005_000, // 5 seconds later in ms
                  latestActivityAtMs: 1_765_000_000_000,
                  markedUnread: false,
                },
              ],
            ]),
          },
        ],
      ]),
    });
    expect(fake.dismissedIds).toEqual(["n-ios-seconds-read"]);
    expect(fake.badgeHistory).toEqual([0]);
  });

  it("drops stale-session WS callbacks when a session resets while getPresentedNotificationsAsync is in flight", async () => {
    let resolvePresented: ((value: ReadonlyArray<PresentedNotificationLike>) => void) | undefined;
    const dismissedIds: Array<string> = [];
    const badgeHistory: Array<number> = [];
    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: {
        getPresentedNotificationsAsync: () =>
          new Promise((resolve) => {
            resolvePresented = resolve;
          }),
        dismissNotificationAsync: async (id) => {
          dismissedIds.push(id);
        },
        setBadgeCountAsync: async (count) => {
          badgeHistory.push(count);
          return true;
        },
      },
    });
    coordinator.setPairedEnvironments(["env-1"]);
    coordinator.setEnvironmentConnected("env-1", true);
    const oldEpoch = coordinator.resetEnvironmentSession("env-1");

    const pending = coordinator.handleWsDismissal(
      "env-1",
      {
        sequence: 1,
        threadId: "thr-1",
        reason: "thread_read",
        threadOpenAsks: 0,
        badgeCount: 0,
      },
      oldEpoch,
    );
    await Promise.resolve();
    // Session reconnects before getPresentedNotificationsAsync finishes.
    coordinator.resetEnvironmentSession("env-1");
    resolvePresented?.([
      fcmNotification("n-fresh", {
        v: "1",
        kind: "bot_reply",
        eventId: "e-fresh",
        environmentId: "env-1",
        threadId: "thr-1",
      }),
    ]);

    expect(await pending).toBe(false);
    expect(dismissedIds).toEqual([]);
    expect(badgeHistory).toEqual([]);
  });

  it("merges multi-host disconnected push hints with Math.max without double-counting or clearing another host", async () => {
    const fake = createFakeNotifications();
    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });
    await coordinator.setPairedEnvironments(["env-1", "env-2"]);

    await coordinator.handleSilentDismissPush(
      fcmNotification("p1", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-m1",
        environmentId: "env-1",
        threadId: "thr-1",
        badge: "2",
      }),
    );
    await coordinator.handleSilentDismissPush(
      fcmNotification("p2", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-m2",
        environmentId: "env-2",
        threadId: "thr-2",
        badge: "3",
      }),
    );
    // env-1 dropping to 0 must NOT clear env-2's 3.
    await coordinator.handleSilentDismissPush(
      fcmNotification("p3", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-m3",
        environmentId: "env-1",
        threadId: "thr-3",
        badge: "0",
      }),
    );
    // env-2 dropping to 0 finally clears the OS badge to 0.
    await coordinator.handleSilentDismissPush(
      fcmNotification("p4", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-m4",
        environmentId: "env-2",
        threadId: "thr-4",
        badge: "0",
      }),
    );
    expect(fake.badgeHistory).toEqual([2, 3, 0]);
  });

  it("enforces C-Gate invariants: live WS revalidation, connected push fail-closed, disconnect epoch invalidation, and initial sequence gap detection", async () => {
    const fake = createFakeNotifications([
      fcmNotification(
        "n-live-ask",
        {
          v: "1",
          kind: "needs_you",
          eventId: "e-live-ask",
          environmentId: "env-1",
          threadId: "thr-1",
        },
        { date: 2000 },
      ),
      fcmNotification(
        "n-newer-reply",
        {
          v: "1",
          kind: "bot_reply",
          eventId: "e-newer-reply",
          environmentId: "env-1",
          threadId: "thr-1",
        },
        { date: 6000 },
      ),
      fcmNotification("n-connected-req", {
        kind: "goat-bot-attention",
        environmentId: "env-1",
        taskId: "thr-2",
        requestId: "req-2",
      }),
    ]);

    const onGapDetected = vi.fn();
    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
      onGapDetected,
    });
    await coordinator.setPairedEnvironments(["env-1", "env-2"]);
    const epoch = coordinator.resetEnvironmentSession("env-1");
    coordinator.setEnvironmentConnected("env-1", true);

    // 1. Connected silent push BEFORE authoritative snapshot / feed loads fails closed (never falls through to disconnected path).
    await coordinator.handleSilentDismissPush(
      fcmNotification("push-unloaded", {
        v: "1",
        kind: "dismiss",
        eventId: "ev-conn-unloaded",
        environmentId: "env-1",
        threadId: "thr-2",
        requestId: "req-2",
        badge: "0",
      }),
    );
    expect(fake.presented.has("n-connected-req")).toBe(true);
    expect(fake.badgeHistory).toEqual([]);

    // 2. Load live authoritative state showing thr-1 has an open ask and lastVisitedAtMs = 4000 (< reply date 6000).
    //    Partial multi-host load (allConnectedFeedsLoaded: false) must NOT write badge 0.
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1", "env-2"],
      summaryBadgeCount: 0,
      allConnectedFeedsLoaded: false,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: true,
            shellsLoaded: true,
            openAskThreadIds: new Set(["thr-1"]),
            openRequestIds: new Set(["req-2"]),
            threads: new Map([
              [
                "thr-1",
                {
                  hasPendingAsk: true,
                  lastVisitedAtMs: 4000,
                  latestActivityAtMs: 6000,
                  markedUnread: false,
                },
              ],
            ]),
          },
        ],
      ]),
    });
    expect(fake.badgeHistory).toEqual([]);

    // 3. Stale WS sweep starting at sequence 5 (> 1 triggers onGapDetected!) is contradicted by live state:
    //    preserves both n-live-ask (still open) and n-newer-reply (date 6000 > lastVisitedAtMs 4000).
    await coordinator.handleWsDismissal(
      "env-1",
      {
        sequence: 5,
        threadId: "thr-1",
        reason: "thread_read",
        threadOpenAsks: 0,
      },
      epoch,
    );
    expect(onGapDetected).toHaveBeenCalledWith("env-1");
    expect(fake.presented.has("n-live-ask")).toBe(true);
    expect(fake.presented.has("n-newer-reply")).toBe(true);

    // 4. Disconnect immediately invalidates queued WS operations for the old epoch even before a new session connects.
    coordinator.setEnvironmentConnected("env-1", false);
    const afterDisconnect = await coordinator.handleWsDismissal(
      "env-1",
      {
        sequence: 6,
        threadId: "thr-2",
        requestId: "req-2",
        reason: "request_resolved",
        threadOpenAsks: 0,
        badgeCount: 0,
      },
      epoch,
    );
    expect(afterDisconnect).toBe(false);
    expect(fake.presented.has("n-connected-req")).toBe(true);
  });

  it("defers WS thread sweeps and badge 0 while authoritative feeds/shells are loading, and never lets a queued syncAuthoritativeState reset a newly connected session", async () => {
    const fake = createFakeNotifications([
      fcmNotification("n-loading-ask", {
        v: "1",
        kind: "needs_you",
        eventId: "e-loading-ask",
        environmentId: "env-1",
        threadId: "thr-1",
      }),
      fcmNotification("n-loading-reply", {
        v: "1",
        kind: "bot_reply",
        eventId: "e-loading-reply",
        environmentId: "env-1",
        threadId: "thr-1",
      }),
    ]);

    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });
    await coordinator.setPairedEnvironments(["env-1"]);
    const epoch = coordinator.resetEnvironmentSession("env-1");
    coordinator.setEnvironmentConnected("env-1", true);

    // Register an unloaded authoritative snapshot for env-1 (as runtime does on connect).
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 0,
      allConnectedFeedsLoaded: false,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: false,
            shellsLoaded: false,
            openAskThreadIds: new Set(),
            openRequestIds: new Set(),
            threads: new Map(),
          },
        ],
      ]),
    });

    // Live WS thread_read with badgeCount 0 while feed/shells are still unloaded must NOT sweep notifications or flash badge 0!
    await coordinator.handleWsDismissal(
      "env-1",
      {
        sequence: 1,
        threadId: "thr-1",
        reason: "thread_read",
        threadOpenAsks: 0,
        badgeCount: 0,
      },
      epoch,
    );
    expect(fake.presented.has("n-loading-ask")).toBe(true);
    expect(fake.presented.has("n-loading-reply")).toBe(true);
    expect(fake.badgeHistory).toEqual([]);

    // A queued syncAuthoritativeState captured before env-1 connected (empty connectedEnvironmentIds)
    // must NEVER reset env-1's active session epoch!
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: [],
      summaryBadgeCount: 0,
      allConnectedFeedsLoaded: false,
      environments: new Map(),
    });
    // Subsequent WS dismissal on the SAME epoch must still be accepted!
    const accepted = await coordinator.handleWsDismissal(
      "env-1",
      {
        sequence: 2,
        threadId: "thr-1",
        reason: "request_resolved",
        requestId: "req-x",
        threadOpenAsks: 1,
        badgeCount: 1,
      },
      epoch,
    );
    expect(accepted).toBe(true);
    expect(fake.badgeHistory).toEqual([1]);
  });

  it("fails closed on WS request_resolved(threadOpenAsks=0) and silent push sweeps after invalidateAuthoritative until fresh sync runs", async () => {
    const fake = createFakeNotifications([
      fcmNotification("notif-B", {
        environmentId: "env-1",
        threadId: "thr-1",
        requestId: "req-B",
        kind: "needs_you",
      }),
    ]);
    const coordinator = createMobileNotificationDismissCoordinator({
      platform: "ios",
      notifications: fake.port,
    });

    await coordinator.setPairedEnvironments(["env-1"]);
    const epoch = coordinator.resetEnvironmentSession("env-1");
    coordinator.setEnvironmentConnected("env-1", true);

    // Initial authoritative snapshot only knows req-A.
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 1,
      allConnectedFeedsLoaded: true,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: true,
            shellsLoaded: true,
            openAskThreadIds: new Set(["thr-1"]),
            openRequestIds: new Set(["req-A"]),
            threads: new Map(),
          },
        ],
      ]),
    });

    // Re-add notif-B (representing a fresh notification arriving right as req-A is replaced by req-B).
    fake.add(
      fcmNotification("notif-B", {
        environmentId: "env-1",
        threadId: "thr-1",
        requestId: "req-B",
        kind: "needs_you",
      }),
    );

    // Runtime synchronously marks authoritative state dirty on feed change (before 250 ms coalesced sync).
    coordinator.invalidateAuthoritative();

    // Immediate WS request_resolved(req-A, threadOpenAsks=0) MUST NOT dismiss still-open notif-B.
    await coordinator.handleWsDismissal(
      "env-1",
      {
        sequence: 1,
        threadId: "thr-1",
        requestId: "req-A",
        reason: "request_resolved",
        threadOpenAsks: 0,
        badgeCount: 0,
      },
      epoch,
    );
    expect(fake.presented.has("notif-B")).toBe(true);

    // Immediate thread-wide silent push MUST NOT dismiss still-open notif-B either.
    const pushHandled = await coordinator.handleSilentDismissPush({
      v: 1,
      kind: "dismiss",
      eventId: "ev-dirty-1",
      environmentId: "env-1",
      threadId: "thr-1",
      sequence: 1,
    });
    expect(pushHandled).toBe(true);
    expect(fake.presented.has("notif-B")).toBe(true);

    // Fresh authoritative sync clears dirty and keeps notif-B open.
    await coordinator.syncAuthoritativeState({
      connectedEnvironmentIds: ["env-1"],
      summaryBadgeCount: 1,
      allConnectedFeedsLoaded: true,
      environments: new Map([
        [
          "env-1",
          {
            feedLoaded: true,
            shellsLoaded: true,
            openAskThreadIds: new Set(["thr-1"]),
            openRequestIds: new Set(["req-B"]),
            threads: new Map(),
          },
        ],
      ]),
    });
    expect(fake.presented.has("notif-B")).toBe(true);
  });
});
