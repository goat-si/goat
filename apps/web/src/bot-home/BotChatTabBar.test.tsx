// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { BotChatTabBar } from "./BotChatTabBar.tsx";
import type { BotChatTabRow } from "./botChatTabs.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
const onClose = vi.fn();
const onRename = vi.fn();

beforeEach(() => {
  onClose.mockReset();
  onRename.mockReset();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  const tab = (threadId: string, primary: boolean) => ({ threadId, title: threadId, primary }) as BotChatTabRow;
  act(() => root.render(<BotChatTabBar tabs={[tab("main", true), tab("second", false)]} activeThreadId="main" canReopen busy={false}
    labels={{ newChat: "New chat", close: "Close chat", reopen: "Reopen", rename: "Rename", tabs: "Chats" }} shortcuts={{ newChat: "\u2318T", reopen: null }}
    onSelect={vi.fn()} onNew={vi.fn()} onClose={onClose} onReopen={vi.fn()} onRename={onRename} />));
});
afterEach(() => { act(() => root.unmount()); host.remove(); });

const tab = (id: string) => host.querySelector('[data-bot-chat-tab="' + id + '"]')!;
const fire = (node: Element, type: string, init: MouseEventInit) => act(() => { node.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, ...init })); });

it("a middle click closes a chat and never the bot's own", () => {
  fire(tab("main"), "auxclick", { button: 1 });
  expect(onClose).not.toHaveBeenCalled();
  fire(tab("second"), "auxclick", { button: 1 });
  expect(onClose).toHaveBeenCalledExactlyOnceWith("second");
});

it("a double-click on Close closes one chat and does not start a rename", () => {
  const close = tab("second").querySelector('[aria-label="Close chat"]')!;
  expect(tab("main").querySelector('[aria-label="Close chat"]')).toBeNull();
  fire(close, "click", { detail: 1 });
  fire(close, "click", { detail: 2 });
  fire(close, "dblclick", { detail: 2 });
  expect(onClose).toHaveBeenCalledOnce();
  expect(host.querySelector("input")).toBeNull();
});
