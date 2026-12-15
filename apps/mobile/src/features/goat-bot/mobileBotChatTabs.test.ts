import { describe, expect, it } from "vite-plus/test";
import { mobileBotHasOneOpenChat, mobileBotOpenChats, mobileBotSelectedChat } from "./mobileBotChatTabs";

describe("mobile bot chats", () => {
  const bot = { sessionThreadId: "session", chatTabs: [
    { threadId: "session" }, { threadId: "open" }, { threadId: "closed", closedAt: "2026-12-08" },
  ] };
  it("keeps the session first and excludes closed chats", () => {
    expect(mobileBotOpenChats(bot)).toEqual(["session", "open"]);
  });
  it("falls back when a remembered chat is closed or unknown", () => {
    expect(mobileBotSelectedChat(bot, "open")).toBe("open");
    expect(mobileBotSelectedChat(bot, "closed")).toBe("session");
    expect(mobileBotSelectedChat(bot, "unknown")).toBe("session");
  });
  it("identifies a single session consistently for route warmups and conversation leases", () => {
    for (const profile of [
      bot,
      { sessionThreadId: "old" },
      { sessionThreadId: "session", chatTabs: [{ threadId: "session" }] },
      { sessionThreadId: "session", chatTabs: [{ threadId: "side", closedAt: "2026-12-08" }] },
      { sessionThreadId: "session", chatTabs: [{ threadId: "side" }] },
    ]) {
      expect(mobileBotHasOneOpenChat(profile)).toBe(mobileBotOpenChats(profile).length === 1);
    }
  });
});
