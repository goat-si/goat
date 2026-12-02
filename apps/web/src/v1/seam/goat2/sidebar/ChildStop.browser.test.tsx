import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../index.css";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { HostClient } from "../../../../host/client.ts";
import { blankCard } from "../../../../host/fakeHost.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { OfflineTransport } from "../../../../host/transport.ts";
import { dismissContextMenu } from "../../../contextMenuFallback.ts";
import { V1I18n } from "../i18n.tsx";
import { clearThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { ThreadSidebarList, type ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import type { Goat2SidebarCard } from "./cardShell.ts";

const cleanups: Array<() => void> = [];
afterEach(() => { dismissContextMenu(false); clearThreadSidebarSearch(); for (const cleanup of cleanups.splice(0)) cleanup(); });

function setup(virtual: boolean) {
  const date = "2026-12-01T12:00:00.000Z";
  const card = (id: string, title: string, parent: string | null, status: Goat2SidebarCard["status"]) => ({
    ...blankCard(id, parent ? "worker" : "user", title, date, { model: "test", cwd: "/demo" }), parent: parent ? { threadId: parent, byItemId: "item" } : null, status,
  } as Goat2SidebarCard);
  const cards: Record<string, Goat2SidebarCard> = {};
  for (const c of [card("owner", "Coordinator", null, "running"), card("one", "Review", "owner", "running"), card("two", "Review", "owner", "queued"), card("waiting", "Approval", "owner", "needs_you"), card("idle", "Finished", "owner", "idle")]) cards[c.id] = c;
  if (virtual) for (let i = 0; i < 220; i++) { const c = card(`bulk-${i}`, `Bulk ${i}`, null, "idle"); cards[c.id] = c; }
  const host = document.createElement("div"); host.setAttribute("data-v1", ""); host.style.cssText = "height:600px;width:320px;display:flex;flex-direction:column"; document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  let resolveStop: (result: { ok: true }) => void = () => {};
  const command = vi.spyOn(client, "command").mockImplementation(() => new Promise((resolve) => { resolveStop = resolve; }));
  const open = vi.fn();
  const noop = () => {};
  const props: ThreadSidebarListProps = {
    cards, activeThreadId: "one", foldOpen: true, onFoldOpenChange: noop, snoozedOpen: false, onSnoozedOpenChange: noop,
    onOpenThread: open, onPin: noop, onUnpin: noop, onReorderPinned: async () => true, onRename: noop, onSettle: noop,
    onUnsettle: noop, onSnooze: noop, onUnsnooze: noop, onSetAutoSettle: noop, onArchive: noop, onRegenerateTitle: noop,
    onDelete: noop, onError: noop, onMarkRead: async () => true, providers: null, sidebarView: "activity",
  };
  root.render(<V1I18n><HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadSidebarList {...props} /></HostProvider></V1I18n>);
  cleanups.push(() => { root.unmount(); client.close(); host.remove(); });
  return { host, command, open, resolve: () => resolveStop({ ok: true }) };
}

for (const virtual of [false, true]) it(`stops the named child with keyboard and mouse${virtual ? " in the virtual list" : ""}`, async () => {
  await page.viewport(1200, 800);
  const { host, command, open, resolve } = setup(virtual);
  await vi.waitFor(() => expect(host.querySelector('[data-sidebar-row$=":one"]')).not.toBeNull());
  expect(host.querySelector('[data-goat2-thread-list-virtualized="true"]') !== null).toBe(virtual);
  const row = host.querySelector<HTMLElement>('[data-sidebar-row$=":one"]')!;
  const button = row.querySelector<HTMLButtonElement>('button[aria-label^="Stop Review"]')!;
  expect(getComputedStyle(button.parentElement!).opacity).toBe("1");
  expect(button.getAttribute("aria-label")).toContain("Coordinator");
  expect(button.getAttribute("aria-label")).toContain("one");
  expect(host.querySelector('[data-sidebar-row$=":idle"] button[aria-label^="Stop"]')).toBeNull();
  const otherButton = host.querySelector<HTMLButtonElement>('[data-sidebar-row$=":two"] button[aria-label^="Stop Review"]')!;
  expect(otherButton.getAttribute("aria-label")).not.toBe(button.getAttribute("aria-label"));
  expect(host.querySelector('[data-sidebar-row$=":waiting"] button[aria-label^="Stop Approval"]')).not.toBeNull();
  row.focus();
  await userEvent.tab();
  expect(document.activeElement).toBe(button);
  await userEvent.keyboard("{Enter}");
  await vi.waitFor(() => expect(command).toHaveBeenCalledExactlyOnceWith({ type: "stop_thread", threadId: "one" }));
  expect(open).not.toHaveBeenCalled();
  await vi.waitFor(() => expect(button.disabled).toBe(true));
  expect(button.textContent).toBe("Stopping…");
  button.click();
  expect(command).toHaveBeenCalledTimes(1);
  row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 30 }));
  const pendingStop = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((item) => item.textContent?.trim() === "Stop")!;
  expect(pendingStop.disabled).toBe(true);
  dismissContextMenu(false);
  resolve();
  await vi.waitFor(() => expect(button.disabled).toBe(false));
  await userEvent.click(button);
  expect(command).toHaveBeenCalledTimes(2);
  expect(open).not.toHaveBeenCalled();
  resolve();
});

it("offers Stop in the task child's context menu and targets the queued child", async () => {
  const { host, command, open, resolve } = setup(false);
  await vi.waitFor(() => expect(host.querySelector('[data-sidebar-row$=":two"]')).not.toBeNull());
  const row = host.querySelector<HTMLElement>('[data-sidebar-row$=":two"]')!;
  row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 30 }));
  await vi.waitFor(() => expect([...document.querySelectorAll('[role="menuitem"]')].some((item) => item.textContent?.trim() === "Stop")).toBe(true));
  const stop = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((item) => item.textContent?.trim() === "Stop")!;
  await userEvent.click(stop);
  await vi.waitFor(() => expect(command).toHaveBeenCalledExactlyOnceWith({ type: "stop_thread", threadId: "two" }));
  expect(open).not.toHaveBeenCalled();
  resolve();
});

it("reveals an unselected child's Stop on keyboard focus and accepts Space", async () => {
  const { host, command, open, resolve } = setup(false);
  await vi.waitFor(() => expect(host.querySelector('[data-sidebar-row$=":two"]')).not.toBeNull());
  const row = host.querySelector<HTMLElement>('[data-sidebar-row$=":two"]')!;
  const button = row.querySelector<HTMLButtonElement>('button[aria-label^="Stop Review"]')!;
  await userEvent.unhover(row);
  expect(getComputedStyle(button.parentElement!).opacity).toBe("0");
  row.focus();
  await userEvent.tab();
  expect(document.activeElement).toBe(button);
  expect(getComputedStyle(button.parentElement!).opacity).toBe("1");
  await userEvent.keyboard(" ");
  await vi.waitFor(() => expect(command).toHaveBeenCalledExactlyOnceWith({ type: "stop_thread", threadId: "two" }));
  expect(open).not.toHaveBeenCalled();
  resolve();
});
