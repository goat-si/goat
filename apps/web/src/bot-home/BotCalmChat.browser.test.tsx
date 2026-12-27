// The bot chat's calm layout as a person sees it in Chromium: answers stand in a bubble, another bot's message is a break between
// two hairlines, an open question has one header row in every language, and the only chat's buttons never cover a message.
import { act, createElement, Fragment } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { BotProfile } from "@goat2/contracts-rs";
import { BotChat } from "../app/BotChat.tsx";
import { item, line } from "../host/fakeHost.ts";
import type { HostFrame, LogLine } from "../host/wire.ts";
import { loadWebLocale, setWebLocaleForTest, type WebLocale } from "../i18n/index.ts";
import { BotChatTabBar } from "./BotChatTabBar.tsx";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
vi.setConfig({ testTimeout: 60_000, expect: { poll: { timeout: 15_000 } } });

const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  setWebLocaleForTest(null);
  document.documentElement.classList.remove("dark");
  document.body.replaceChildren();
});

const at = (seq: number) => new Date(Date.UTC(2026, 11, 24, 3, 0, seq)).toISOString();
const bot = (botId: string, name: string) =>
  ({ botId, name, purpose: "", face: { shape: "drop", color: "ember", goat: false }, role: botId === "main" ? "main" : "member", sessionThreadId: "t-" + botId, defaultModelSelection: { instanceId: "codex", model: "gpt-5" } }) as BotProfile;
const typed = (seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, clientRequestId: "c-" + id } as never);
const fromOps = (seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "system" }, createdBy: "agent", senderThreadId: "t-ops", creationSource: "mcp", mode: "followup", text, clientRequestId: "c-" + id } as never);
const started = (seq: number, id: string): LogLine => line(seq, at(seq), { type: "run.started", runId: "r-" + id, inputIds: [id], generation: 1, engineRef: null } as never);
const finished = (seq: number, id: string): LogLine => line(seq, at(seq), { type: "run.finished", runId: "r-" + id, outcome: "completed" } as never);
const said = (seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId: "r-" + id, engineLocator: null, item: item("t-main", "r-" + id, "a-" + seq, at(seq), { type: "assistant_message", messageId: "a-" + seq, text, streaming: false } as never) } as never);

const LINES = [
  typed(1, "i1", "How is the release going?"), started(2, "i1"),
  said(3, "i1", "Staging runs `2.4.1`. Three things are left:\n\n- **Smoke tests** on `macos-arm64`\n- The changelog\n- Your go"), finished(4, "i1"),
  fromOps(5, "i2", "Staging is up on **2.4.1**\n\n- Health checks pass"), started(6, "i2"),
  said(7, "i2", "Smoke tests passed."), said(8, "i2", "Shall I release?"), finished(9, "i2"),
];
const QUESTION = [
  line(10, at(10), { type: "item.completed", runId: "r-i2", engineLocator: null, item: item("t-main", "r-i2", "ask", at(10), { type: "user_input_request", requestId: "req-q",
    questions: [{ id: "env", header: "Environment", question: "Which environment?", options: [{ label: "Staging", description: "" }, { label: "Production", description: "" }], allowCustomAnswer: true }] } as never) } as never),
  line(11, at(11), { type: "request.opened", requestId: "req-q", kind: "question", runId: "r-i2", itemId: "ask", origin: "agent", responseMode: "async", summary: "Which environment?" } as never),
];

async function open({ lines = LINES, theme = "light", locale = "en", width = 860 }: { lines?: LogLine[]; theme?: "light" | "dark"; locale?: WebLocale; width?: number } = {}) {
  await page.viewport(1000, 760);
  await loadWebLocale(locale);
  setWebLocaleForTest(locale);
  const card = makeBotCard("t-main");
  const { transport, client } = connectedClient(card);
  const feed = transport.sent.find((frame) => frame.type === "subscribe_cards");
  const subId = feed?.type === "subscribe_cards" ? feed.subId : "";
  for (const profile of [bot("main", "GOAT"), bot("ops", "Ops")]) transport.emit({ type: "bot_changed", subId, bot: profile } as unknown as HostFrame);
  const noop = () => {};
  const mounted = mountWithHost(client, createElement("div", { "data-shot": "", "data-bot-chat-column": "", style: { background: "var(--surface-well)", display: "flex", flexDirection: "column", height: "700px", width: width + "px" } },
    createElement(Fragment, null,
      createElement(BotChatTabBar, { tabs: [{ threadId: "t-main", title: "GOAT", primary: true, running: false, unread: false }], shownTitle: "GOAT", activeThreadId: "t-main", canReopen: true, busy: false,
        labels: { newChat: "New chat", close: "Close", reopen: "Reopen", rename: "Rename", tabs: "Chats" }, onSelect: noop, onNew: noop, onClose: noop, onReopen: noop, onRename: noop }),
      createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() }))));
  cleanup.push(() => act(() => mounted.unmount()));
  document.documentElement.classList.toggle("dark", theme === "dark");
  await expect.poll(() => threadSubId(transport)).not.toBe("");
  const threadSub = threadSubId(transport);
  for (const entry of lines) transport.emit({ type: "thread_event", subId: threadSub, threadId: "t-main", line: { ...entry, seq: entry.seq + 1 } });
  transport.emit({ type: "thread_caught_up", subId: threadSub, threadId: "t-main", cursor: { epoch: "e1", seq: lines.length + 1 } });
  await expect.poll(() => answers().length).toBeGreaterThan(2);
}

const box = (el: Element) => el.getBoundingClientRect();
const answers = () => [...document.querySelectorAll<HTMLElement>('[data-message-role="assistant"] [data-thread-find-text]')];
/** The page once nothing on it is still fading in. */
async function shot(name: string) {
  await expect.poll(() => document.getAnimations().filter((animation) => animation.playState === "running" && animation.effect?.getTiming().iterations !== Infinity).length).toBe(0);
  await page.screenshot({ element: document.querySelector<HTMLElement>("[data-shot]")!, path: "../../.vitest/bot-calm-" + name + ".png" });
}

it.each(["light", "dark"] as const)("draws answers in bubbles and another bot's message as a break (%s)", async (theme) => {
  await open({ theme });
  for (const answer of answers()) {
    const style = getComputedStyle(answer);
    expect([style.backgroundColor === "rgba(0, 0, 0, 0)", style.borderTopWidth, style.boxShadow]).toEqual([false, "1px", "none"]);
  }
  const row = document.querySelector<HTMLElement>('[data-cross-thread-row="bot"]')!;
  const button = row.querySelector<HTMLButtonElement>("button[aria-expanded]")!;
  expect(getComputedStyle(row).borderTopWidth).toBe("0px");
  // Centred: as much hairline before the words as after them.
  const head = box(row.firstElementChild!);
  const before = box(button).left - head.left;
  const after = head.right - box(row.querySelector("[data-cross-thread-open]")!).right;
  expect(before).toBeGreaterThan(24);
  expect(Math.abs(before - after)).toBeLessThanOrEqual(1);
  expect(box(button).height).toBeGreaterThanOrEqual(24);
  await shot("chat-" + theme);
  button.click();
  await expect.poll(() => row.querySelector("[data-cross-thread-body] li")?.textContent).toBe("Health checks pass");
  expect(getComputedStyle(row.querySelector("[data-cross-thread-body]")!).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
  await shot("chat-open-" + theme);
});

it.each([["en", 860], ["de", 420], ["ru", 420], ["ko", 860]] as const)("keeps an open question's header on one row (%s, %ipx)", async (locale, width) => {
  await open({ lines: [...LINES, ...QUESTION], locale, width });
  const later = () => document.querySelector<HTMLElement>("[data-dock-defer]");
  const dismiss = () => document.querySelector<HTMLElement>("[data-pending-user-input-dismiss]");
  const toggle = () => document.querySelector<HTMLElement>("[data-pending-user-input-toggle]");
  await expect.poll(() => [later(), toggle()].every(Boolean)).toBe(true);
  const middle = (el: Element) => box(el).top + box(el).height / 2;
  const row = [toggle()!, ...(dismiss() ? [dismiss()!] : []), later()!];
  for (const control of row) expect(Math.abs(middle(control) - middle(later()!))).toBeLessThanOrEqual(1.5);
  for (let i = 1; i < row.length; i++) expect(box(row[i]!).left).toBeGreaterThanOrEqual(box(row[i - 1]!).right - 0.5);
  // The question below keeps the drawer's full width.
  const drawer = box(document.querySelector("[data-chat-composer-top-drawer]")!);
  expect(box(later()!).right).toBeLessThanOrEqual(drawer.right);
  expect(drawer.right - box(document.querySelector('[data-slot="collapsible-panel"]')!).right).toBeLessThanOrEqual(8);
  await shot("question-" + locale);
});

it.each([860, 420])("shows why a new chat was refused beside the buttons, not under them, at %ipx", async (width) => {
  await open({ width });
  const error = document.createElement("div");
  error.className = "bct-error";
  error.textContent = "This bot has too many open chats.";
  document.querySelector("[data-bot-chat-tabs]")!.after(error);
  const words = document.createRange();
  words.selectNodeContents(error);
  const text = words.getBoundingClientRect();
  for (const button of document.querySelectorAll("[data-bot-chat-new], [data-bot-chat-reopen]")) {
    const b = box(button);
    expect(b.right <= text.left || b.bottom <= text.top || b.top >= text.bottom).toBe(true);
  }
});

it.each([1000, 860, 780, 740, 420])("keeps New chat and Reopen off the messages at %ipx", async (width) => {
  await open({ width });
  const buttons = [...document.querySelectorAll<HTMLElement>("[data-bot-chat-new], [data-bot-chat-reopen]")];
  expect(buttons).toHaveLength(2);
  const scroller = document.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  for (const button of buttons) {
    const b = box(button);
    expect(Math.min(b.width, b.height)).toBeGreaterThanOrEqual(24);
    expect(button.contains(document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2))).toBe(true);
    // Beside the text, or above everything that scrolls.
    const textLeft = Math.min(...answers().map((answer) => box(answer).left));
    expect(b.right <= textLeft || b.bottom <= box(scroller).top).toBe(true);
  }
  await shot("solo-" + width);
});
