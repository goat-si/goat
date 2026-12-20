// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
  activeBotChat,
  adjacentBotChat,
  botChatTabRows,
  chatAfterClose,
  hasClosedBotChat,
  openBotChats,
  rememberBotChat,
  rememberedBotChat,
} from "./botChatTabs.ts";

const legacy = { sessionThreadId: "t-s", name: "Writer" };
const bot = {
  ...legacy,
  chatTabs: [{ threadId: "t-1" }, { threadId: "t-2", closedAt: "2026-12-08T00:00:00Z" }, { threadId: "t-3" }],
};

afterEach(() => rememberBotChat("writer", null));

describe("bot chat tabs (#4246)", () => {
  it("keeps a bot without chatTabs on its one session thread", () => {
    expect(openBotChats(legacy)).toEqual(["t-s"]);
    expect(activeBotChat(legacy, "t-1")).toBe("t-s");
    expect(hasClosedBotChat(legacy)).toBe(false);
  });

  it("lists the session thread first, then the open tabs in order", () => {
    expect(openBotChats(bot)).toEqual(["t-s", "t-1", "t-3"]);
    expect(hasClosedBotChat(bot)).toBe(true);
    const rows = botChatTabRows(bot, { "t-1": { title: "Release" } as never, "t-3": { title: " ", status: "running" } as never });
    expect(rows.map((r) => [r.threadId, r.title, r.primary, r.running])).toEqual([
      ["t-s", "Writer", true, false],
      ["t-1", "Release", false, false],
      ["t-3", "Writer", false, true],
    ]);
  });

  it("shows the remembered chat only while it is open", () => {
    expect(activeBotChat(bot, "t-3")).toBe("t-3");
    expect(activeBotChat(bot, "t-2")).toBe("t-s");
    expect(activeBotChat(bot, null)).toBe("t-s");
  });

  it("moves between tabs with wrap and lands left of a closed active tab", () => {
    expect(adjacentBotChat(bot, "t-3", 1)).toBe("t-s");
    expect(adjacentBotChat(bot, "t-s", -1)).toBe("t-3");
    expect(chatAfterClose(bot, "t-3", "t-3")).toBe("t-1");
    expect(chatAfterClose(bot, "t-1", "t-3")).toBe("t-3");
  });

  it("remembers the active chat per bot across reads", () => {
    rememberBotChat("writer", "t-1");
    expect(rememberedBotChat("writer")).toBe("t-1");
    expect(JSON.parse(window.localStorage.getItem("goat2.botActiveChat.v1") ?? "{}")).toEqual({ writer: "t-1" });
    rememberBotChat("writer", null);
    expect(rememberedBotChat("writer")).toBeNull();
  });

  it("handles more than 32 open and closed chat tabs without truncation", () => {
    const many = {
      ...legacy,
      chatTabs: [
        ...Array.from({ length: 40 }, (_, i) => ({ threadId: `t-open-${i}` })),
        ...Array.from({ length: 40 }, (_, i) => ({ threadId: `t-closed-${i}`, closedAt: `2026-12-20T00:${String(i).padStart(2, "0")}:00Z` })),
      ],
    };
    const open = openBotChats(many);
    expect(open).toHaveLength(41);
    expect(open[0]).toBe("t-s");
    expect(open[40]).toBe("t-open-39");
    expect(hasClosedBotChat(many)).toBe(true);
    expect(botChatTabRows(many, {})).toHaveLength(41);
    expect(adjacentBotChat(many, "t-open-39", 1)).toBe("t-s");
    expect(adjacentBotChat(many, "t-s", -1)).toBe("t-open-39");
    expect(chatAfterClose(many, "t-open-39", "t-open-39")).toBe("t-open-38");
  });
});
