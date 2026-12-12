import { describe, expect, it } from "vite-plus/test";

import {
  decodeDoorbell,
  decodeSilentDismissPush,
  doorbellFromNotification,
  doorbellTapRoute,
  silentDismissFromNotification,
} from "./doorbell";

const known = (ids: ReadonlyArray<string>) => (id: string) => ids.includes(id);

describe("decodeDoorbell", () => {
  it("reads a v1 bot_reply doorbell with optional ids", () => {
    expect(
      decodeDoorbell({ v: 1, kind: "bot_reply", eventId: "ev-1", threadId: "t-1", botId: "main", environmentId: "env-1" }),
    ).toEqual({ v: 1, kind: "bot_reply", eventId: "ev-1", threadId: "t-1", botId: "main", environmentId: "env-1" });
  });

  it("reads an opaque needs_you doorbell with only an event id", () => {
    expect(decodeDoorbell({ v: 1, kind: "needs_you", eventId: "ev-2" })).toEqual({ v: 1, kind: "needs_you", eventId: "ev-2" });
  });

  it("accepts the version as a string, as FCM data messages deliver every value as a string", () => {
    expect(decodeDoorbell({ v: "1", kind: "needs_you", eventId: "ev-3" })?.kind).toBe("needs_you");
    expect(decodeDoorbell({ v: "1", kind: "turn_completed", eventId: "ev-4", threadId: "t-4", environmentId: "env-1" })).toEqual({
      v: 1,
      kind: "turn_completed",
      eventId: "ev-4",
      threadId: "t-4",
      environmentId: "env-1",
    });
    expect(decodeDoorbell({ v: 1, kind: "turn_failed", eventId: "ev-5" })?.kind).toBe("turn_failed");
  });

  it("rejects other versions, kinds, missing event ids and non-objects", () => {
    expect(decodeDoorbell({ v: 2, kind: "bot_reply", eventId: "e" })).toBeNull();
    expect(decodeDoorbell({ v: 1, kind: "finished", eventId: "e" })).toBeNull();
    expect(decodeDoorbell({ v: 1, kind: "bot_reply" })).toBeNull();
    expect(decodeDoorbell({ v: 1, kind: "bot_reply", eventId: "" })).toBeNull();
    expect(decodeDoorbell(null)).toBeNull();
    expect(decodeDoorbell("doorbell")).toBeNull();
  });

  it("drops malformed optional ids instead of rejecting the doorbell", () => {
    expect(decodeDoorbell({ v: 1, kind: "bot_reply", eventId: "e", threadId: 7, environmentId: "" })).toEqual({
      v: 1,
      kind: "bot_reply",
      eventId: "e",
    });
  });

  it("drops ids with lone surrogates, which cannot be URI-encoded, and rejects such an event id", () => {
    expect(decodeDoorbell({ v: 1, kind: "bot_reply", eventId: "e", threadId: "a\uD800", environmentId: "\uDC00" })).toEqual({
      v: 1,
      kind: "bot_reply",
      eventId: "e",
    });
    expect(decodeDoorbell({ v: 1, kind: "bot_reply", eventId: "\uD800" })).toBeNull();
  });

  it("reads the doorbell from a notification or a notification response", () => {
    const notification = { request: { identifier: "n", content: { data: { v: 1, kind: "needs_you", eventId: "e" } } } };
    expect(doorbellFromNotification(notification)?.kind).toBe("needs_you");
    expect(doorbellFromNotification({ notification })?.kind).toBe("needs_you");
    expect(doorbellFromNotification({ request: { content: { data: { kind: "goat-bot-attention" } } } })).toBeNull();
  });

  it("extracts iOS direct APNs doorbells from request.trigger.payload even when content.data is absent or unrelated", () => {
    const apnsNotification = {
      request: {
        identifier: "apns-1",
        content: { data: { unrelated: true } },
        trigger: {
          type: "push",
          payload: {
            aps: { alert: { title: "GOAT", body: "Needs you" }, badge: 2, "thread-id": "env-1:thr-1" },
            v: 1,
            kind: "needs_you",
            eventId: "ev-apns",
            threadId: "thr-1",
            environmentId: "env-1",
          },
        },
      },
    };
    expect(doorbellFromNotification(apnsNotification)).toEqual({
      v: 1,
      kind: "needs_you",
      eventId: "ev-apns",
      threadId: "thr-1",
      environmentId: "env-1",
    });
  });
});

describe("decodeSilentDismissPush & silentDismissFromNotification", () => {
  it("decodes an FCM data-only silent dismiss payload with string fields", () => {
    expect(
      decodeSilentDismissPush({
        v: "1",
        kind: "dismiss",
        eventId: "ev-d1",
        threadId: "thr-1",
        environmentId: "env-1",
        badge: "3",
        seq: "12",
      }),
    ).toEqual({
      v: 1,
      kind: "dismiss",
      eventId: "ev-d1",
      threadId: "thr-1",
      environmentId: "env-1",
      badgeCount: 3,
      sequence: 12,
    });
  });

  it("decodes an iOS APNs badge-only silent dismiss from trigger.payload + aps.badge including 0", () => {
    const apnsDismiss = {
      date: 1700000000,
      request: {
        identifier: "apns-dismiss-1",
        content: { badge: 0, data: undefined },
        trigger: {
          type: "push",
          payload: {
            aps: { badge: 0 },
            v: 1,
            kind: "dismiss",
            eventId: "ev-d2",
            threadId: "thr-2",
            environmentId: "env-1",
          },
        },
      },
    };
    expect(silentDismissFromNotification(apnsDismiss)).toEqual({
      v: 1,
      kind: "dismiss",
      eventId: "ev-d2",
      threadId: "thr-2",
      environmentId: "env-1",
      badgeCount: 0,
    });
  });

  it("rejects malformed dismiss payloads and ignores invalid/negative/overflow badge counts", () => {
    expect(decodeSilentDismissPush({ v: 1, kind: "dismiss", eventId: "ev-1" })).toBeNull();
    expect(decodeSilentDismissPush({ v: 1, kind: "dismiss", threadId: "thr-1" })).toBeNull();
    expect(decodeSilentDismissPush({ v: 2, kind: "dismiss", eventId: "e", threadId: "t" })).toBeNull();
    expect(decodeSilentDismissPush({ v: 1, kind: "bot_reply", eventId: "e", threadId: "t" })).toBeNull();
    expect(
      decodeSilentDismissPush({
        v: 1,
        kind: "dismiss",
        eventId: "ev-bad-badge",
        threadId: "thr-1",
        badge: "-1",
      }),
    ).toEqual({
      v: 1,
      kind: "dismiss",
      eventId: "ev-bad-badge",
      threadId: "thr-1",
    });
    expect(
      decodeSilentDismissPush({
        v: 1,
        kind: "dismiss",
        eventId: "ev-huge-badge",
        threadId: "thr-1",
        badge: 9_999_999,
      }),
    ).toEqual({
      v: 1,
      kind: "dismiss",
      eventId: "ev-huge-badge",
      threadId: "thr-1",
    });
  });
});

describe("doorbellTapRoute", () => {
  it("opens the bot's thread when its environment is paired on this phone", () => {
    expect(
      doorbellTapRoute(
        { v: 1, kind: "bot_reply", eventId: "e", environmentId: "env 1", threadId: "t/1" },
        { isKnownEnvironment: known(["env 1"]) },
      ),
    ).toBe("/threads/env%201/t%2F1");
  });

  it("falls back to Bot Home when a bot reply cannot be resolved locally", () => {
    const options = { isKnownEnvironment: known(["env-1"]) };
    expect(doorbellTapRoute({ v: 1, kind: "bot_reply", eventId: "e" }, options)).toBe("/bot");
    expect(doorbellTapRoute({ v: 1, kind: "bot_reply", eventId: "e", threadId: "t" }, options)).toBe("/bot");
    expect(doorbellTapRoute({ v: 1, kind: "bot_reply", eventId: "e", environmentId: "env-1" }, options)).toBe("/bot");
    expect(
      doorbellTapRoute({ v: 1, kind: "bot_reply", eventId: "e", environmentId: "other", threadId: "t" }, options),
    ).toBe("/bot");
  });

  it("opens the GOAT Bot chat for a reply from the conversation it shows", () => {
    const options = {
      isKnownEnvironment: known(["env-1"]),
      botChat: { environmentId: "env-1", threadId: "bot-thread" },
    };
    expect(
      doorbellTapRoute(
        { v: 1, kind: "bot_reply", eventId: "e", environmentId: "env-1", threadId: "bot-thread", botId: "main" },
        options,
      ),
    ).toBe("/bot");
    // Another bot's conversation opens as that exact thread.
    expect(
      doorbellTapRoute(
        { v: 1, kind: "bot_reply", eventId: "e", environmentId: "env-1", threadId: "member-thread", botId: "helper" },
        options,
      ),
    ).toBe("/threads/env-1/member-thread");
  });

  it("opens the asking thread for a resolved needs_you, and Needs You when it cannot be resolved", () => {
    const options = { isKnownEnvironment: known(["env-1"]) };
    expect(doorbellTapRoute({ v: 1, kind: "needs_you", eventId: "e" }, options)).toBe("/decisions");
    expect(
      doorbellTapRoute({ v: 1, kind: "needs_you", eventId: "e", environmentId: "env-1", threadId: "t" }, options),
    ).toBe("/threads/env-1/t");
    expect(
      doorbellTapRoute({ v: 1, kind: "needs_you", eventId: "e", environmentId: "other", threadId: "t" }, options),
    ).toBe("/decisions");
  });

  it("opens the thread for turn_completed and turn_failed when the environment is paired", () => {
    const options = { isKnownEnvironment: known(["env-1"]) };
    expect(
      doorbellTapRoute({ v: 1, kind: "turn_completed", eventId: "e", environmentId: "env-1", threadId: "thr-1" }, options),
    ).toBe("/threads/env-1/thr-1");
    expect(
      doorbellTapRoute({ v: 1, kind: "turn_failed", eventId: "e", environmentId: "env-1", threadId: "thr-2" }, options),
    ).toBe("/threads/env-1/thr-2");
    expect(doorbellTapRoute({ v: 1, kind: "turn_completed", eventId: "e" }, options)).toBe("/bot");
  });
});
