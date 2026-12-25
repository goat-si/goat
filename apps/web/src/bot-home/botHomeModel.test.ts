import { describe, expect, it } from "vitest";
import type { BotProfile, BotRoom, ThreadCard } from "@goat2/contracts-rs";
import type { BotRowData } from "../host/store.ts";
import { homeBotOrder, homeItems, moreBotChats, pinnedBotIds, roomItems, rosterRows, searchHome, shelfRows, unreadBotIds } from "./botHomeModel.ts";

const card = (id: string, extra: Partial<ThreadCard> = {}) => ({ id, title: id, updatedAt: "2026-12-20T00:00:00Z", ...extra }) as ThreadCard;
const row = (botId: string, extra: Partial<BotRowData> = {}): BotRowData => ({
  botId, threadId: "t-" + botId, name: botId, purpose: "", face: null, role: "member", state: "idle", line: "", updatedAt: null, card: card("t-" + botId), ...extra,
});
const main = row("main", { role: "main" });
const room = (boardId: string, ownerThreadId: string, botIds: string[], lastEventAt = "2026-12-22T00:00:00Z") => ({ boardId, ownerThreadId, botIds, lastEventAt }) as unknown as BotRoom;
const pin = (at: string, key?: string) => card("t", { pinnedAt: at, ...(key ? { pinOrderKey: key } : {}) });

describe("the shelf", () => {
  it("orders pins by the host's key, then those without one by when they were pinned", () => {
    const rows = [row("late", { card: pin("2026-12-02T00:00:00Z") }), row("b", { card: pin("2026-12-01T00:00:00Z", "b") }), row("early", { card: pin("2026-12-01T00:00:00Z") }), row("a", { card: pin("2026-12-09T00:00:00Z", "a") })];
    expect(pinnedBotIds(rows)).toEqual(["a", "b", "early", "late"]);
  });
  it("leads with the main bot, never counts it as a pin, and is empty for a home with one bot", () => {
    const pinnedMain = { ...main, card: pin("2026-12-01T00:00:00Z") };
    expect(shelfRows([row("x", { card: pin("2026-12-01T00:00:00Z") }), pinnedMain, row("y")]).map((r) => r.botId)).toEqual(["main", "x"]);
    expect(pinnedBotIds([pinnedMain])).toEqual([]);
    expect(shelfRows([main])).toEqual([]);
    expect(homeItems([main], []).map((item) => item.key)).toEqual(["bot:main"]);
  });
});

describe("the list", () => {
  const rows = [main, row("old", { updatedAt: "2026-12-01T00:00:00Z" }), row("new", { updatedAt: "2026-12-21T00:00:00Z" }), row("asks", { state: "needs-you", updatedAt: "2026-11-01T00:00:00Z" })];
  it("puts the newest first whatever each bot is doing, with shared conversations among them", () => {
    const rooms = roomItems([room("brd", "t-shared", ["new", "old"])], rows, { "t-shared": card("t-shared", { title: "Launch plan", unread: true }) });
    expect(homeItems(rows, rooms).map((item) => item.key)).toEqual(["room:brd", "bot:new", "bot:old", "bot:asks"]);
    expect(rooms[0]).toMatchObject({ kind: "room", title: "Launch plan", line: "new, old", unread: true });
    expect(homeBotOrder(rows)).toEqual(["main", "new", "old", "asks"]);
  });
  it("names a conversation in a bot's own chat after its bots, and leaves out one whose bots are unknown here", () => {
    const rooms = roomItems([room("own", "t-new", ["new", "old"]), room("gone", "t-x", ["new", "deleted"])], rows, { "t-new": card("t-new", { title: "new", unread: true }) });
    expect(rooms).toHaveLength(1);
    expect(rooms[0]).toMatchObject({ title: "new, old", unread: false });
  });
});

describe("rosterRows", () => {
  const at = (botId: string, updatedAt: string | null, extra: Partial<BotRowData> = {}) => row(botId, { updatedAt, ...extra });
  it("lists every bot not left out once: main first, then newest first, whatever each bot is doing", () => {
    const list = [
      at("z", "2026-12-16T09:00:00Z"), at("w", "2026-12-14T09:00:00Z", { state: "working" }), main,
      at("n", "2026-12-23T09:00:00Z", { state: "needs-you" }), at("p", "2026-12-24T14:00:00Z"), at("a", "2026-12-24T13:34:00Z"),
    ];
    expect(rosterRows(list, ["p"]).map((r) => r.botId)).toEqual(["main", "a", "n", "z", "w"]);
  });
  it("orders equal times by id and puts bots without a readable time last, in the list too, whatever order they arrive in", () => {
    // The same moment, written with and without milliseconds and with an offset.
    const list = [at("x", null), at("c", "2026-12-24T22:34:00+09:00"), at("bad", "soon"), at("a", "2026-12-24T13:34:00.000Z"), at("b", "2026-12-24T13:34:00Z")];
    for (const rows of [list, [...list].reverse()]) {
      expect(rosterRows(rows, []).map((r) => r.botId)).toEqual(["a", "b", "c", "bad", "x"]);
      expect(homeItems(rows, []).map((item) => item.key)).toEqual(["bot:a", "bot:b", "bot:c", "bot:bad", "bot:x"]);
    }
  });
});

describe("search and unread", () => {
  const helper = row("helper", { name: "Helper", line: "Sent the invoice" });
  const bots = { helper: { sessionThreadId: "t-helper", name: "Helper", chatTabs: [{ threadId: "t-tab" }, { threadId: "t-closed", closedAt: "2026-12-01T00:00:00Z" }] } as unknown as BotProfile };
  const chats = moreBotChats([helper], bots, { "t-tab": card("t-tab", { title: "Travel plans", unread: true }), "t-closed": card("t-closed", { unread: true }) });
  it("lists a bot's other open chats and marks the bot unread from any of them", () => {
    expect(chats.map((chat) => chat.threadId)).toEqual(["t-tab"]);
    expect([...unreadBotIds([helper, main], chats)]).toEqual(["helper"]);
  });
  it("finds bots by name and preview, other chats by title, and shared conversations by member", () => {
    const rows = [main, helper];
    const rooms = roomItems([room("brd", "t-s", ["main", "helper"])], rows, {});
    const keys = (query: string) => searchHome(query, rows, chats, rooms).map((item) => item.key).sort();
    expect(keys("INVOICE")).toEqual(["bot:helper"]);
    expect(keys("travel")).toEqual(["chat:t-tab"]);
    expect(keys("help")).toEqual(["bot:helper", "room:brd"]);
    expect(keys("main")).toEqual(["bot:main", "room:brd"]);
    expect(keys("  ")).toEqual([]);
    expect(keys("zzz")).toEqual([]);
  });
});
