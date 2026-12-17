// @vitest-environment jsdom
// Bot chat tabs in the bot view (#4246) over the demo FakeHost: open a chat (bot default model), switch, rename,
// close and reopen; the bot without tabs keeps its single session thread.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { rememberedBotChat, rememberBotChat } from "./botChatTabs.ts";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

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

  it("opens, switches, renames, closes and reopens a bot's chats", async () => {
    const { container, host } = await mountBotHome({ botId: "reviewer" });
    await waitFor(() => container.querySelector("[data-bot-chat-tabs]"), "the tab bar");
    expect(tabs(container).map((t) => t.dataset.botChatTab)).toEqual(["t-reviewer"]);
    expect(container.querySelector("[data-bot-chat-tab] [aria-label='Close chat']")).toBeNull();

    await click(container.querySelector("[data-bot-chat-new]"), "New chat");
    await waitFor(() => tabs(container).length === 2, "the new tab");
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
    await waitFor(() => tabs(container).length === 1, "the closed tab gone");
    expect(activeTab(container)).toBe("t-reviewer");
    expect(host.world.threads[tabId]).toBeDefined();

    await click(container.querySelector("[data-bot-chat-reopen]"), "Reopen");
    await waitFor(() => tabs(container).length === 2, "the reopened tab");
    expect(activeTab(container)).toBe(tabId);
    expect(container.querySelector("[data-bot-chat-reopen]")).toBeNull();
  });
});
