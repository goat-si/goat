// @vitest-environment jsdom
// Bot chat tabs in the bot view (#4246) over the demo FakeHost: open a chat (bot default model), switch, rename,
// close and reopen; the bot without tabs keeps its single session thread.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { poolMainReaderFor } from "./poolMainBot.ts";
import { rememberedBotChat, rememberBotChat } from "./botChatTabs.ts";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

// The first test loads the whole workspace; on a busy machine that alone takes longer than the default 5 s.
vi.setConfig({ testTimeout: 30_000 });

beforeEach(() => {
  setUpDom();
  setWebLocaleForTest("en");
  rememberBotChat("reviewer", null);
});
afterEach(() => {
  tearDown();
  setWebLocaleForTest(null);
});

const tabs = (root: HTMLElement) => [...root.querySelectorAll<HTMLElement>("[data-bot-chat-tab]")];
const activeTab = (root: HTMLElement) => root.querySelector<HTMLElement>("[data-bot-chat-tab][aria-selected=true]")?.dataset.botChatTab ?? null;

describe("bot chat tab bar", () => {
  it("shows the Hub bot in Workspace and keeps the local chat selection separate", async () => {
    rememberBotChat("reviewer", "local-chat");
    const hub = { nodeId: "home", name: "Hub" };
    const { container, host } = await mountBotHome({ botId: "reviewer" }, undefined, hub);
    await waitFor(() => container.querySelector("[data-bot-chat-tabs]"), "the Hub tab bar");
    await click(container.querySelector("[data-bot-chat-new]"), "New chat on Hub");
    await waitFor(() => tabs(container).length === 2, "the second Hub tab");
    const id = tabs(container)[1]!.dataset.botChatTab!;
    expect(activeTab(container)).toBe(id);
    expect(host.world.threads[id]?.card.machine).toEqual(hub);
    expect(rememberedBotChat("reviewer")).toBe("local-chat");
  });

  it("pins a cold Hub tab and keeps the session composer out until its card arrives", async () => {
    const hub = { nodeId: "remote", name: "Hub" };
    const { container, host, client } = await mountBotHome({ botId: "reviewer" }, undefined, hub);
    await waitFor(() => container.querySelector("[data-bot-chat-tabs][data-solo]"), "the Hub session");
    const id = "cold-tab";
    const index = host.world.bots.findIndex((b) => b.botId === "reviewer");
    host.world.bots[index] = { ...host.world.bots[index]!, chatTabs: [{ threadId: id }] };
    host.world.threads[id] = { card: { ...host.world.threads["t-reviewer"]!.card, id }, lines: [] };
    const send = vi.spyOn(host, "send");
    await act(async () => poolMainReaderFor(client).refresh());
    await waitFor(() => tabs(container).length === 2, "the Hub roster with a cold tab");
    await click(tabs(container)[1]!, "the cold tab");
    expect(send).toHaveBeenCalledWith(expect.objectContaining({
      type: "subscribe_thread", threadId: id, machine: expect.objectContaining({ nodeId: hub.nodeId }),
    }));
    expect(container.querySelector("[data-goat2-composer]")).toBeNull();
    expect(activeTab(container)).toBe(id);
    await act(async () => {
      await client.command({ type: "rename_thread", threadId: id, machine: hub, title: "Recovered" });
    });
    await waitFor(() => tabs(container)[1]?.textContent?.includes("Recovered"), "the replayed card");
    await waitFor(() => container.querySelector("[data-goat2-composer]"), "the recovered tab composer");
    expect(activeTab(container)).toBe(id);
  });

  it("opens, switches, renames, closes and reopens a bot's chats", async () => {
    const { container, host } = await mountBotHome({ botId: "reviewer" });
    await waitFor(() => container.querySelector("[data-bot-chat-tabs]"), "the tab bar");
    // The top bar names the bot already, so its only chat draws no tab.
    expect(tabs(container)).toEqual([]);

    await click(container.querySelector("[data-bot-chat-new]"), "New chat");
    await waitFor(() => tabs(container).length === 2, "the new tab");
    expect(tabs(container)[0]!.dataset.botChatTab).toBe("t-reviewer");
    expect(tabs(container)[0]!.querySelector("[aria-label='Close chat']")).toBeNull();
    const reviewer = () => host.world.bots.find((b) => b.botId === "reviewer")!;
    const tabId = reviewer().chatTabs![0]!.threadId;
    expect(activeTab(container)).toBe(tabId);
    const tabCard = host.world.threads[tabId]!.card;
    expect(tabCard.kind).toBe("bot");
    expect(tabCard.botId).toBe("reviewer");
    expect(tabCard.engine.modelSelection).toEqual(reviewer().defaultModelSelection);

    await click(tabs(container)[0]!, "the first tab");
    expect(activeTab(container)).toBe("t-reviewer");

    const second = tabs(container)[1]!;
    await act(async () => { second.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); });
    const input = await waitFor(() => container.querySelector<HTMLInputElement>("[data-bot-chat-tab] input"), "the rename field");
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(input, "Release review");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    await waitFor(() => host.world.threads[tabId]!.card.title === "Release review", "the rename on the host");
    await waitFor(() => tabs(container)[1]?.textContent?.includes("Release review"), "the renamed tab");

    await click(tabs(container)[1]!, "the second tab");
    await click(tabs(container)[1]!.querySelector("[aria-label='Close chat']"), "Close chat");
    await waitFor(() => tabs(container).length === 0, "the strip gone with the closed tab");
    expect(rememberedBotChat("reviewer")).toBe("t-reviewer");
    expect(host.world.threads[tabId]).toBeDefined();

    await click(container.querySelector("[data-bot-chat-reopen]"), "Reopen");
    await waitFor(() => tabs(container).length === 2, "the reopened tab");
    expect(activeTab(container)).toBe(tabId);
    expect(container.querySelector("[data-bot-chat-reopen]")).toBeNull();
  });

  it("focuses the composer when opening a new tab with the + button (#6594)", async () => {
    const { container } = await mountBotHome({ botId: "standup" });
    await waitFor(() => container.querySelector("[data-bot-chat-tabs]"), "the tab bar");
    const addButton = container.querySelector<HTMLButtonElement>("[data-bot-chat-new]")!;
    // Clicking the + button moves focus onto the button before it disables while busy.
    await act(async () => { addButton.focus(); });
    expect(document.activeElement).toBe(addButton);

    await click(addButton, "New chat");
    await waitFor(() => tabs(container).length === 2, "the new tab");
    const secondId = tabs(container)[1]!.dataset.botChatTab!;
    await waitFor(() => activeTab(container) === secondId, "the new tab active");
    const editor = await waitFor(
      () => container.querySelector<HTMLElement>('[data-bot-chat-column] [data-testid="composer-editor"], [data-bot-chat-column] [data-goat2-composer-editor="true"]'),
      "the new tab composer",
    );
    await waitFor(() => document.activeElement === editor, "the composer focused after + click");
    expect(document.activeElement).toBe(editor);
  });

  it("leaves the keyboard alone while the Hub's new chat is not on screen yet", async () => {
    const hub = { nodeId: "home", name: "Hub" };
    const { container, client } = await mountBotHome({ botId: "standup" }, undefined, hub);
    const add = await waitFor(() => container.querySelector<HTMLButtonElement>("[data-bot-chat-tabs][data-solo] [data-bot-chat-new]"), "the lone Hub chat");
    const reader = poolMainReaderFor(client);
    const refresh = reader.refresh.bind(reader);
    const held = vi.spyOn(reader, "refresh").mockImplementation(() => undefined as never);
    await click(add, "New chat on Hub");
    // The Hub answered, and the frame that would move the focus is over.
    await waitFor(() => !add.disabled, "the answered New chat");
    await act(async () => { await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))); });
    // Still the old chat: words typed now would go to it.
    expect(tabs(container)).toHaveLength(0);
    expect((document.activeElement as HTMLElement | null)?.dataset.testid).not.toBe("composer-editor");
    held.mockRestore();
    await act(async () => void refresh());
    await waitFor(() => tabs(container).length === 2, "the new Hub chat");
  });
});
