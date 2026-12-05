// @vitest-environment jsdom
// W3-Chat S2g (Grok Bot hands-on RM-02/05/08/11): the bot chat's table copy, message Reply/Copy with a quote chip, the
// unread jump pill with its divider, and the in-place document viewer, driven through the real BotChat and v1 timeline.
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

import { BotChat } from "../App.tsx";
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
  it("Reply shows an outlined Replying to chip and sends the quote with the next message, then clears", async () => {
    const { transport, host, answer } = await openBotChat();
    await answer(1, "msg-1", "Deploy finished on **staging**.");
    const reply = row(host, "msg-1").querySelector<HTMLButtonElement>("button[data-bot-reply]");
    expect(reply?.getAttribute("aria-label")).toBe("Reply to this message");
    act(() => reply?.click());
    const chip = host.querySelector<HTMLElement>("[data-bot-reply-chip]");
    expect(chip?.textContent).toContain("Replying to");
    expect(chip?.textContent).toContain("Deploy finished on staging.");
    // A full 1px outline, no one-sided accent bar (FE-SIDE-ACCENT-01).
    expect(chip?.style.border).toContain("1px solid");
    expect(chip?.style.borderLeft).toBe("");

    // A composing IME Enter (keyCode 229) still does not send.
    await typeAndSend(host, "다음은", { keyCode: 229 });
    expect(sentTexts(transport)).toEqual([]);
    await act(async () => {
      textbox(host).dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    expect(sentTexts(transport)).toEqual(["> Deploy finished on **staging**.\n\n다음은"]);
    expect(host.querySelector("[data-bot-reply-chip]")).toBeNull();
  });

  it("the chip's close button cancels the reply and the message goes out without a quote", async () => {
    const { transport, host, answer } = await openBotChat();
    await answer(1, "msg-1", "Deploy finished.");
    act(() => row(host, "msg-1").querySelector<HTMLButtonElement>("button[data-bot-reply]")?.click());
    expect(host.querySelector("[data-bot-reply-chip]")).not.toBeNull();
    act(() => host.querySelector<HTMLButtonElement>('[data-bot-reply-chip] button[aria-label="Cancel reply"]')?.click());
    expect(host.querySelector("[data-bot-reply-chip]")).toBeNull();
    await typeAndSend(host, "Thanks");
    expect(sentTexts(transport)).toEqual(["Thanks"]);
  });

  it("Copy on a bot message copies its Markdown; a run's last answer keeps v1's Copy and gains Reply beside it", async () => {
    const { transport, host } = await openBotChat();
    act(() => {
      // A running turn: v1 shows its earlier answers without a meta row.
      transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq: 1, at: "2026-11-30T00:00:00Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null } });
      emitAssistant(transport, THREAD, 2, "msg-1", "Use `pnpm test` first.", "r-1");
    });
    await flush();
    const copy = row(host, "msg-1").querySelector<HTMLButtonElement>("button[data-bot-copy]");
    expect(copy?.textContent).toBe("Copy");
    expect(row(host, "msg-1").querySelectorAll("button[data-bot-reply]").length).toBe(1);
    await act(async () => {
      copy?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith("Use `pnpm test` first.");
    expect(copy?.textContent).toBe("Copied");

    act(() => {
      emitAssistant(transport, THREAD, 3, "msg-2", "All done.", "r-1");
      transport.emit({ type: "thread_event", subId: threadSubId(transport), threadId: THREAD, line: { v: 1, seq: 4, at: "2026-11-30T00:00:04Z", type: "run.finished", runId: "r-1", outcome: "completed" } });
      transport.emit({ type: "thread_caught_up", subId: threadSubId(transport), threadId: THREAD, cursor: { epoch: "e1", seq: 4 } });
    });
    await flush();
    const last = row(host, "msg-2");
    const v1Copy = last.querySelector('button[aria-label="Copy message"]');
    expect(v1Copy).not.toBeNull();
    expect(last.querySelector("button[data-bot-copy]")).toBeNull();
    expect(v1Copy?.nextElementSibling?.querySelector("button[data-bot-reply]")).not.toBeNull();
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
    // The divider sits above the answer; the answer keeps its own actions (Reply stays in v1's meta row).
    await flush();
    const marked = row(host, "msg-2");
    expect(marked.querySelector('[data-bot-slot="divider"] button')).toBeNull();
    expect(marked.querySelectorAll("button[data-bot-reply]").length).toBe(1);
    expect(marked.querySelector('button[aria-label="Copy message"]')?.nextElementSibling?.querySelector("button[data-bot-reply]")).not.toBeNull();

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

describe("BotChat document preview and in-place viewer (RM-08)", () => {
  const section = (title: string) => "## " + title + "\n\n" + "This section explains the finding in detail. ".repeat(6) + "\n\n";
  const DOC = "# Quarterly report\n\n" + section("Summary") + TABLE + "\n\n" + section("Next steps");

  it("opens a long structured answer in the chat column, keeps the composer, copies it, and closes back to the card", async () => {
    const { transport, host, answer } = await openBotChat();
    await answer(1, "msg-doc", DOC);
    const card = row(host, "msg-doc").querySelector<HTMLElement>("[data-bot-doc-card]");
    expect(card?.textContent).toContain("Quarterly report");
    expect(card?.textContent).toContain("2 sections · 1 table");
    const open = card?.querySelector<HTMLButtonElement>("button[data-bot-doc-open]");
    expect(open?.getAttribute("aria-label")).toBe("Open Quarterly report");
    act(() => open?.click());
    await flush();

    const viewer = host.querySelector<HTMLElement>("[data-bot-document-viewer]");
    expect(viewer?.getAttribute("role")).toBe("region");
    expect(viewer?.getAttribute("aria-label")).toBe("Quarterly report");
    expect(viewer?.querySelector("[data-bot-document-body] table")).not.toBeNull();
    expect(document.activeElement?.closest("[data-bot-document-viewer]")).toBe(viewer);
    // The covered timeline leaves the tab order while the document is open; the composer stays reachable.
    expect(host.querySelector("[data-bot-timeline]")?.closest("[inert]")).not.toBeNull();
    expect(host.querySelector('[data-goat2-composer] [role="textbox"]')?.closest("[inert]")).toBeNull();
    // The composer stays under the document so the person can keep asking about it.
    expect(host.querySelector('[data-goat2-composer] [role="textbox"]')).not.toBeNull();

    await act(async () => {
      viewer?.querySelector<HTMLButtonElement>("button[data-bot-document-copy]")?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith(DOC);

    act(() => viewer?.querySelector<HTMLButtonElement>("button[data-bot-document-ask]")?.click());
    expect(host.querySelector("[data-bot-reply-chip]")?.textContent).toContain("Quarterly report");
    expect(host.querySelector("[data-bot-document-viewer]")).not.toBeNull();
    await typeAndSend(host, "What changed?");
    expect(sentTexts(transport).at(-1)?.startsWith("> # Quarterly report\n>\n> ## Summary")).toBe(true);
    expect(sentTexts(transport).at(-1)?.endsWith("\n\nWhat changed?")).toBe(true);

    // Focus returns only after the timeline is no longer inert (browsers refuse focus inside inert content).
    const focusInert: boolean[] = [];
    const origFocus = HTMLElement.prototype.focus;
    HTMLElement.prototype.focus = function (this: HTMLElement, options?: FocusOptions) {
      if (this.hasAttribute("data-bot-doc-open")) focusInert.push(this.closest("[inert]") !== null);
      origFocus.call(this, options);
    };
    teardown.push(() => { HTMLElement.prototype.focus = origFocus; });
    act(() => {
      host.querySelector("[data-bot-document-viewer]")?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(host.querySelector("[data-bot-document-viewer]")).toBeNull();
    expect(focusInert).toEqual([false]);
    expect(document.activeElement?.hasAttribute("data-bot-doc-open")).toBe(true);
    expect(host.querySelector("[data-bot-timeline]")?.closest("[inert]")).toBeNull();
  });

  it("shows no document card on a short answer and the close button closes the viewer", async () => {
    const { host, answer } = await openBotChat();
    await answer(1, "msg-1", "# Hi\n\nShort.");
    expect(host.querySelector("[data-bot-doc-card]")).toBeNull();
    await answer(2, "msg-doc", DOC);
    act(() => host.querySelector<HTMLButtonElement>("button[data-bot-doc-open]")?.click());
    expect(host.querySelector("[data-bot-document-viewer]")).not.toBeNull();
    act(() => host.querySelector<HTMLButtonElement>('[data-bot-document-viewer] button[aria-label="Close document"]')?.click());
    expect(host.querySelector("[data-bot-document-viewer]")).toBeNull();
  });
});
