import { describe, expect, it } from "vite-plus/test";
import { mobileBotOpenChats, mobileBotSelectedChat } from "./mobileBotChatTabs";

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
});
