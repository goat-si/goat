import type { Notification } from "expo-notifications";
import { EnvironmentId } from "@goat2/contracts";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("@goat2/client-runtime/state/runtime", () => ({ createEnvironmentCommand: () => ({}) }));

import {
  botChatOnScreen,
  markBotChatOnScreen,
  resetBotChatOnScreenForTests,
  subscribeBotChatOnScreen,
  threadOnScreenWith,
} from "./botChatOnScreen";
import { foregroundNotificationBehavior } from "./foregroundNotificationBehavior";
import { buildMobilePresencePayload } from "./mobilePresence";

// A computer's socket alert as the phone schedules it (phoneAlerts.ts phoneAlertNotification).
const alertFor = (kind: string, threadId: string, environmentId = "env-1") =>
  ({
    request: {
      identifier: "n",
      content: { data: { v: 1, kind, eventId: "e-" + threadId, environmentId, threadId, local: true, botId: "main" } },
    },
  }) as unknown as Notification;

const behaviorWhileReadingBot = (notification: Notification) =>
  foregroundNotificationBehavior(notification, threadOnScreenWith(null), true, false);

afterEach(() => resetBotChatOnScreenForTests());

describe("alerts while a GOAT Bot conversation is in front", () => {
  it("stays quiet for the bot conversation being read: reply, finished turn, failure and ask", () => {
    markBotChatOnScreen("env-1", "bot-thread");
    for (const kind of ["bot_reply", "turn_completed", "turn_failed", "needs_you"]) {
      expect(behaviorWhileReadingBot(alertFor(kind, "bot-thread"))).toMatchObject({
        shouldShowBanner: false,
        shouldPlaySound: false,
      });
    }
  });

  it("still shows another bot's conversation, the same thread on another computer, and everything once it is left", () => {
    const release = markBotChatOnScreen("env-1", "bot-thread");
    expect(behaviorWhileReadingBot(alertFor("bot_reply", "other-bot-thread"))).toMatchObject({ shouldShowBanner: true });
    expect(behaviorWhileReadingBot(alertFor("bot_reply", "bot-thread", "env-2"))).toMatchObject({ shouldShowBanner: true });
    release();
    expect(botChatOnScreen()).toBeNull();
    expect(behaviorWhileReadingBot(alertFor("bot_reply", "bot-thread"))).toMatchObject({ shouldShowBanner: true });
  });

  it("prefers a coding thread route, and a stale release never clears a newer bot conversation", () => {
    const first = markBotChatOnScreen("env-1", "bot-a");
    markBotChatOnScreen("env-1", "bot-b");
    first();
    expect(botChatOnScreen()).toBe("/threads/env-1/bot-b");
    expect(threadOnScreenWith("/threads/env-1/coding")).toBe("/threads/env-1/coding");
    expect(threadOnScreenWith(null)).toBe("/threads/env-1/bot-b");
  });

  it("tells listeners when the conversation in front changes, once per change", () => {
    const heard = vi.fn();
    const stop = subscribeBotChatOnScreen(heard);
    const release = markBotChatOnScreen("env-1", "bot-thread");
    markBotChatOnScreen("env-1", "bot-thread");
    release();
    stop();
    markBotChatOnScreen("env-1", "bot-thread");
    expect(heard).toHaveBeenCalledTimes(2);
  });

  it("reports the bot conversation to its own computer as the thread the person is viewing", () => {
    markBotChatOnScreen("env-1", "bot-thread");
    const presence = (environmentId: string, appActive = true) =>
      buildMobilePresencePayload({
        environmentId: EnvironmentId.make(environmentId),
        appActive,
        threadOnScreen: threadOnScreenWith(null),
        onInboxScreen: false,
      }).activeThreadIds;
    expect(presence("env-1")).toEqual(["bot-thread"]);
    expect(presence("env-2")).toEqual([]);
    expect(presence("env-1", false)).toEqual([]);
  });
});
