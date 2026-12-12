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
import { buildMobilePresencePayload } from "./mobilePresence";

afterEach(() => resetBotChatOnScreenForTests());

describe("the GOAT Bot conversation in front", () => {
  it("is marked while shown and cleared when it is left", () => {
    const release = markBotChatOnScreen("env-1", "bot-thread");
    expect(botChatOnScreen()).toBe("/threads/env-1/bot-thread");
    release();
    expect(botChatOnScreen()).toBeNull();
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
