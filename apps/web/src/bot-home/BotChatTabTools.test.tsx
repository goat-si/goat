// @vitest-environment jsdom
// The bot chat tab bar's tools over the demo host: the open limit, the closed chats list, a tab's menu and the export.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInputValue } from "./__tests__/botChatFixtures.tsx";
import type { BotProfile } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item } from "../host/fakeHost.ts";
import { readWholeChat } from "./botChatHistory.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
import { BotChatTabs } from "./BotChatTabs.tsx";
import { rememberBotChat, rememberedBotChat } from "./botChatTabs.ts";
import { setBotTabColor } from "./botChatTabColors.ts";

vi.mock("gt-react", async (original) => ({ ...await original<typeof import("gt-react")>(), useGT: () => (value: string) => value }));

const NOW = new Date("2026-12-24T12:00:00Z");
let root: Root, box: HTMLDivElement, client: HostClient, host: FakeHost;
const closed = (count: number) => Array.from({ length: count }, (_, i) => ({ threadId: "closed-" + i, closedAt: new Date(NOW.getTime() - i * 3_600_000).toISOString() }));

async function mount(chatTabs: NonNullable<BotProfile["chatTabs"]>, titles: Record<string, string | null> = {}) {
  const world = demoWorld();
  const session = world.threads["t-reviewer"]!;
  for (const { threadId } of chatTabs) {
    if (titles[threadId] !== null) world.threads[threadId] = { card: { ...session.card, id: threadId, title: titles[threadId] ?? threadId }, lines: [] };
  }
  const profile = { ...world.bots.find((b) => b.botId === "reviewer")!, chatTabs };
  world.bots[world.bots.findIndex((b) => b.botId === "reviewer")] = profile;
  host = new FakeHost(world);
  client = new HostClient(host, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  box = document.body.appendChild(document.createElement("div"));
  root = createRoot(box);
  const value = { client, now: () => NOW, desktop: false, build: null };
  await act(async () => { root.render(<HostProvider value={value}><BotChatTabs bot={profile} activeThreadId={profile.sessionThreadId} /></HostProvider>); });
  await waitFor(() => Object.keys(client.getSnapshot().state.cards).length > 0, "the host's cards");
  await act(async () => {});
  return profile;
}

beforeEach(() => { setUpDom(); setWebLocaleForTest("en"); rememberBotChat("reviewer", null); });
afterEach(async () => { await act(async () => root.unmount()); client.close(); host.close(); tearDown(); setWebLocaleForTest(null); setBotTabColor("chat-a", null); rememberBotChat("reviewer", null); });

const press = async (el: Element | null | undefined) => { if (!el) throw new Error("missing element"); await act(async () => { (el as HTMLElement).click(); }); };
const tab = (id: string) => box.querySelector<HTMLElement>('[data-bot-chat-tab="' + id + '"]')!;
const openMenu = async (id: string) => {
  await act(async () => { tab(id).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 20 })); });
  return waitFor(() => document.querySelector("[data-bot-tab-menu]"), "the tab menu");
};

describe("open limit and past chats", () => {
  it("sends nothing at 32 open chats, says why, and still allows switching open chats from the picker", async () => {
    await mount([...Array.from({ length: 32 }, (_, i) => ({ threadId: "open-" + i })), ...closed(2)], { "open-7": "Active design" });
    const send = vi.spyOn(client, "command");
    await press(box.querySelector("[data-bot-chat-new]"));
    expect(box.querySelector('[role="alert"]')?.textContent).toBe("32 chats are open. Close one to open another.");
    await press(box.querySelector("[data-bot-chat-reopen]"));
    expect(send).not.toHaveBeenCalled();

    // Open-limit note shows in the picker, and 1-click switch to an open chat works immediately.
    await press(box.querySelector("[data-bot-chat-closed]"));
    const picker = await waitFor(() => document.querySelector("[data-closed-chats]"), "the all chats picker");
    expect(picker.querySelector("[data-open-limit-note]")?.textContent).toBe("32 chats are open. Close one to open another.");
    await press(picker.querySelector('[data-open-chat="open-7"]'));
    expect(rememberedBotChat("reviewer")).toBe("open-7");
    expect(send).not.toHaveBeenCalled();
  });

  it("hides the picker for a solo session chat, shows it once any open or closed chat exists, and keeps Reopen", async () => {
    await mount([]);
    expect(box.querySelector("[data-bot-chat-closed]")).toBeNull();
    expect(box.querySelector("[data-bot-chat-reopen]")).toBeNull();
    await act(async () => root.unmount());
    client.close();
    host.close();

    await mount(closed(1), { "closed-0": "Older thread" });
    expect(box.querySelector("[data-bot-chat-closed]")).not.toBeNull();
    const send = vi.spyOn(client, "command");
    await press(box.querySelector("[data-bot-chat-reopen]"));
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ type: "bot_chat_tab", action: { op: "reopen" } }));
  });

  it("lists both open and closed chats with status badges, filters live, and switches or reopens in 1 click", async () => {
    await mount(
      [{ threadId: "open-1" }, ...closed(40)],
      { "open-1": "Release 2.4", "closed-31": "Quarterly budget" },
    );
    await press(box.querySelector("[data-bot-chat-closed]"));
    const search = await waitFor(() => document.querySelector<HTMLInputElement>("[data-closed-chats] input"), "the all chats picker");
    const openRows = () => [...document.querySelectorAll<HTMLElement>("[data-open-chat]")];
    const closedRows = () => [...document.querySelectorAll<HTMLElement>("[data-closed-chat]")];
    expect(openRows().map((row) => row.dataset.openChat)).toEqual(["t-reviewer", "open-1"]);
    expect(closedRows()).toHaveLength(40);
    expect(openRows()[0]?.querySelector('[data-chat-status="open"]')?.textContent).toBe("Open");
    expect(closedRows()[0]?.querySelector('[data-chat-status="closed"]')?.textContent).toBe("Closed");

    // 1-click switch on an open chat
    await press(openRows()[1]);
    expect(rememberedBotChat("reviewer")).toBe("open-1");
    await waitFor(() => !document.querySelector("[data-closed-chats]"), "the picker to close after open switch");

    // Reopen picker, search, clear, then filter for a specific older closed chat and reopen via Enter
    await press(box.querySelector("[data-bot-chat-closed]"));
    const search2 = await waitFor(() => document.querySelector<HTMLInputElement>("[data-closed-chats] input"), "the picker reopened");
    await act(async () => setInputValue(search2, "nomatch-xyz"));
    expect(document.querySelector("[data-closed-chats] [role=status]")?.textContent).toBe("No matching chat.");
    await press(document.querySelector('[data-closed-chats] button[aria-label="Clear search"]'));
    expect(search2.value).toBe("");
    expect(closedRows()).toHaveLength(40);

    await act(async () => setInputValue(search2, "budget"));
    expect(openRows()).toHaveLength(0);
    expect(closedRows().map((row) => row.dataset.closedChat)).toEqual(["closed-31"]);
    const send = vi.spyOn(client, "command");
    await act(async () => { search2.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ type: "bot_chat_tab", action: { op: "reopen", threadId: "closed-31" } }));
    await waitFor(() => !document.querySelector("[data-closed-chats]"), "the list to close");
  });

  it("allows opening a new chat when 40 closed chats exist or a 32nd open entry is stale/deleted", async () => {
    const staleOpen = [...Array.from({ length: 31 }, (_, i) => ({ threadId: "open-" + i })), { threadId: "deleted-open" }, ...closed(40)];
    await mount(staleOpen, { "deleted-open": null });
    const send = vi.spyOn(client, "command");
    await press(box.querySelector("[data-bot-chat-new]"));
    expect(box.querySelector('[role="alert"]')?.textContent ?? null).toBeNull();
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ type: "bot_chat_tab", action: { op: "open" } }));
  });
});

describe("a tab's menu", () => {
  it("gives a tab one of eight colours, names it, and takes it away", async () => {
    await mount([{ threadId: "chat-a" }], { "chat-a": "Release notes" });
    let menu = await openMenu("chat-a");
    expect(menu.querySelectorAll("[data-tab-color]")).toHaveLength(9);
    await press(menu.querySelector('[data-tab-color="green"]'));
    expect(tab("chat-a").querySelector('[data-color="green"]')).not.toBeNull();
    expect(tab("chat-a").getAttribute("aria-label")).toBe("Release notes, Green");
    await waitFor(() => !document.querySelector("[data-bot-tab-menu]"), "the menu to close");
    menu = await openMenu("chat-a");
    expect(menu.querySelector('[data-tab-color="green"]')?.getAttribute("aria-checked")).toBe("true");
    await press(menu.querySelector('[data-tab-color="none"]'));
    expect(tab("chat-a").querySelector("[data-color]")).toBeNull();
  });

  it("opens from the keyboard, and never offers to close the bot's first chat", async () => {
    const profile = await mount([{ threadId: "chat-a" }]);
    await act(async () => { tab(profile.sessionThreadId).dispatchEvent(new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true })); });
    const menu = await waitFor(() => document.querySelector("[data-bot-tab-menu]"), "the tab menu");
    expect(menu.querySelector("[data-tab-action=close]")).toBeNull();
    expect(menu.querySelector("[data-tab-action=rename]")).not.toBeNull();
  });

  it("exports what came in after the chat was opened", async () => {
    const profile = await mount([{ threadId: "chat-a" }]);
    const id = profile.sessionThreadId;
    const release = client.watchThread(id);
    await waitFor(() => client.getSnapshot().state.threads[id]?.caughtUp, "the open chat");
    const text = "Shipped while you were reading.";
    const live = { type: "item.completed", runId: "run-live", engineLocator: null, item: item(id, "run-live", "it-live", NOW.toISOString(), { type: "assistant_message", messageId: "m-live", text, streaming: false }) };
    const log = host as unknown as { world: { threads: Record<string, unknown> }; append(thread: unknown, event: unknown): void };
    await act(async () => { log.append(log.world.threads[id], live); });
    await waitFor(() => JSON.stringify(client.getSnapshot().state.threads[id]?.lines).includes(text), "the live line");
    const lines = await readWholeChat(client, id);
    release();
    expect(JSON.stringify(lines.at(-1))).toContain(text);
  });

  it("exports the tab's chat from its menu", async () => {
    const profile = await mount([{ threadId: "chat-a" }]);
    const menu = await openMenu(profile.sessionThreadId);
    await press(menu.querySelector("[data-tab-action=export]"));
    const dialog = await waitFor(() => document.querySelector("[data-chat-export]"), "the export dialog");
    await waitFor(() => dialog.querySelector("[data-export-download]:not(:disabled)"), "the finished file");
    const write = vi.fn(async (_: string) => {});
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText: write } }));
    await press(dialog.querySelector("[data-export-copy]"));
    vi.unstubAllGlobals();
    expect(write).toHaveBeenCalledOnce();
    expect(write.mock.calls[0]?.[0]).toMatch(/^# /);
  });
});
