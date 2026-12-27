// @vitest-environment jsdom
// W3-Chat S2g (Grok Bot hands-on RM-02/05/11): the bot chat's table copy, message Reply/Copy with a quote, and the
// unread jump pill with its divider, driven through the real BotChat and v1 timeline.
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// The list's own scroll calls, so a test can say nothing moved the chat.
const legend = vi.hoisted(() => ({
  scrollToEnd: vi.fn(),
  scrollToIndex: vi.fn(),
  scrollToOffset: vi.fn(),
}));
vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
    readonly className?: string;
    readonly ref?: { current: unknown } | ((value: unknown) => void);
  }) => {
    const { createElement: h, Fragment, useLayoutEffect } = require("react");
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: legend.scrollToEnd,
        scrollToIndex: legend.scrollToIndex,
        scrollToOffset: legend.scrollToOffset,
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    return h(
      "div",
      { className: props.className, "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

import { BotChat } from "../app/BotChat.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId, type BotChatTestTransport } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-bot-1";
let teardown: Array<() => void> = [];
let writeText: ReturnType<typeof vi.fn>;
let scrollIntoView: ReturnType<typeof vi.fn>;

beforeEach(() => {
  window.localStorage.clear();
  writeText = vi.fn(async () => {});
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  scrollIntoView = vi.fn();
  Element.prototype.scrollIntoView = scrollIntoView as unknown as Element["scrollIntoView"];
});

afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}

async function openBotChat(options: { reducedMotion?: boolean } = {}) {
  teardown.push(installTimelineDomShims(options));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn() }));
  teardown.push(mounted.unmount);
  const answer = async (seq: number, id: string, text: string) => {
    act(() => emitAssistant(transport, THREAD, seq, id, text));
    await flush();
  };
  return { transport, host: mounted.host, answer };
}

function row(host: HTMLElement, messageId: string): HTMLElement {
  const el = host.querySelector<HTMLElement>(`[data-timeline-row-kind="message"][data-message-id="${messageId}"]`);
  if (!el) throw new Error(`no row for ${messageId}`);
  return el;
}

function textbox(host: HTMLElement): HTMLElement {
  const el = host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]');
  if (!el) throw new Error("no composer textbox");
  return el;
}

async function typeAndSend(host: HTMLElement, text: string, key: Partial<KeyboardEventInit> = {}) {
  const box = textbox(host);
  const paste = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(paste, "clipboardData", {
    value: { getData: (type: string) => (type === "text/plain" ? text : ""), files: [], items: [], types: ["text/plain"] },
  });
  act(() => {
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    box.dispatchEvent(paste);
  });
  await act(async () => {
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...key }));
    await Promise.resolve();
  });
}

function sentTexts(transport: BotChatTestTransport): string[] {
  return transport.sent.flatMap((f) => (f.type === "send_input" ? [f.text] : []));
}

function setScroll(host: HTMLElement, metrics: { scrollTop: number; scrollHeight?: number; clientHeight?: number }) {
  const el = host.querySelector<HTMLElement>("[data-bot-timeline] .messages-timeline-scroll");
  if (!el) throw new Error("no scroll element");
  Object.defineProperty(el, "scrollHeight", { value: metrics.scrollHeight ?? 2000, configurable: true });
  Object.defineProperty(el, "clientHeight", { value: metrics.clientHeight ?? 400, configurable: true });
  el.scrollTop = metrics.scrollTop;
  act(() => {
    el.dispatchEvent(new Event("scroll"));
  });
  return el;
}

const TABLE = "| Name | Count |\n| --- | --- |\n| a | 1 |\n| b | 2 |";

describe("BotChat table copy (RM-02)", () => {
  it("copies a bot table as TSV with one Copy table control and says Copied", async () => {
    const { host, answer } = await openBotChat();
    await answer(1, "msg-1", "Here are the counts:\n\n" + TABLE);
    const container = row(host, "msg-1").querySelector<HTMLElement>(".chat-markdown-table-container");
    const button = container?.querySelector<HTMLButtonElement>("button[data-bot-table-copy]");
    expect(button?.textContent).toBe("Copy table");
    // v1's icon menu with the same name is hidden in the bot chat (botChatPolish.css), so one Copy table is announced.
    expect(container?.querySelector('[data-bot-table-tools] > button[aria-haspopup="menu"]')).not.toBeNull();
    await act(async () => {
      button?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith("Name\tCount\na\t1\nb\t2");
    expect(button?.textContent).toBe("Copied");
  });
});

describe("BotChat message actions and reply quote (RM-05)", () => {
  const knowsQuotes = (transport: BotChatTestTransport) => act(() => {
    const status = transport.sent.find((f) => f.type === "subscribe_host_status");
    if (status?.type === "subscribe_host_status") transport.emit({ type: "host_status", subId: status.subId, quotedReply: true } as never);
  });
  const quoteOf = (host: HTMLElement) => host.querySelector<HTMLElement>("[data-composer-quote]");
  const reply = (host: HTMLElement, id: string) =>
    act(() => row(host, id).querySelector<HTMLButtonElement>("button[data-bot-reply]")?.click());

  it("Reply puts plain words above the composer and sends them apart from the message", async () => {
    const { transport, host, answer } = await openBotChat();
    knowsQuotes(transport);
    await answer(1, "msg-1", "Deploy finished on **staging**. [Log](https://example.com/log)\n\n| | A | B |\n|---|---|---|\n| x | 1 | 2 |");
    expect(row(host, "msg-1").querySelector("button[data-bot-reply]")?.getAttribute("aria-label")).toBe("Reply to this message");
    reply(host, "msg-1");
    expect(quoteOf(host)?.textContent).toContain("Deploy finished on staging. Log");
    expect(quoteOf(host)?.textContent).not.toMatch(/[|*\]>]/);
    expect(textbox(host).textContent).not.toContain("Deploy");

    // A composing IME Enter (keyCode 229) still does not send.
    await typeAndSend(host, "다음은", { keyCode: 229 });
    expect(sentTexts(transport)).toEqual([]);
    await act(async () => {
      textbox(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    const sent = transport.sent.find((f) => f.type === "send_input");
    expect(sent).toMatchObject({ text: "다음은", quotedMessage: { messageId: "msg-1", authorKind: "bot", excerpt: "Deploy finished on staging. Log\nA · B" } });
    expect(quoteOf(host)).toBeNull();
    // The sent bubble shows the quote block and the person's own words.
    expect(host.querySelector("[data-sent-quote]")?.textContent).toContain("Deploy finished on staging. Log");
  });

  it("the close button and Escape take the quote off, and Escape does not reach the page", async () => {
    const { transport, host, answer } = await openBotChat();
    knowsQuotes(transport);
    await answer(1, "msg-1", "Deploy finished.");
    reply(host, "msg-1");
    act(() => host.querySelector<HTMLButtonElement>('[data-composer-quote] button[aria-label="Remove quote"]')?.click());
    expect(quoteOf(host)).toBeNull();

    reply(host, "msg-1");
    const reachedPage = vi.fn();
    window.addEventListener("keydown", reachedPage);
    act(() => { textbox(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(quoteOf(host)).toBeNull();
    expect(reachedPage).not.toHaveBeenCalled();
    act(() => { textbox(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(reachedPage).toHaveBeenCalledOnce();
    window.removeEventListener("keydown", reachedPage);

    await typeAndSend(host, "Thanks");
    expect(transport.sent.find((f) => f.type === "send_input")).not.toHaveProperty("quotedMessage");
  });

  it("Copy and Reply mount on the last bubble of a group, a menu on the ones before it, and v1's bottom meta row is hidden", async () => {
    const { transport, host } = await openBotChat();
    act(() => {
      // A running turn: v1 shows its earlier answers without a meta row.
      transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq: 1, at: "2026-11-30T00:00:00Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null } });
      emitAssistant(transport, THREAD, 2, "msg-1", "Use `pnpm test` first.", "r-1");
    });
    await flush();
    const copy = row(host, "msg-1").querySelector<HTMLButtonElement>('[data-bot-slot="actions"] button[data-bot-copy]');
    expect(copy?.getAttribute("aria-label")).toBe("Copy this message");
    expect(copy?.getAttribute("title")).toBeNull();
    expect(row(host, "msg-1").querySelectorAll('[data-bot-slot="actions"] button[data-bot-reply]').length).toBe(1);
    expect(row(host, "msg-1").querySelector('[data-bot-slot="actions"] [data-bot-time]')?.textContent?.trim().length).toBeGreaterThan(0);
    await act(async () => {
      copy?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith("Use `pnpm test` first.");
    expect(copy?.getAttribute("aria-label")).toBe("Copied");
    expect(copy?.textContent).toBe("Copied");

    act(() => {
      emitAssistant(transport, THREAD, 3, "msg-2", "All done.", "r-1");
      transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq: 4, at: "2026-11-30T00:00:04Z", type: "run.finished", runId: "r-1", outcome: "completed" } });
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: THREAD, cursor: { epoch: "e1", seq: 4 } });
    });
    await flush();
    const last = row(host, "msg-2");
    const v1Copy = last.querySelector('button[aria-label="Copy message"]:not([data-bot-copy])');
    expect(v1Copy).not.toBeNull();
    // v1's bottom meta container is tagged for hiding; the bot chat's own actions carry both Copy and Reply.
    expect(v1Copy?.parentElement?.hasAttribute("data-bot-v1-meta")).toBe(true);
    expect(last.querySelector('[data-bot-slot="actions"] button[data-bot-copy]')).not.toBeNull();
    expect(last.querySelector('[data-bot-slot="actions"] button[data-bot-reply]')).not.toBeNull();
    // The first bubble now has another of its group under it: one menu button instead of the row.
    const earlier = row(host, "msg-1").querySelector('[data-bot-slot="actions"]')!;
    expect([...earlier.querySelectorAll("button")].map((button) => button.getAttribute("aria-label"))).toEqual(["Message actions"]);
  });
});

describe("BotChat proactive messages", () => {
  it("are ordinary bot bubbles: links, the usual Reply and Copy, and nothing under them", async () => {
    const { transport, host, answer } = await openBotChat();
    await answer(1, "msg-1", "An ordinary answer.");
    const text = "Check [PR #4812](https://github.com/goat-si/goat/pull/4812) first.";
    act(() => {
      // Two messages without a run and with the same words: both stay.
      for (const seq of [2, 3]) {
        transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq, at: `2026-11-30T00:00:0${seq}Z`, type: "user.notified", runId: null, kind: "result", source: "proactive", text } });
      }
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: THREAD, cursor: { epoch: "e1", seq: 3 } });
    });
    await flush();
    // The buttons a person can reach: v1's own meta buttons are hidden by the bot chat (data-bot-v1-meta).
    const buttons = (id: string) =>
      [...row(host, id).querySelectorAll("button")].filter((button) => !button.closest("[data-bot-v1-meta]")).map((button) => button.getAttribute("aria-label") ?? button.textContent);
    // Three replies in a row: a menu on the first two, Copy and Reply on the last.
    expect(buttons("msg-1")).toEqual(["Message actions"]);
    expect(buttons("notify:2")).toEqual(["Message actions"]);
    expect(buttons("notify:3")).toEqual(["Copy this message", "Reply to this message"]);
    for (const id of ["notify:2", "notify:3"]) {
      expect(row(host, id).querySelector('a[href="https://github.com/goat-si/goat/pull/4812"]')?.textContent).toContain("PR #4812");
    }
  });
});

describe("BotChat unread jump pill (RM-11)", () => {
  it("counts answers that arrive while scrolled up, marks the first, and jumps there smoothly", async () => {
    const { host, answer } = await openBotChat();
    await answer(1, "msg-1", "Older answer.");
    setScroll(host, { scrollTop: 100 });
    await answer(2, "msg-2", "New one.");
    await answer(3, "msg-3", "Newer one.");
    const pill = host.querySelector<HTMLElement>("[data-bot-unread-pill]");
    expect(pill?.textContent).toContain("2 new messages");
    expect(row(host, "msg-2").querySelector("[data-bot-unread-divider]")).not.toBeNull();
    expect(row(host, "msg-3").querySelector("[data-bot-unread-divider]")).toBeNull();
    // The divider sits above the answer; the answer keeps its own actions, a menu because another reply follows it.
    await flush();
    const marked = row(host, "msg-2");
    expect(marked.querySelector('[data-bot-slot="divider"] button')).toBeNull();
    expect(marked.querySelectorAll('[data-bot-slot="actions"] button[data-bot-message-menu]').length).toBe(1);

    act(() => pill?.querySelector<HTMLButtonElement>("button[data-bot-unread-jump]")?.click());
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
    expect(scrollIntoView.mock.contexts[0]).toBe(row(host, "msg-2"));
    expect(scrollIntoView).toHaveBeenCalledWith({ block: "start", behavior: "smooth" });
    expect(host.querySelector("[data-bot-unread-pill]")).toBeNull();
    expect(row(host, "msg-2").querySelector("[data-bot-unread-divider]")).not.toBeNull();
  });

  it("moves instantly when the person prefers reduced motion", async () => {
    const { host, answer } = await openBotChat({ reducedMotion: true });
    await answer(1, "msg-1", "Older answer.");
    setScroll(host, { scrollTop: 0 });
    await answer(2, "msg-2", "New one.");
    act(() => host.querySelector<HTMLButtonElement>("[data-bot-unread-pill] button[data-bot-unread-jump]")?.click());
    expect(scrollIntoView).toHaveBeenCalledWith({ block: "start", behavior: "instant" });
  });

  it("close clears the count and the divider; nothing counts while the person is at the bottom", async () => {
    const { host, answer } = await openBotChat();
    await answer(1, "msg-1", "Older answer.");
    setScroll(host, { scrollTop: 100 });
    await answer(2, "msg-2", "New one.");
    expect(host.querySelector("[data-bot-unread-pill]")?.textContent).toContain("1 new message");
    act(() => host.querySelector<HTMLButtonElement>('[data-bot-unread-pill] button[aria-label="Dismiss new messages"]')?.click());
    expect(host.querySelector("[data-bot-unread-pill]")).toBeNull();
    expect(host.querySelector("[data-bot-unread-divider]")).toBeNull();

    setScroll(host, { scrollTop: 1600 });
    await answer(3, "msg-3", "At the bottom.");
    expect(host.querySelector("[data-bot-unread-pill]")).toBeNull();
  });

  it("holds the reader's place through streaming text and a multi-bubble reply, counting each bubble", async () => {
    const { host, transport, answer } = await openBotChat();
    await answer(1, "msg-1", "Older answer.");
    const scroller = setScroll(host, { scrollTop: 100 });
    legend.scrollToEnd.mockClear();
    legend.scrollToIndex.mockClear();
    legend.scrollToOffset.mockClear();
    const subId = threadSubId(transport);
    const at = (seq: number) => new Date(Date.UTC(2026, 10, 30, 0, 0, seq)).toISOString();
    const notify = async (seq: number, kind: "ack" | "result", text: string) => {
      act(() =>
        transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq, at: at(seq), type: "user.notified", runId: "r-2", kind, text, source: "session" } }),
      );
      await flush();
    };
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 2, at: at(2), type: "run.started", runId: "r-2", inputIds: [], generation: 1, engineRef: null } });
      transport.emit({ type: "text_append", subId, threadId: THREAD, itemId: "stream-2", streamKind: "assistant_text", offset: 0, text: "Looking at the" });
      transport.emit({ type: "text_append", subId, threadId: THREAD, itemId: "stream-2", streamKind: "assistant_text", offset: 14, text: " build logs" });
    });
    await flush();
    // Text still streaming is not a message yet.
    expect(host.querySelector("[data-bot-unread-pill]")).toBeNull();
    await notify(3, "ack", "On it.");
    await notify(4, "result", "The cache was stale.");
    expect(host.querySelector("[data-bot-unread-pill]")?.textContent).toContain("2 new messages");
    await notify(5, "result", "Cleared it; the build passes.");
    expect(host.querySelector("[data-bot-unread-pill]")?.textContent).toContain("3 new messages");
    // Nothing moved the chat while the reply came in.
    expect(scroller.scrollTop).toBe(100);
    expect(legend.scrollToEnd).not.toHaveBeenCalled();
    expect(legend.scrollToIndex).not.toHaveBeenCalled();
    expect(legend.scrollToOffset).not.toHaveBeenCalled();
    expect(scrollIntoView).not.toHaveBeenCalled();
    // The pill goes to the first bubble of the batch.
    act(() => host.querySelector<HTMLButtonElement>("[data-bot-unread-pill] button[data-bot-unread-jump]")?.click());
    expect(scrollIntoView.mock.contexts[0]).toBe(row(host, "notify:3"));
    expect(host.querySelector("[data-bot-unread-pill]")).toBeNull();
  });
});

describe("BotChat in Korean (P1-I18N-03 prerequisite: v1's copy controls are found by data hooks)", () => {
  afterEach(() => setWebLocaleForTest(null));

  it("tags v1's translated table menu and message copy, so the bot chat still hides its duplicates", async () => {
    setWebLocaleForTest("ko");
    const { transport, host } = await openBotChat();
    act(() => {
      transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq: 1, at: "2026-11-30T00:00:00Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null } });
      emitAssistant(transport, THREAD, 2, "msg-1", "개수예요:\n\n" + TABLE, "r-1");
      transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq: 3, at: "2026-11-30T00:00:03Z", type: "run.finished", runId: "r-1", outcome: "completed" } });
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: THREAD, cursor: { epoch: "e1", seq: 3 } });
    });
    await flush();
    const answer = row(host, "msg-1");
    const menu = answer.querySelector<HTMLElement>('.chat-markdown-table-container button[aria-haspopup="menu"]');
    expect(menu?.getAttribute("aria-label")).toBe("표 복사");
    expect(menu?.parentElement?.hasAttribute("data-bot-table-tools")).toBe(true);
    const v1Copy = answer.querySelector<HTMLElement>("button[data-message-copy]:not([data-bot-copy])");
    expect(v1Copy?.getAttribute("aria-label")).toBe("메시지 복사");
    expect(v1Copy?.parentElement?.hasAttribute("data-bot-v1-meta")).toBe(true);
  });
});
