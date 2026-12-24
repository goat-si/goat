// @vitest-environment jsdom
// #6310: bot chat tab shortcuts over the whole App and the demo FakeHost. Alt+R renames the chat tab on screen (also for
// a bot on the Hub, whose cards are keyed by machine), Ctrl+W (Cmd+W on macOS) closes the active chat tab before the
// right panel, and botTab.new / next / previous / rename / reopen act on the active tab without clicking it first.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { removeLocalKeybindingRule, upsertLocalKeybindingRule } from "../keybindingsStore.ts";
import { rememberBotChat } from "./botChatTabs.ts";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

beforeEach(() => {
  setUpDom();
  setWebLocaleForTest("en");
  rememberBotChat("reviewer", null);
  rememberBotChat("reviewer@home", null);
  rememberBotChat("standup", null);
});
afterEach(() => {
  tearDown();
  setWebLocaleForTest(null);
});

const tabs = (root: HTMLElement) => [...root.querySelectorAll<HTMLElement>("[data-bot-chat-tab]")];
const tabIds = (root: HTMLElement) => tabs(root).map((tab) => tab.dataset.botChatTab);
const activeTab = (root: HTMLElement) => root.querySelector<HTMLElement>("[data-bot-chat-tab][aria-selected=true]")?.dataset.botChatTab ?? null;
const composer = (root: HTMLElement) => waitFor(() => root.querySelector<HTMLElement>('[data-bot-chat-column] [contenteditable="true"]'), "the bot composer");

function usePlatform(platform: string) {
  vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
}

async function press(target: Element, init: KeyboardEventInit): Promise<KeyboardEvent> {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  await act(async () => { target.dispatchEvent(event); });
  return event;
}

async function setInput(input: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function openSecondTab(root: HTMLElement): Promise<string> {
  await waitFor(() => root.querySelector("[data-bot-chat-tabs]"), "the tab bar");
  await click(root.querySelector("[data-bot-chat-new]"), "New chat");
  await waitFor(() => tabs(root).length === 2, "the second tab");
  const id = tabs(root)[1]!.dataset.botChatTab!;
  await waitFor(() => activeTab(root) === id, "the second tab active");
  return id;
}

// The whole App mounts per test: allow it more than the default 5 s. Standup is idle, so its session shows a composer
// (Reviewer's session waits on the person).
describe("bot chat tab shortcuts (#6310)", { timeout: 30_000 }, () => {
  it("Alt+R in the composer of a Hub bot's chat tab opens the rename dialog for that tab and renames it", async () => {
    usePlatform("Win32");
    const hub = { nodeId: "home", name: "Hub" };
    const { container, host } = await mountBotHome({ botId: "reviewer" }, undefined, hub);
    const id = await openSecondTab(container);
    const event = await press(await composer(container), { key: "r", code: "KeyR", altKey: true });
    expect(event.defaultPrevented).toBe(true);
    const input = await waitFor(() => document.querySelector<HTMLInputElement>("[data-rename-thread-input]"), "the rename dialog");
    await setInput(input, "Release review");
    await click(document.querySelector("[data-rename-thread-submit]"), "Save");
    await waitFor(() => host.world.threads[id]?.card.title === "Release review", "the rename on the Hub");
    await waitFor(() => tabs(container)[1]?.textContent?.includes("Release review"), "the renamed tab");
    expect(host.world.threads["t-reviewer"]?.card.title).not.toBe("Release review");
  });

  it("Alt+R renames the active chat tab of a local bot, never the session thread", async () => {
    usePlatform("MacIntel");
    const { container, host } = await mountBotHome({ botId: "reviewer" });
    const id = await openSecondTab(container);
    await press(await composer(container), { key: "®", code: "KeyR", altKey: true });
    const input = await waitFor(() => document.querySelector<HTMLInputElement>("[data-rename-thread-input]"), "the rename dialog");
    await setInput(input, "Topic two");
    await click(document.querySelector("[data-rename-thread-submit]"), "Save");
    await waitFor(() => host.world.threads[id]?.card.title === "Topic two", "the tab renamed");
    expect(host.world.threads["t-reviewer"]?.card.title).not.toBe("Topic two");
  });

  it("Ctrl+W on Windows closes the active bot chat tab and keeps the right panel open; on the first tab it closes the panel", async () => {
    usePlatform("Win32");
    const { container, store, host } = await mountBotHome({ botId: "standup", panelOpen: true });
    const id = await openSecondTab(container);
    const event = await press(await composer(container), { key: "w", code: "KeyW", ctrlKey: true });
    expect(event.defaultPrevented).toBe(true);
    await waitFor(() => tabs(container).length === 0, "the tab closed and the strip gone");
    expect(store.get().panelOpen).toBe(true);
    expect(host.world.bots.find((b) => b.botId === "standup")?.chatTabs?.find((t) => t.threadId === id)?.closedAt).toBeTruthy();
    // The first chat never closes: Ctrl+W there keeps closing the right panel, as before.
    await press(await composer(container), { key: "w", code: "KeyW", ctrlKey: true });
    await waitFor(() => store.get().panelOpen === false, "the right panel closed");
    expect(host.world.bots.find((b) => b.botId === "standup")?.sessionThreadId).toBe("t-standup");
  });

  it("F2 brings the only chat's tab back for its name, and a name of its own keeps the strip", async () => {
    usePlatform("Win32");
    const { container, host } = await mountBotHome({ botId: "standup" });
    await waitFor(() => container.querySelector("[data-bot-chat-tabs][data-solo]"), "the chat without a strip");
    await press(await composer(container), { key: "F2", code: "F2" });
    const field = () => container.querySelector<HTMLInputElement>('[data-bot-chat-tab="t-standup"] input');
    const input = await waitFor(field, "the rename field");
    await act(async () => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    await waitFor(() => tabs(container).length === 0, "the strip gone after Escape");
    await press(await composer(container), { key: "F2", code: "F2" });
    await setInput(await waitFor(field, "the rename field again"), "Morning notes");
    await act(async () => { field()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    await waitFor(() => host.world.threads["t-standup"]?.card.title === "Morning notes", "the rename on the host");
    await waitFor(() => tabs(container)[0]?.textContent === "Morning notes", "the strip with the chat's own name");
  });

  it("Rename chat in the inspector's settings edits the only chat's name without a keyboard", async () => {
    usePlatform("Win32");
    const { container } = await mountBotHome({ botId: "standup", panelOpen: true });
    await waitFor(() => container.querySelector("[data-bot-chat-tabs][data-solo]"), "the chat without a strip");
    await click(await waitFor(() => container.querySelector('[data-inspector-tab="settings"]'), "the Settings tab"), "Settings");
    await click(await waitFor(() => container.querySelector('[data-settings-row="rename-chat"]'), "Rename chat"), "Rename chat");
    await waitFor(() => container.querySelector('[data-bot-chat-tab="t-standup"] input'), "the rename field");
  });

  it("Cmd+W on macOS closes the active bot chat tab; macOS Ctrl+W stays text editing", async () => {
    usePlatform("MacIntel");
    const { container, store } = await mountBotHome({ botId: "standup", panelOpen: true });
    await openSecondTab(container);
    const ctrl = await press(await composer(container), { key: "w", code: "KeyW", ctrlKey: true });
    expect(ctrl.defaultPrevented).toBe(false);
    expect(tabs(container)).toHaveLength(2);
    await press(await composer(container), { key: "w", code: "KeyW", metaKey: true });
    await waitFor(() => tabs(container).length === 0, "the tab closed and the strip gone");
    expect(store.get().panelOpen).toBe(true);
  });

  it("Ctrl+T opens a chat tab, Ctrl+Tab / Ctrl+Shift+Tab and Ctrl+Shift+] / [ switch tabs, Ctrl+Shift+T reopens", async () => {
    usePlatform("Win32");
    const { container, store } = await mountBotHome({ botId: "standup", panelOpen: true });
    await waitFor(() => container.querySelector("[data-bot-chat-tabs]"), "the tab bar");
    await press(await composer(container), { key: "t", code: "KeyT", ctrlKey: true });
    await waitFor(() => tabs(container).length === 2, "a tab from Ctrl+T");
    const second = tabIds(container)[1]!;
    await waitFor(() => activeTab(container) === second, "the new tab active");
    expect(store.get().mode).toBe("bots");

    await press(await composer(container), { key: "Tab", code: "Tab", ctrlKey: true });
    await waitFor(() => activeTab(container) === "t-standup", "Ctrl+Tab wraps to the first tab");
    await press(await composer(container), { key: "Tab", code: "Tab", ctrlKey: true, shiftKey: true });
    await waitFor(() => activeTab(container) === second, "Ctrl+Shift+Tab back to the last tab");
    await press(await composer(container), { key: "{", code: "BracketLeft", ctrlKey: true, shiftKey: true });
    await waitFor(() => activeTab(container) === "t-standup", "Ctrl+Shift+[ to the previous tab");
    await press(await composer(container), { key: "}", code: "BracketRight", ctrlKey: true, shiftKey: true });
    await waitFor(() => activeTab(container) === second, "Ctrl+Shift+] to the next tab");

    await press(await composer(container), { key: "w", code: "KeyW", ctrlKey: true });
    await waitFor(() => tabs(container).length === 0, "the tab closed and the strip gone");
    await press(await composer(container), { key: "T", code: "KeyT", ctrlKey: true, shiftKey: true });
    await waitFor(() => tabs(container).length === 2, "the closed tab reopened");
    expect(activeTab(container)).toBe(second);
  });

  it("F2 in the composer renames the active tab in place without clicking it first", async () => {
    usePlatform("Win32");
    const { container, host } = await mountBotHome({ botId: "standup" });
    const id = await openSecondTab(container);
    await press(await composer(container), { key: "F2", code: "F2" });
    const input = await waitFor(() => container.querySelector<HTMLInputElement>(`[data-bot-chat-tab="${id}"] input`), "the inline rename field");
    await setInput(input, "Inline name");
    await act(async () => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); });
    await waitFor(() => host.world.threads[id]?.card.title === "Inline name", "the inline rename on the host");
  });

  it("moves keyboard focus with Ctrl+Tab from a focused tab, so F2 there renames the tab now showing", async () => {
    usePlatform("Win32");
    const { container } = await mountBotHome({ botId: "standup" });
    const id = await openSecondTab(container);
    const second = container.querySelector<HTMLElement>(`[data-bot-chat-tab="${id}"]`)!;
    await act(async () => { second.focus(); });
    await press(second, { key: "Tab", code: "Tab", ctrlKey: true });
    await waitFor(() => activeTab(container) === "t-standup", "Ctrl+Tab to the first tab");
    expect((document.activeElement as HTMLElement | null)?.dataset.botChatTab).toBe("t-standup");
    await press(document.activeElement!, { key: "F2", code: "F2" });
    await waitFor(() => container.querySelector('[data-bot-chat-tab="t-standup"] input'), "the first tab's rename field");
    expect(container.querySelector(`[data-bot-chat-tab="${id}"] input`)).toBeNull();
  });

  it("never closes the right panel from the first tab on a person's own botTab.close chord", async () => {
    usePlatform("Win32");
    const rule = { command: "botTab.close" as const, key: "mod+shift+w", when: "botChatFocus" };
    expect(upsertLocalKeybindingRule(rule).ok).toBe(true);
    try {
      const { container, store } = await mountBotHome({ botId: "standup", panelOpen: true });
      await waitFor(() => container.querySelector("[data-bot-chat-tabs]"), "the tab bar");
      const event = await press(await composer(container), { key: "W", code: "KeyW", ctrlKey: true, shiftKey: true });
      expect(event.defaultPrevented).toBe(false);
      expect(store.get().panelOpen).toBe(true);
    } finally {
      removeLocalKeybindingRule(rule);
    }
  });
});
