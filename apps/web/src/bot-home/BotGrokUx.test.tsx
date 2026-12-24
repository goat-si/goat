// @vitest-environment jsdom
// Web Grok Bot & Dot UX: bouncing `…` / "작업 중" live footer, multi-bubble grouping, long-bubble fold, and "읽음" / "Read" receipt.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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
        scrollToEnd: () => {},
        scrollToIndex: () => {},
        scrollToOffset: () => {},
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

import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import { BotChat } from "../app/BotChat.tsx";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { closeThreadFindForSurface, openThreadFindQueryForId } from "../surfaces.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { BotLiveStatusFooter } from "./BotLiveStatusFooter.tsx";
import { botRow, connectedClient, emitAssistant, installTimelineDomShims, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-bot-grok";
let teardown: Array<() => void> = [];

beforeEach(async () => {
  window.localStorage.clear();
  await loadWebLocale("ko");
  setWebLocaleForTest("en");
  closeThreadFindForSurface();
});

afterEach(() => {
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  closeThreadFindForSurface();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}

function renderStandalone(node: ReturnType<typeof createElement>, options: { reducedMotion?: boolean } = {}) {
  teardown.push(installTimelineDomShims(options));
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  teardown.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}

describe("BotLiveStatusFooter (4 states + reduced motion)", () => {
  it("stays quiet while waiting on person (dock.active)", () => {
    const host = renderStandalone(
      createElement(BotLiveStatusFooter, {
        awaitingUser: true,
        running: true,
        hasActiveTool: true,
        hasStreamedAssistantText: false,
      }),
    );
    expect(host.querySelector("[data-bot-live-status]")).toBeNull();
  });

  it("shows bare borderless bouncing 3-dot row with Thinking / 생각 중 while thinking and supports reduced motion", () => {
    const host = renderStandalone(
      createElement(BotLiveStatusFooter, {
        awaitingUser: false,
        running: true,
        hasActiveTool: false,
        hasStreamedAssistantText: false,
      }),
    );
    const row = host.querySelector<HTMLElement>('[data-bot-live-status="thinking"]');
    expect(row).not.toBeNull();
    expect(row?.getAttribute("role")).toBe("status");
    expect(row?.textContent).toContain("Thinking");
    expect(row?.querySelectorAll("[data-bot-typing-dot]").length).toBe(3);

    act(() => setWebLocaleForTest("ko"));
    const reduced = renderStandalone(
      createElement(BotLiveStatusFooter, {
        awaitingUser: false,
        running: true,
        hasActiveTool: false,
        hasStreamedAssistantText: false,
      }),
      { reducedMotion: true },
    );
    const koRow = reduced.querySelector<HTMLElement>('[data-bot-live-status="thinking"]');
    expect(koRow?.textContent).toContain("생각 중");
    expect(koRow?.dataset.reducedMotion).toBe("true");
  });

  it("shows calm bare Working / 작업 중 row during active tool execution with zero raw tool names or paths", () => {
    act(() => setWebLocaleForTest("ko"));
    const host = renderStandalone(
      createElement(BotLiveStatusFooter, {
        awaitingUser: false,
        running: true,
        hasActiveTool: true,
        hasStreamedAssistantText: false,
      }),
    );
    const row = host.querySelector<HTMLElement>('[data-bot-live-status="working"]');
    expect(row).not.toBeNull();
    expect(row?.textContent).toContain("작업 중");
    expect(row?.textContent).not.toContain("bash");
    expect(row?.textContent).not.toContain("/");
  });

  it("shows bare Wrapping up / 마무리하는 중 row while assistant text is streaming", () => {
    const enHost = renderStandalone(
      createElement(BotLiveStatusFooter, {
        awaitingUser: false,
        running: true,
        hasActiveTool: false,
        hasStreamedAssistantText: true,
      }),
    );
    const enRow = enHost.querySelector<HTMLElement>('[data-bot-live-status="wrapping"]');
    expect(enRow).not.toBeNull();
    expect(enRow?.textContent).toContain("Wrapping up");
    expect(enRow?.querySelectorAll("[data-bot-typing-dot]").length).toBe(3);

    act(() => setWebLocaleForTest("ko"));
    const koHost = renderStandalone(
      createElement(BotLiveStatusFooter, {
        awaitingUser: false,
        running: true,
        hasActiveTool: false,
        hasStreamedAssistantText: true,
      }),
    );
    expect(koHost.querySelector('[data-bot-live-status="wrapping"]')?.textContent).toContain("마무리하는 중");
  });
});

describe("BotChat Grok UX integration (multi-bubble grouping, long-bubble fold, Read receipt, live footer)", () => {
  // Long answers fold by default (owner 2026-12-09); these tests set nothing and rely on that default.
  async function openChat(cardPatch: Parameters<typeof makeBotCard>[1] = {}) {
    teardown.push(installTimelineDomShims());
    const card = makeBotCard(THREAD, cardPatch);
    const { transport, client } = connectedClient(card);
    const onOpenWork = vi.fn();
    const mounted = mountWithHost(client, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork }));
    teardown.push(mounted.unmount);
    return { transport, host: mounted.host, onOpenWork, subId: threadSubId(transport) };
  }

  it("hides the watchdog's stall notice from the inline chat stream (BotStallDock handles active stalls above the composer)", async () => {
    const { transport, host, subId } = await openChat();
    const notice = '"Fix CI" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting.';
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T00:00:01Z", type: "user.notified", runId: null, kind: "notice", text: notice, source: "watchdog", stall: { threadId: "t-w", runId: "r-w", lastActivityAt: "2026-12-04T23:40:00Z" } } });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 1 } });
    });
    await flush();
    expect(host.textContent).not.toContain("made no progress");
    const replies = [...host.querySelectorAll<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="assistant"]')];
    expect(replies.some((el) => el.textContent?.includes("made no progress"))).toBe(false);
  });

  it("stamps data-bot-group on multi-bubble user.notified replies and single replies", async () => {
    const { transport, host, subId } = await openChat();
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T00:00:01Z", type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", from: { kind: "user" }, mode: "followup", text: "Draft two notes" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 2, at: "2026-12-05T00:00:02Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 3, at: "2026-12-05T00:00:03Z", type: "user.notified", runId: "r-1", kind: "ack", text: "Short intro bubble.", source: "session" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 4, at: "2026-12-05T00:00:04Z", type: "user.notified", runId: "r-1", kind: "result", text: "Middle summary bubble.", source: "session" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 5, at: "2026-12-05T00:00:05Z", type: "user.notified", runId: "r-1", kind: "result", text: "Final follow-up bubble.", source: "session" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 6, at: "2026-12-05T00:00:06Z", type: "run.finished", runId: "r-1", outcome: "completed" } });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 6 } });
    });
    await flush();

    const botRows = [...host.querySelectorAll<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="assistant"]')];
    expect(botRows).toHaveLength(3);
    expect(botRows.map((el) => el.dataset.botGroup)).toEqual(["first", "middle", "last"]);

    // Subsequent single turn gets data-bot-group="single"
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 7, at: "2026-12-05T00:00:07Z", type: "input.accepted", inputId: "in-2", clientRequestId: "cr-2", from: { kind: "user" }, mode: "followup", text: "Thanks" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 8, at: "2026-12-05T00:00:08Z", type: "run.started", runId: "r-2", inputIds: ["in-2"], generation: 1, engineRef: null } });
      emitAssistant(transport, THREAD, 9, "msg-single", "Anytime!", "r-2");
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 10, at: "2026-12-05T00:00:10Z", type: "run.finished", runId: "r-2", outcome: "completed" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 11, at: "2026-12-05T00:00:11Z", type: "user.notified", runId: "r-2", kind: "result", text: "Anytime!", source: "session" } });
    });
    await flush();

    const after = [...host.querySelectorAll<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="assistant"]')];
    expect(after).toHaveLength(4);
    expect(after[3]?.dataset.botGroup).toBe("single");
  });

  it("folds long non-document bot bubbles with Show more / Show less and auto-expands on beforematch and ThreadFind", async () => {
    const { transport, host } = await openChat();
    const longText = Array.from({ length: 16 }, (_, i) => `Line ${i + 1}: detailed progress note with needle-${i + 1} included.`).join("\n");
    act(() => emitAssistant(transport, THREAD, 1, "msg-long", longText));
    await flush();

    const row = host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-id="msg-long"]')!;
    const md = row.querySelector<HTMLElement>("[data-thread-find-text]")!;
    expect(md.dataset.botFolded).toBe("true");
    const toggle = row.querySelector<HTMLButtonElement>("button[data-bot-fold-toggle]");
    expect(toggle?.textContent).toContain("Show more");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");

    // Manual toggle expand & collapse
    act(() => toggle?.click());
    await flush();
    expect(md.dataset.botFolded).toBe("false");
    expect(row.querySelector<HTMLButtonElement>("button[data-bot-fold-toggle]")?.textContent).toContain("Show less");

    act(() => row.querySelector<HTMLButtonElement>("button[data-bot-fold-toggle]")?.click());
    await flush();
    expect(md.dataset.botFolded).toBe("true");

    // beforematch auto-expands
    act(() => {
      md.dispatchEvent(new Event("beforematch", { bubbles: false }));
    });
    await flush();
    expect(md.dataset.botFolded).toBe("false");

    // Re-collapse and test ThreadFind auto-expand (ignores other threads, expands matching thread)
    act(() => row.querySelector<HTMLButtonElement>("button[data-bot-fold-toggle]")?.click());
    await flush();
    expect(md.dataset.botFolded).toBe("true");
    act(() => openThreadFindQueryForId("other-thread", "needle-15"));
    await flush();
    expect(md.dataset.botFolded).toBe("true");
    act(() => openThreadFindQueryForId(THREAD, "needle-15"));
    await flush();
    expect(md.dataset.botFolded).toBe("false");
  });

  it("never folds a long reply holding a live visual and gives it the chat's width", async () => {
    const { transport, host } = await openChat();
    const notes = Array.from({ length: 16 }, (_, i) => `Line ${i + 1}: progress note.`).join("\n");
    const visual = ["Here is the trend:", "", "```live-html", '<div class="viz-card">chart</div>', "```", "", notes].join("\n");
    act(() => emitAssistant(transport, THREAD, 1, "msg-viz", visual));
    await flush();
    const row = host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-id="msg-viz"]')!;
    const md = row.querySelector<HTMLElement>("[data-thread-find-text]")!;
    expect(md.dataset.botVisual).toBe("true");
    expect(md.dataset.botFolded).toBeUndefined();
    expect(row.querySelector("[data-bot-fold-toggle]")).toBeNull();
    // The same length without a visual still folds and is not widened.
    act(() => emitAssistant(transport, THREAD, 2, "msg-code", visual.replace("```live-html", "```html")));
    await flush();
    const plain = host.querySelector<HTMLElement>('[data-message-id="msg-code"] [data-thread-find-text]')!;
    expect(plain.dataset.botFolded).toBe("true");
    expect(plain.dataset.botVisual).toBeUndefined();
  });

  it("keeps a page the bot made with html.render in the chat, unfolded", async () => {
    const { transport, host, subId } = await openChat();
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T00:00:01Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null } });
      transport.emit({
        type: "thread_event",
        subId,
        threadId: THREAD,
        line: makeLine(2, "2026-12-05T00:00:02Z", {
          type: "item.completed",
          runId: "r-1",
          engineLocator: null,
          item: makeItem(THREAD, "r-1", "page-1", "2026-12-05T00:00:02Z", {
            type: "dynamic_tool",
            toolName: "goat.goat_call",
            input: { path: "html.render" },
            outputOmitted: true,
            outputMeta: { htmlRender: { attachmentId: "att-1", title: "Weekly report", height: 320 } },
          } as never),
        }),
      });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 2 } });
    });
    await flush();
    const page = host.querySelector<HTMLElement>('[data-timeline-row-kind="html-render"]');
    expect(page).not.toBeNull();
    expect(page?.querySelector("[data-bot-folded], [data-bot-fold-toggle]")).toBeNull();
  });

  it("after a goat_send_to_user result, hides the model's closing words and stops saying Thinking", async () => {
    const { transport, host, subId } = await openChat();
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T00:00:01Z", type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", from: { kind: "user" }, mode: "followup", text: "하이" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 2, at: "2026-12-05T00:00:02Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 3, at: "2026-12-05T00:00:03Z", type: "user.notified", runId: "r-1", kind: "result", text: "안녕하세요! GOAT입니다.", source: "session" } });
      transport.emit({ type: "text_append", subId, threadId: THREAD, itemId: "closing", streamKind: "assistant_text", offset: 0, text: "전송했" });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 3 } });
    });
    await flush();
    const texts = () => [...host.querySelectorAll('[data-timeline-row-kind="message"][data-message-role="assistant"]')].map((el) => el.textContent ?? "");
    expect(texts().some((text) => text.includes("안녕하세요! GOAT입니다."))).toBe(true);
    expect(texts().some((text) => text.includes("전송했"))).toBe(false);
    expect(host.querySelector("[data-bot-live-status]")).toBeNull();
    act(() => emitAssistant(transport, THREAD, 4, "closing", "전송했습니다.", "r-1"));
    await flush();
    expect(texts().some((text) => text.includes("전송했"))).toBe(false);
    expect(host.querySelector("[data-bot-live-status]")).toBeNull();
  });

  it("folds a long reply with headings in place, with no document card repeating it under the bubble", async () => {
    const { transport, host } = await openChat();
    const filler = "The build is green and the release notes are drafted for review. ".repeat(5);
    const status = "## 잘 진행 중인 부분\n\n" + filler + "\n\n## 남은 일\n\n" + filler;
    expect(status.length).toBeGreaterThanOrEqual(650);
    act(() => emitAssistant(transport, THREAD, 1, "msg-status", status));
    await flush();

    const row = host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-id="msg-status"]')!;
    expect(row.querySelector("[data-bot-doc-card]")).toBeNull();
    expect(row.querySelector("[data-bot-slot=\"doc\"]")).toBeNull();
    expect(row.textContent).not.toContain("2 sections");
    const md = row.querySelector<HTMLElement>("[data-thread-find-text]")!;
    expect(md.dataset.botFolded).toBe("true");
    const toggle = row.querySelector<HTMLButtonElement>("button[data-bot-fold-toggle]");
    expect(toggle?.textContent).toContain("Show more");
    act(() => toggle?.click());
    await flush();
    expect(md.dataset.botFolded).toBe("false");
  });

  it("never folds long assistant text while it is still streaming", async () => {
    const { transport, host, subId } = await openChat();
    const longStream = "Streaming prose line with plenty of text. ".repeat(25);
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T00:00:01Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null } });
      transport.emit({ type: "text_append", subId, threadId: THREAD, itemId: "stream-1", streamKind: "assistant_text", offset: 0, text: longStream });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 1 } });
    });
    await flush();
    const row = host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="assistant"]');
    expect(row).not.toBeNull();
    expect(row?.querySelector("[data-bot-folded]")).toBeNull();
    expect(row?.querySelector("[data-bot-fold-toggle]")).toBeNull();
    // Live footer shows bare Wrapping up row while streaming
    expect(host.querySelector('[data-bot-live-status="wrapping"]')?.textContent).toContain("Wrapping up");
  });

  it("writes the read receipt's time in the 24-hour clock when the person chose it", async () => {
    using _settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, timestampFormat: "24-hour" });
    act(() => setWebLocaleForTest("ko"));
    const { transport, host, subId } = await openChat();
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: new Date(2026, 11, 5, 15, 5).toISOString(), type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", from: { kind: "user" }, mode: "followup", text: "첫 질문" } });
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 2, at: "2026-12-05T23:00:00Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 2 } });
    });
    await flush();
    expect(host.querySelector('[data-bot-slot="read-receipt"]')?.textContent).toBe("읽음 · 15:05");
  });

  it("renders Read / 읽음 receipt under the latest read user bubble and keeps it absent before read", async () => {
    act(() => setWebLocaleForTest("ko"));
    const { transport, host, subId } = await openChat();
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T00:00:01Z", type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", from: { kind: "user" }, mode: "followup", text: "첫 질문" } });
      transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 1 } });
    });
    await flush();
    expect(host.querySelector('[data-bot-slot="read-receipt"]')).toBeNull();

    // Once run.started covers in-1, 읽음 appears under that user bubble
    act(() => {
      transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 2, at: "2026-12-05T00:00:02Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
    });
    await flush();
    const firstUser = host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="user"][data-message-id="req:cr-1"]');
    // The receipt carries the time the message was sent, as the mobile Bot chat does ("읽음 · 오전 9:00").
    const sent = new Intl.DateTimeFormat("ko", { hour: "numeric", minute: "2-digit" }).format(new Date("2026-12-05T00:00:01Z"));
    expect(firstUser?.querySelector('[data-bot-slot="read-receipt"]')?.textContent).toBe(`읽음 · ${sent}`);
    expect(host.querySelectorAll('[data-bot-slot="read-receipt"]')).toHaveLength(1);
    // And live footer shows bouncing thinking bubble (no coding working row)
    expect(host.querySelector('[data-timeline-row-kind="working"]')).toBeNull();
    expect(host.querySelector('[data-bot-live-status="thinking"]')).not.toBeNull();

    // Tool starts running -> live footer switches to calm 작업 중
    act(() => {
      transport.emit({
        type: "item_started",
        subId,
        threadId: THREAD,
        item: makeItem(THREAD, "r-1", "cmd-1", "2026-12-05T00:00:03Z", {
          type: "command_execution",
          input: "git status /secret/path",
          exitCode: null,
          output: "",
        }),
      });
    });
    await flush();
    const workingChip = host.querySelector<HTMLElement>('[data-bot-live-status="working"]');
    expect(workingChip?.textContent).toContain("작업 중");
    expect(workingChip?.textContent).not.toContain("git status");
  });
});
