// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInputValue, activeTab, tabs } from "./__tests__/botChatFixtures.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { FakeHost } from "../host/fakeHost.ts";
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

describe("bot chat tab bar", () => {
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
    await act(async () => setInputValue(input, "Release review"));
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

  it("focuses the new local composer after + (#6594)", async () => {
    const { container } = await mountBotHome({ botId: "standup" });
    const add = await waitFor(() => container.querySelector<HTMLButtonElement>("[data-bot-chat-new]"), "New chat");
    await act(async () => add.focus());
    await click(add, "New chat");
    await waitFor(() => activeTab(container) === tabs(container)[1]?.dataset.botChatTab, "the new tab active");
    await waitFor(() => document.activeElement?.matches("[data-goat2-composer-editor]"), "the composer focused");
  });

  it.each(["+", "Ctrl+T", "Ctrl+T then move focus"])("waits for the Hub chat after %s (#7738)", async (action) => {
    let deliverCard: (() => void) | undefined;
    const { onFrame } = FakeHost.prototype;
    vi.spyOn(FakeHost.prototype, "onFrame").mockImplementation(function (this: FakeHost, receive) {
      return onFrame.call(this, (frame) => {
        if (action === "+" && frame.type === "card_changed" && frame.card.id.startsWith("t-standup-")) deliverCard = () => receive(frame);
        else receive(frame);
      });
    });
    const hub = { nodeId: "home", name: "Hub" };
    rememberBotChat("standup", "local-chat");
    const { container, client, host } = await mountBotHome({ botId: "standup" }, undefined, hub);
    const add = await waitFor(() => container.querySelector<HTMLButtonElement>("[data-bot-chat-new]"), "New chat");
    const editor = () => container.querySelector<HTMLElement>("[data-goat2-composer-editor]");
    const old = await waitFor(editor, "session editor");
    const reader = poolMainReaderFor(client);
    const held = vi.spyOn(reader, "refresh").mockImplementation(() => {});
    if (action === "+") {
      await act(async () => add.focus());
      await click(add, "New chat");
    } else {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
      expect(document.activeElement).toBe(document.body);
      await act(async () => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "t", code: "KeyT", ctrlKey: true, bubbles: true, cancelable: true })); });
    }
    await waitFor(() => held.mock.calls.length && !add.disabled, "the answered New chat");
    await act(async () => { await new Promise(requestAnimationFrame); });
    expect(tabs(container)).toHaveLength(0);
    expect(document.activeElement).not.toBe(old);
    if (action === "Ctrl+T then move focus") await act(async () => add.focus());
    held.mockRestore();
    await act(async () => reader.refresh());
    await waitFor(() => activeTab(container) === tabs(container)[1]?.dataset.botChatTab, "the new Hub tab active");
    expect(host.world.threads[activeTab(container)!]?.card.machine).toEqual(hub);
    expect(rememberedBotChat("standup")).toBe("local-chat");
    if (action === "+") {
      expect(editor()).toBeNull();
      await act(async () => deliverCard!());
    }
    const next = await waitFor(() => editor() !== old && editor(), "the new Hub composer");
    await act(async () => { await new Promise(requestAnimationFrame); });
    expect(document.activeElement).toBe(action === "Ctrl+T then move focus" ? add : next);
  });
});
