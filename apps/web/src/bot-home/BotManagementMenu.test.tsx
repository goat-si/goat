// @vitest-environment jsdom
import { act } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { dismissContextMenu } from "../contextMenuFallback.ts";
import { mountBotHome, click, flush, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

const q = (root: ParentNode, selector: string) => root.querySelector<HTMLElement>(selector);

afterEach(() => {
  dismissContextMenu(false);
  tearDown();
});

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

async function openMenu(button: HTMLElement, label: string) {
  await click(button, label);
  const menu = await waitFor(() => q(document.body, '[role="menu"]'), "the bot management menu");
  await flush(25);
  return menu;
}

async function choose(menu: HTMLElement, label: string) {
  const item = [...menu.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim().startsWith(label));
  await click(item ?? null, label);
}

describe("bot management menu", () => {
  it("opens from More and row contextmenu without changing pin state", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container, store } = await mountBotHome();
    const more = q(container, '[data-bot-more="reviewer"]')!;
    const menu = await openMenu(more, "More actions for Reviewer");
    expect(menu.getAttribute("role")).toBe("menu");
    expect(menu.textContent).toContain("Pin");
    expect(menu.textContent).toContain("Open bot settings");
    expect(menu.textContent).toContain("Archive bot");
    expect(menu.textContent).toContain("Delete permanently…");
    dismissContextMenu(false);

    const row = q(container, '[data-bot-row="reviewer"]')!;
    act(() => row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 10, clientY: 10 })));
    await waitFor(() => q(document.body, '[role="menu"]'), "the context menu");
    expect(store.get().pinned).toEqual([]);
  }, 30_000);

  it("opens the same menu from a pinned tile contextmenu without unpinning", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container, client } = await mountBotHome();
    await act(async () => { await client.command({ type: "pin_thread", threadId: "t-reviewer" }); });
    await waitFor(() => q(container, '[data-tile="reviewer"]'), "Reviewer on the shelf");
    const tile = q(container, '[data-tile="reviewer"]')!;
    act(() => tile.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 10, clientY: 10 })));
    const menu = await waitFor(() => q(document.body, '[role="menu"]'), "the pinned tile context menu");
    expect(menu.textContent).toContain("Unpin");
    expect(menu.textContent).toContain("Archive bot");
    expect(q(container, '[data-tile="reviewer"]')).not.toBeNull();
  });

  it("opens from Shift+F10 on the focused bot row", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container } = await mountBotHome();
    const row = q(container, '[data-bot-row="reviewer"]')!;
    act(() => row.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "F10", shiftKey: true })));
    const menu = await waitFor(() => q(document.body, '[role="menu"]'), "the keyboard context menu");
    expect(menu.textContent).toContain("Open bot settings");
  });

  it("omits archive and delete for the protected main bot", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container } = await mountBotHome({ pinned: ["main"] });
    const menu = await openMenu(q(container, '[data-bot-more="main"]')!, "More actions for GOAT");
    expect(menu.textContent).not.toContain("Archive bot");
    expect(menu.textContent).not.toContain("Delete permanently…");
  });

  it("cancels deletion without sending a destructive command", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container, store, host } = await mountBotHome();
    const before = host.received.length;
    const menu = await openMenu(q(container, '[data-bot-more="reviewer"]')!, "More actions for Reviewer");
    await choose(menu, "Delete permanently…");
    const dialog = await waitFor(() => q(document.body, '[data-delete-bot-dialog]'), "the delete dialog");
    expect(dialog.textContent).toContain("Reviewer");
    await click([...dialog.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Cancel") ?? null, "Cancel");
    expect(q(document.body, '[data-delete-bot-dialog]')).toBeNull();
    expect(host.received.slice(before).some((frame) => frame.type === "delete_bot")).toBe(false);
    expect(store.get().botId).toBe("reviewer");
  });

  it("confirms busy archive, moves the active bot to main, and Undo restores the chat", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container, store, host } = await mountBotHome();
    const before = host.received.length;
    const menu = await openMenu(q(container, '[data-bot-more="reviewer"]')!, "More actions for Reviewer");
    await choose(menu, "Archive bot");
    const confirm = await waitFor(() => q(document.body, '[data-archive-bot-dialog]'), "the archive confirmation");
    expect(confirm.textContent).toContain("Reviewer");
    await click([...confirm.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Cancel") ?? null, "Cancel");
    expect(host.received.slice(before).some((frame) => frame.type === "archive_bot")).toBe(false);

    const secondMenu = await openMenu(q(container, '[data-bot-more="reviewer"]')!, "More actions for Reviewer");
    await choose(secondMenu, "Archive bot");
    const secondConfirm = await waitFor(() => q(document.body, '[data-archive-bot-dialog]'), "the second archive confirmation");
    await click([...secondConfirm.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Archive Reviewer") ?? null, "Archive Reviewer");
    await waitFor(() => store.get().botId === "main", "navigation to main after archive");
    expect(host.received.slice(before).some((frame) => frame.type === "archive_bot")).toBe(true);

    const undo = await waitFor(() => [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Restore bot"), "the archive Undo action");
    await click(undo, "Restore bot");
    await waitFor(() => store.get().botId === "reviewer", "return to the restored bot");
    expect(host.received.slice(before).some((frame) => frame.type === "restore_bot")).toBe(true);
  }, 30_000);

  it("confirms archive when an open secondary chat has no card yet", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container, client, host } = await mountBotHome();
    await act(async () => {
      await client.command({ type: "bot_chat_tab", botId: "reviewer", action: { op: "open", title: "Unhydrated chat" } });
    });
    const tabId = client.getSnapshot().state.bots.reviewer?.chatTabs?.[0]?.threadId;
    expect(tabId).toBeTruthy();
    delete (client.getSnapshot().state.cards as Record<string, unknown>)[tabId!];
    const before = host.received.length;
    const menu = await openMenu(q(container, '[data-bot-more="reviewer"]')!, "More actions for Reviewer");
    await choose(menu, "Archive bot");
    await waitFor(() => q(document.body, '[data-archive-bot-dialog]'), "the archive confirmation for an unknown chat");
    expect(host.received.slice(before).some((frame) => frame.type === "archive_bot")).toBe(false);
  });

  it("re-resolves a newly opened chat before executing an already-open menu", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container, client, host } = await mountBotHome();
    const menu = await openMenu(q(container, '[data-bot-more="reviewer"]')!, "More actions for Reviewer");
    await act(async () => {
      await client.command({ type: "bot_chat_tab", botId: "reviewer", action: { op: "open", title: "Opened while menu was visible" } });
    });
    const tabId = client.getSnapshot().state.bots.reviewer?.chatTabs?.[0]?.threadId;
    expect(tabId).toBeTruthy();
    delete (client.getSnapshot().state.cards as Record<string, unknown>)[tabId!];
    const before = host.received.length;
    await choose(menu, "Archive bot");
    await waitFor(() => q(document.body, '[data-archive-bot-dialog]'), "the refreshed archive confirmation");
    expect(host.received.slice(before).some((frame) => frame.type === "archive_bot")).toBe(false);
  });

  it("confirms with the exact bot name, archives first, deletes, and navigates to main", async () => {
    dismissContextMenu(false);
    setUpDom();
    const { container, store, host } = await mountBotHome();
    const before = host.received.length;
    const menu = await openMenu(q(container, '[data-bot-more="reviewer"]')!, "More actions for Reviewer");
    await choose(menu, "Delete permanently…");
    const confirm = await waitFor(() => q(document.body, '[data-delete-bot-dialog]'), "the delete dialog");
    const input = confirm.querySelector<HTMLInputElement>("input")!;
    setInputValue(input, "Reviewer");
    await click([...confirm.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Delete Reviewer") ?? null, "Delete Reviewer");
    await waitFor(() => q(document.body, '[data-delete-bot-dialog]') === null, "the delete to finish");
    const lifecycle = host.received.slice(before).filter((frame) => frame.type === "archive_bot" || frame.type === "delete_bot");
    expect(lifecycle.map((frame) => frame.type)).toEqual(["archive_bot", "delete_bot"]);
    expect(store.get().botId).toBe("main");
  }, 30_000);
});
