// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BotChat } from "../app/BotChat.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { BotRowData } from "../host/store.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, LogLine, ThreadCard } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origDOMRect = globalThis.DOMRect;

beforeEach(() => {
  window.localStorage.clear();
  window.matchMedia = vi.fn((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  if (typeof globalThis.DOMRect === "undefined") {
    globalThis.DOMRect = class {
      x = 0;
      y = 0;
      width = 0;
      height = 0;
      get top() { return this.y; }
      get left() { return this.x; }
      get right() { return this.x + this.width; }
      get bottom() { return this.y + this.height; }
      toJSON() { return {}; }
    } as unknown as typeof DOMRect;
  }
});

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
  globalThis.DOMRect = origDOMRect;
});

class PagingBotTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private readonly allLines: LogLine[];
  private readonly initialTailCount: number;
  constructor(allLines: LogLine[], initialTailCount: number) {
    this.allLines = allLines;
    this.initialTailCount = initialTailCount;
  }

  send(frame: ClientFrame) {
    this.sent.push(frame);
    if (frame.type === "subscribe_thread") {
      queueMicrotask(() => {
        const tail = this.allLines.slice(-this.initialTailCount);
        for (const line of tail) {
          this.emit({ type: "thread_event", subId: frame.subId, threadId: frame.threadId, line });
        }
        this.emit({
          type: "thread_caught_up",
          subId: frame.subId,
          threadId: frame.threadId,
          cursor: { epoch: "e1", seq: this.allLines.at(-1)?.seq ?? 1 },
        });
      });
    } else if (frame.type === "read_page") {
      queueMicrotask(() => {
        const older = this.allLines.filter((l) => l.seq < frame.before);
        const slice = older.slice(-frame.limit);
        this.emit({
          type: "page",
          reqId: frame.reqId,
          threadId: frame.threadId,
          lines: slice,
          hasMore: older.length > slice.length,
        });
      });
    }
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => { this.frameCbs.delete(cb); };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => { this.stateCbs.delete(cb); };
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {}
}

function makeBotCard(id: string, appliedSeq: number): ThreadCard {
  return {
    id,
    kind: "bot",
    title: "GOAT",
    projectId: null,
    botId: "main",
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "queue",
    archivedAt: null,
    updatedAt: "2026-12-29T10:20:00Z",
    epoch: "e1",
    appliedSeq,
    cardSeq: appliedSeq,
  } as ThreadCard;
}

function buildBuriedBotLog(hiddenToolLines: number, includeVisibleAtStart = true): LogLine[] {
  const lines: LogLine[] = [];
  let seq = 1;
  const at = (s: number) => new Date(Date.parse("2026-12-29T10:16:00.000Z") + s * 1000).toISOString();
  if (includeVisibleAtStart) {
    lines.push(
      makeLine(seq++, at(seq), { type: "run.started", runId: "r-visible", inputIds: [], generation: 1, engineRef: null }),
      makeLine(seq++, at(seq), {
        type: "item.completed",
        runId: "r-visible",
        engineLocator: null,
        item: makeItem("t-bot", "r-visible", "u-1916", at(seq), {
          type: "user_message",
          messageId: "u-1916",
          text: "19:16 보고 내용 확인해줘",
          createdBy: "user",
          creationSource: "web",
          inputIntent: "turn_start",
          attachments: [],
        }),
      }),
      makeLine(seq++, at(seq), {
        type: "item.completed",
        runId: "r-visible",
        engineLocator: null,
        item: makeItem("t-bot", "r-visible", "a-1916", at(seq), {
          type: "assistant_message",
          messageId: "a-1916",
          text: "19:16 보고 내용입니다. 백업과 감사가 완료되었습니다.",
          streaming: false,
          phase: "final_answer",
        }),
      }),
      makeLine(seq++, at(seq), { type: "run.finished", runId: "r-visible", outcome: "completed" }),
    );
  }
  // 12+ pages (600+ lines) of hidden internal/watchdog/tool logs after the visible conversation.
  lines.push(makeLine(seq++, at(seq), { type: "run.started", runId: "r-audit", inputIds: [], generation: 1, engineRef: null }));
  for (let i = 0; i < hiddenToolLines; i++) {
    lines.push(
      makeLine(seq++, at(seq), {
        type: "item.completed",
        runId: "r-audit",
        engineLocator: null,
        item: makeItem("t-bot", "r-audit", `tool-${i}`, at(seq), {
          type: "command_execution",
          input: `audit-check --step ${i}`,
          exitCode: 0,
        }),
      }),
    );
  }
  lines.push(
    makeLine(seq++, at(seq), {
      type: "item.completed",
      runId: "r-audit",
      engineLocator: null,
      item: makeItem("t-bot", "r-audit", "a-silent", at(seq), {
        type: "assistant_message",
        messageId: "a-silent",
        text: "NO_REPLY",
        streaming: false,
      }),
    }),
    makeLine(seq++, at(seq), { type: "run.finished", runId: "r-audit", outcome: "completed" }),
  );
  return lines;
}

function mountBotChat(client: HostClient, card: ThreadCard) {
  const bot: BotRowData = {
    botId: "main",
    name: "GOAT",
    role: "main",
    threadId: card.id,
    card,
    face: null,
  } as BotRowData;
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date("2026-12-29T10:30:00Z"), desktop: false, build: null }}>
        <ProvidersProvider port={null}>
          <BotChat bot={bot} onOpenTask={() => {}} />
        </ProvidersProvider>
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

describe("BotChat bare-page history bridging", () => {
  it("auto-bridges across 12+ pages (600+ lines) of hidden internal logs on open instead of showing a blank void", async () => {
    const allLines = buildBuriedBotLog(620, true);
    const transport = new PagingBotTransport(allLines, 80);
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeBotCard("t-bot", allLines.at(-1)!.seq);
    transport.emit({
      type: "cards_changed",
      subId: "cards",
      cards: [card],
    });
    transport.emit({ type: "cards_caught_up", subId: "cards", cursor: { epoch: "e1", cardSeq: card.appliedSeq } });

    const host = mountBotChat(client, card);
    for (let tick = 0; tick < 20; tick++) {
      await act(async () => {
        await Promise.resolve();
      });
    }

    const readPages = transport.sent.filter((f): f is Extract<ClientFrame, { type: "read_page" }> => f.type === "read_page");
    expect(readPages.length).toBeGreaterThan(0);
    expect(readPages.some((p) => p.limit >= 200)).toBe(true);
    const loadedView = client.getSnapshot().state.threads["t-bot"];
    expect(loadedView?.lines.some((l) => l.type === "item.completed" && "text" in l.item && String(l.item.text).includes("19:16 보고 내용입니다"))).toBe(true);
    expect(host.querySelector("[data-bot-bare-history]")).toBeNull();
    expect(host.querySelector("[data-bot-empty-state]")).toBeNull();
  });

  it("never leaves a silent blank void when a bounded auto-bridge batch still has older hidden history", async () => {
    // 9,000 hidden lines with no visible message in the first bounded burst -> must show explicit Load earlier fallback.
    const allLines = buildBuriedBotLog(9_000, true);
    const transport = new PagingBotTransport(allLines, 80);
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeBotCard("t-bot", allLines.at(-1)!.seq);
    transport.emit({
      type: "cards_changed",
      subId: "cards",
      cards: [card],
    });
    transport.emit({ type: "cards_caught_up", subId: "cards", cursor: { epoch: "e1", cardSeq: card.appliedSeq } });

    const host = mountBotChat(client, card);
    for (let tick = 0; tick < 30; tick++) {
      await act(async () => {
        await Promise.resolve();
      });
    }

    const loadButton = host.querySelector<HTMLButtonElement>("[data-bot-bare-history-action]");
    expect(loadButton).not.toBeNull();
    const pagesBeforeClick = transport.sent.filter((f) => f.type === "read_page").length;
    await act(async () => {
      loadButton!.click();
    });
    for (let tick = 0; tick < 30; tick++) {
      await act(async () => {
        await Promise.resolve();
      });
    }
    const pagesAfterClick = transport.sent.filter((f) => f.type === "read_page").length;
    expect(pagesAfterClick).toBeGreaterThan(pagesBeforeClick);
    const loadedView = client.getSnapshot().state.threads["t-bot"];
    expect(loadedView?.lines.some((l) => l.type === "item.completed" && "text" in l.item && String(l.item.text).includes("19:16 보고 내용입니다"))).toBe(true);
    expect(host.querySelector("[data-bot-bare-history]")).toBeNull();
  });
});
