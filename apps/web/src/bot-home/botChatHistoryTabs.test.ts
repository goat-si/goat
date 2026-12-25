import { describe, expect, it } from "vitest";
import type { BotProfile, ThreadCard } from "@goat2/contracts-rs";
import { BOT_CHAT_TABS_HISTORY_MAX, BOT_CHAT_TABS_OPEN_MAX, canOpenBotChat, closedBotChatRows } from "./closedBotChats.ts";

const bot = (chatTabs: BotProfile["chatTabs"]) => ({ sessionThreadId: "main", name: "Reviewer", chatTabs });
const card = (title: string) => ({ title }) as ThreadCard;
const open = (count: number) => Array.from({ length: count }, (_, i) => ({ threadId: "open-" + i }));

describe("open chats and closed chats are two lists", () => {
  it("counts only open chats toward the limit, however many are closed", () => {
    const closed = Array.from({ length: 400 }, (_, i) => ({ threadId: "closed-" + i, closedAt: "2026-12-01T00:00:00Z" }));
    expect(BOT_CHAT_TABS_OPEN_MAX).toBe(32);
    expect(canOpenBotChat(bot([...open(31), ...closed]))).toBe(true);
    expect(canOpenBotChat(bot([...open(32), ...closed]))).toBe(false);
    expect(canOpenBotChat(bot(undefined))).toBe(true);
  });

  it("lists closed chats newest first with their titles, and unreadable times last", () => {
    const rows = closedBotChatRows(
      bot([
        { threadId: "old", closedAt: "2026-12-01T09:00:00Z" },
        { threadId: "still-open" },
        { threadId: "broken", closedAt: "not a time" },
        // The same instant order in another offset: compared as times, never as text.
        { threadId: "new", closedAt: "2026-12-03T01:00:00+09:00" },
        { threadId: "middle", closedAt: "2026-12-02T10:00:00Z" },
      ]),
      { old: card("Old plan"), new: card("Release notes"), middle: card("  ") },
    );
    expect(rows.map((r) => r.threadId)).toEqual(["new", "middle", "old", "broken"]);
    expect(rows.map((r) => r.title)).toEqual(["Release notes", "Reviewer", "Old plan", "Reviewer"]);
    expect(rows[3]?.closedAt).toBeNull();
  });

  it("keeps at most 512 closed chats and reads a remote bot's cards by their machine", () => {
    const many = Array.from({ length: 600 }, (_, i) => ({ threadId: "c" + i, closedAt: new Date(1_700_000_000_000 + i * 1000).toISOString() }));
    const rows = closedBotChatRows(bot(many), {});
    expect(BOT_CHAT_TABS_HISTORY_MAX).toBe(512);
    expect(rows).toHaveLength(512);
    expect(rows[0]?.threadId).toBe("c599");
  });
});
