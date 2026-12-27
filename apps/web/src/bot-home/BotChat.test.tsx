// @vitest-environment jsdom
import { createElement, act, Profiler, Suspense, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { BotChat } from "../app/BotChat.tsx";
import { WorkerPanel } from "./WorkerPanel.tsx";
import { Face } from "./Face.tsx";
import { ThreadColumn } from "../threads/ThreadMode.tsx";
import { SplitThreadPane } from "./SplitThreadPane.tsx";
import { requestToggleModelPicker } from "../ui-state/v1ShortcutsDispatch.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { BotRowData } from "../host/store.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const origMatchMedia = window.matchMedia;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const origRO = globalThis.ResizeObserver;
const origRangeRect = Range.prototype.getBoundingClientRect;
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
      x: number;
      y: number;
      width: number;
      height: number;
      constructor(x = 0, y = 0, width = 0, height = 0) {
        this.x = x;
        this.y = y;
        this.width = width;
        this.height = height;
      }
      get top() {
        return this.y;
      }
      get left() {
        return this.x;
      }
      get right() {
        return this.x + this.width;
      }
      get bottom() {
        return this.y + this.height;
      }
      toJSON() {
        return {};
      }
    } as unknown as typeof DOMRect;
  }
  if (!Range.prototype.getBoundingClientRect) {
    Range.prototype.getBoundingClientRect = (() => new DOMRect(0, 0, 0, 0)) as unknown as Range["getBoundingClientRect"];
  }
});

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of this.stateCbs) cb(next);
  }
  close() {}
}

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  window.matchMedia = origMatchMedia;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  globalThis.ResizeObserver = origRO;
  Range.prototype.getBoundingClientRect = origRangeRect;
  globalThis.DOMRect = origDOMRect;
});

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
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
    status: "running",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "queue",
    archivedAt: null,
    updatedAt: "2026-11-30T00:00:00Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...patch,
  } as ThreadCard;
}

function mount(client: HostClient, node: ReactNode) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date("2026-11-30T00:01:00Z"), desktop: false, build: null }}>
        <ProvidersProvider port={null}>{node}</ProvidersProvider>
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("BotChat V1ThreadTimeline upgrade & WorkerPanel markdown", () => {
  it("reopens a suspended split pane with a working composer", async () => {
    const client = new HostClient(new TestTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeCard("t-suspense", { kind: "user", status: "idle" });
    let release!: () => void;
    let pending = true;
    const gate = new Promise<void>((resolve) => { release = () => { pending = false; resolve(); }; });
    function Gate({ active }: { active: boolean }) {
      if (active && pending) throw gate;
      return null;
    }
    function Harness() {
      const [open, setOpen] = useState(false);
      const [suspended, setSuspended] = useState(false);
      return <><button onClick={() => setOpen(true)}>Open split</button><button onClick={() => setSuspended(true)}>Suspend</button>{open && <Suspense fallback={<p>Loading</p>}>
        <SplitThreadPane threadId={card.id} cards={{ [card.id]: card }} onOpen={vi.fn()} onOpenComputerUseSettings={vi.fn()} />
        <Gate active={suspended} />
      </Suspense>}</>;
    }
    const host = mount(client, <Harness />);
    await act(async () => { host.querySelector("button")!.click(); });
    expect(host.querySelector('[data-testid="composer-editor"]')).not.toBeNull();
    await act(async () => { host.querySelectorAll("button")[1]!.click(); });
    expect(host.textContent).toContain("Loading");
    await act(async () => { release(); await gate; });
    expect(host.querySelector('[data-testid="composer-editor"]')).not.toBeNull();
    expect(host.textContent).not.toContain("editor view is not available");
  });
  it("routes the model shortcut to the focused bot or split composer", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeCard("t-bot-1");
    const split = makeCard("t-split", { kind: "user", title: "Split" });
    const bot: BotRowData = { botId: "main", name: "GOAT", purpose: "", role: "main", face: { shape: "squircle", color: "goat", goat: true }, threadId: card.id, card, state: "working", line: "", updatedAt: card.updatedAt };
    const host = mount(client, <><div data-bot-test=""><BotChat bot={bot} onOpenTask={vi.fn()} /></div><div data-split-thread-pane=""><ThreadColumn card={split} onStarted={vi.fn()} splitPane /></div></>);
    const botArea = host.querySelector<HTMLElement>("[data-bot-test]")!;
    const splitArea = host.querySelector<HTMLElement>("[data-split-thread-pane]")!;
    const botInput = botArea.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    const splitInput = splitArea.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
    await act(async () => { splitInput.focus(); requestToggleModelPicker(); });
    expect(splitArea.querySelector('[data-model-chip] button[aria-expanded="true"]')).not.toBeNull();
    expect(botArea.querySelector('[data-model-chip] button[aria-expanded="true"]')).toBeNull();
    await act(async () => { requestToggleModelPicker(); });
    await act(async () => { botInput.focus(); requestToggleModelPicker(); });
    expect(botArea.querySelector('[data-model-chip] button[aria-expanded="true"]')).not.toBeNull();
    expect(splitArea.querySelector('[data-model-chip] button[aria-expanded="true"]')).toBeNull();
  });
  it("sends the selected runtime mode to the bot session thread", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeCard("t-bot-1");
    const bot: BotRowData = { botId: "main", name: "GOAT", purpose: "", role: "main", face: { shape: "squircle", color: "goat", goat: true }, threadId: card.id, card, state: "working", line: "", updatedAt: card.updatedAt };
    const host = mount(client, <BotChat bot={bot} onOpenTask={vi.fn()} />);
    const trigger = host.querySelector<HTMLElement>('[aria-label="Runtime mode"]')!;
    // Cmd+Shift+A (composer.mode) reaches the bot chat's picker as it does a thread's.
    expect(trigger.closest('[data-composer-shortcut~="composer.mode"]')).not.toBeNull();
    await act(async () => { trigger.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 })); trigger.click(); await Promise.resolve(); });
    const option = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((node) => node.textContent?.includes("Supervised"));
    expect(option).toBeDefined();
    await act(async () => { option!.click(); await Promise.resolve(); });
    expect(transport.sent).toContainEqual(expect.objectContaining({ type: "change_thread", threadId: card.id, runtimeMode: "approval-required" }));
  });
  it("keeps a side chat's parent-aware composer controls inside Split", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const parent = makeCard("t-parent", { kind: "user", status: "idle" });
    const side = makeCard("t-side", { kind: "user", sideChatOf: parent.id, status: "idle" });
    const host = mount(client, <SplitThreadPane threadId={side.id} cards={{ [parent.id]: parent, [side.id]: side }} onOpen={vi.fn()} onOpenComputerUseSettings={vi.fn()} />);
    await act(async () => {});
    expect(host.querySelector("[data-send-to-main]")).not.toBeNull();
  });
  it("mounts V1ThreadTimeline inside a scoped [data-v1] boundary, shows Stop, queued banner, work items, and context ring", async () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeCard("t-bot-1");
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards")!;
    if (cardsSub.type === "subscribe_cards") {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card });
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    }

    const bot: BotRowData = {
      botId: "main",
      name: "GOAT",
      purpose: "Chief of staff",
      role: "main",
      face: { shape: "squircle", color: "goat", goat: true },
      threadId: "t-bot-1",
      card,
      state: "working",
      line: "Working",
      updatedAt: "2026-11-30T00:00:00Z",
    };

    const onOpenTask = vi.fn();
    const host = mount(client, createElement(BotChat, { bot, onOpenTask }));

    const threadSub = transport.sent.find((f) => f.type === "subscribe_thread");
    expect(threadSub?.type).toBe("subscribe_thread");
    const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";

    act(() => {
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-bot-1",
        line: {
          v: 1,
          seq: 1,
          at: "2026-11-30T00:00:00Z",
          type: "input.accepted",
          inputId: "in-1",
          clientRequestId: "cr-1",
          text: "Check the build",
          mode: "followup",
          from: { kind: "user" },
        },
      });
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-bot-1",
        line: {
          v: 1,
          seq: 2,
          at: "2026-11-30T00:00:01Z",
          type: "run.started",
          runId: "r-1",
          inputIds: ["in-1"],
          generation: 1,
          engineRef: null,
        },
      });
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-bot-1",
        line: makeLine(3, "2026-11-30T00:00:02.000Z", {
          type: "item.completed",
          runId: "r-1",
          engineLocator: null,
          item: makeItem("t-bot-1", "r-1", "cmd-1", "2026-11-30T00:00:02.000Z", {
            type: "command_execution",
            input: "pnpm test",
            exitCode: 0,
            output: "ok",
          }),
        }),
      });
      // Queued message waiting behind active run
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-bot-1",
        line: {
          v: 1,
          seq: 4,
          at: "2026-11-30T00:00:03Z",
          type: "input.accepted",
          inputId: "in-2",
          clientRequestId: "cr-2",
          text: "Then deploy staging",
          mode: "followup",
          from: { kind: "user" },
        },
      });
      // Live token usage
      transport.emit({
        type: "thread_usage",
        subId,
        threadId: "t-bot-1",
        usage: { usedTokens: 40_000, maxTokens: 200_000 },
        updatedAt: "2026-11-30T00:00:04Z",
      });
      transport.emit({
        type: "thread_caught_up",
        subId,
        threadId: "t-bot-1",
        cursor: { epoch: "e1", seq: 4 },
      });
    });

    // Scoped [data-v1] boundary wraps the timeline and unified BotChat V1ThreadComposer (variant="bot").
    const timeline = host.querySelector('[data-bot-timeline="t-bot-1"]');
    expect(timeline).not.toBeNull();
    expect(timeline?.hasAttribute("data-v1")).toBe(true);
    expect(timeline?.querySelector("[data-bot-calm-timeline]")).not.toBeNull();
    const composer = host.querySelector<HTMLElement>('[data-goat2-composer][data-composer-variant="bot"]');
    expect(composer).not.toBeNull();
    // Keeps v1's two-row composer structure (no single-row compact pill mode), with 1-line resting editor
    expect(composer?.hasAttribute("data-composer-layout")).toBe(false);
    const surface = composer?.querySelector<HTMLElement>('[data-chat-composer-surface="true"]');
    const body = surface?.querySelector<HTMLElement>('[data-chat-composer-body="true"]');
    const footer = surface?.querySelector<HTMLElement>('[data-chat-composer-footer="true"]');
    expect(body).not.toBeNull();
    expect(footer).not.toBeNull();
    expect(body?.parentElement).toBe(surface);
    expect(footer?.parentElement).toBe(surface);
    // No visible stash/bookmark footer button at rest (42a33f90694)
    expect(composer?.querySelector('[data-composer-stash-button="true"]')).toBeNull();
    expect(composer?.querySelector('[aria-label="Runtime mode"]')).not.toBeNull();
    // No provider quota ring — context usage ring only
    expect(composer?.querySelector("[data-provider-quota-ring]")).toBeNull();
    const textbox = composer?.querySelector<HTMLElement>('[role="textbox"][aria-label="Message GOAT"]');
    expect(textbox).not.toBeNull();
    expect(textbox?.className).toContain("min-h-[22px]");
    expect(textbox?.className).toContain("max-h-52");

    // Populate a non-empty draft via plain-text paste, then verify CJK IME Enter (isComposing & keyCode === 229)
    // does NOT submit while a normal Enter DOES emit send_input.
    const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(pasteEvent, "clipboardData", {
      value: {
        getData: (type: string) => (type === "text/plain" ? "안녕하세요" : ""),
        files: [],
        items: [],
        types: ["text/plain"],
      },
    });
    act(() => {
      textbox!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }),
      );
      textbox!.dispatchEvent(pasteEvent);
    });
    expect(textbox!.textContent).toContain("안녕하세요");

    const sentBeforeIme = transport.sent.filter((f) => f.type === "send_input").length;
    await act(async () => {
      textbox!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", isComposing: true, bubbles: true, cancelable: true }),
      );
      textbox!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, bubbles: true, cancelable: true }),
      );
      await Promise.resolve();
    });
    expect(transport.sent.filter((f) => f.type === "send_input").length).toBe(sentBeforeIme);

    // Normal Enter on the non-empty draft emits send_input
    await act(async () => {
      textbox!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    const sendFrames = transport.sent.filter((f) => f.type === "send_input");
    expect(sendFrames.length).toBe(sentBeforeIme + 1);
    const lastSent = sendFrames.at(-1);
    expect(lastSent?.type === "send_input" ? lastSent.text : null).toBe("안녕하세요");

    // Bot chat triggers: / lists bot commands (no coding-only plan/default/side/fork), and an unknown
    // /command still goes to the bot as written instead of being refused.
    const pasteText = (value: string) => {
      const event = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
      Object.defineProperty(event, "clipboardData", {
        value: {
          getData: (type: string) => (type === "text/plain" ? value : ""),
          files: [],
          items: [],
          types: ["text/plain"],
        },
      });
      act(() => {
        textbox!.dispatchEvent(
          new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }),
        );
        textbox!.dispatchEvent(event);
      });
    };
    pasteText("/");
    await act(async () => {
      // The first trigger lazy-loads ComposerTriggerMenu behind a null Suspense fallback.
      await vi.dynamicImportSettled();
    });
    const menuText = document.body.querySelector('[data-composer-trigger-menu], [role="listbox"]')?.textContent ?? "";
    expect(menuText).toContain("/model");
    for (const codingOnly of ["/plan", "/default", "/side", "/fork"]) expect(menuText).not.toContain(codingOnly);
    pasteText("foo");
    expect(textbox!.textContent).toBe("/foo");
    await act(async () => {
      textbox!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await Promise.resolve();
    });
    const afterCommand = transport.sent.filter((f) => f.type === "send_input");
    expect(afterCommand.length).toBe(sentBeforeIme + 2);
    const commandSent = afterCommand.at(-1);
    expect(commandSent?.type === "send_input" ? commandSent.text : null).toBe("/foo");

    // Stop button is shown while running and dispatches stop_thread
    const stopBtn = host.querySelector<HTMLElement>("[data-bot-stop]");
    expect(stopBtn).not.toBeNull();
    act(() => stopBtn!.click());
    expect(transport.sent.some((f) => f.type === "stop_thread" && f.threadId === "t-bot-1")).toBe(true);

    // Queued message banner renders waiting message with Steer/Delete actions
    expect(host.textContent).toContain("Then deploy staging");
    const deleteQueued = host.querySelector<HTMLElement>('[aria-label="Delete queued message"]');
    expect(deleteQueued).not.toBeNull();
    act(() => deleteQueued!.click());
    expect(transport.sent.some((f) => f.type === "cancel_queued" && f.inputId === "in-2")).toBe(true);

    // BotChat sends mark_read for its visible local bot thread so host unread state stays synced.
    expect(transport.sent.some((f) => f.type === "mark_read" && f.threadId === "t-bot-1")).toBe(true);

    // Context usage ring receives live store.usage snapshot (20% used)
    const ringBtn = host.querySelector<HTMLButtonElement>("[data-context-usage-ring] button");
    expect(ringBtn?.getAttribute("aria-label")).toBe("Context window 20% used");

    // Host drop surfaces calm host-crash banner
    act(() => transport.setState("closed"));
    expect(host.querySelector('[data-status-banner="host-crash"]')).not.toBeNull();
  });

  it("WorkerPanel renders assistant answers with V1BotMarkdown (formatted HTML, not raw markdown)", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const workerCard = makeCard("t-worker-1", { kind: "worker", title: "Review PR #42", status: "idle" });
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards")!;
    if (cardsSub.type === "subscribe_cards") {
      transport.emit({ type: "card_changed", subId: cardsSub.subId, card: workerCard });
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    }

    const host = mount(
      client,
      createElement(WorkerPanel, { threadId: "t-worker-1", onBack: vi.fn(), onOpen: vi.fn() }),
    );
    const threadSub = transport.sent.find((f) => f.type === "subscribe_thread");
    const subId = threadSub?.type === "subscribe_thread" ? threadSub.subId : "";

    act(() => {
      transport.emit({
        type: "thread_event",
        subId,
        threadId: "t-worker-1",
        line: makeLine(1, "2026-11-30T00:00:00.000Z", {
          type: "item.completed",
          runId: "r-w1",
          engineLocator: null,
          item: makeItem("t-worker-1", "r-w1", "msg-w1", "2026-11-30T00:00:00.000Z", {
            type: "assistant_message",
            messageId: "msg-w1",
            text: "Found **2 issues** in `auth.ts`.",
            streaming: false,
          }),
        }),
      });
      transport.emit({
        type: "thread_caught_up",
        subId,
        threadId: "t-worker-1",
        cursor: { epoch: "e1", seq: 1 },
      });
    });

    const panel = host.querySelector('[data-worker-panel="t-worker-1"]');
    expect(panel?.querySelector("[data-bot-markdown]")).not.toBeNull();
    expect(panel?.querySelector("strong")?.textContent).toBe("2 issues");
    expect(panel?.querySelector("code")?.textContent).toBe("auth.ts");
  });
});

describe("Bot-Perf-UX-2: an unrelated card never re-renders the bot chat or its face", () => {
  function setup() {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const card = makeCard("t-bot-1", { status: "idle" });
    const worker = makeCard("t-worker", { kind: "worker", title: "Worker", parent: { threadId: "t-bot-1" } as ThreadCard["parent"], status: "idle" });
    const other = makeCard("t-other", { kind: "user", title: "Elsewhere", status: "idle" });
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards")!;
    const subId = cardsSub.type === "subscribe_cards" ? cardsSub.subId : "";
    const emitCard = (next: ThreadCard) => transport.emit({ type: "card_changed", subId, card: next });
    emitCard(card);
    emitCard(worker);
    emitCard(other);
    transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e1", cardSeq: 3 } });
    const bot: BotRowData = { botId: "main", name: "GOAT", purpose: "", role: "main", face: { shape: "squircle", color: "goat", goat: true }, threadId: card.id, card, state: "idle", line: "", updatedAt: card.updatedAt };
    return { transport, client, card, worker, other, bot, emitCard };
  }

  it("BotChat and Face commit 0 times for another thread's card change, and still follow their own worker", async () => {
    const { client, worker, other, bot, emitCard } = setup();
    const commits = { chat: 0, face: 0 };
    mount(client, <>
      <Profiler id="chat" onRender={() => { commits.chat++; }}><BotChat bot={bot} onOpenTask={vi.fn()} /></Profiler>
      <Profiler id="face" onRender={() => { commits.face++; }}><Face bot={bot} size={20} /></Profiler>
    </>);
    await act(async () => {});
    commits.chat = 0;
    commits.face = 0;
    for (let i = 2; i <= 6; i++) {
      await act(async () => {
        emitCard({ ...other, status: i % 2 === 0 ? "running" : "idle", updatedAt: `2026-11-30T00:00:0${i}Z`, cardSeq: i + 2 });
        // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
        await new Promise((resolve) => setTimeout(resolve, 170));
      });
    }
    expect(commits).toEqual({ chat: 0, face: 0 });
    // The bot's own worker starting still reaches both (the face shows the work).
    await act(async () => {
      emitCard({ ...worker, status: "running", updatedAt: "2026-11-30T00:00:09Z", cardSeq: 20 });
      // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
      await new Promise((resolve) => setTimeout(resolve, 170));
    });
    expect(commits.chat).toBeGreaterThan(0);
    expect(commits.face).toBeGreaterThan(0);
  });

  it("Face reads its workers from the shared card index, never scanning every card on a store notify", async () => {
    const { transport, client, bot } = setup();
    const faces = Array.from({ length: 12 }, (_, i) => <Face key={i} bot={bot} size={20} />);
    mount(client, <>{faces}</>);
    await act(async () => {});
    const cards = client.getSnapshot().state.cards;
    const values = vi.spyOn(Object, "values");
    try {
      // A store notify that leaves the cards map as it is (the connection drops and returns).
      await act(async () => { transport.setState("closed"); });
      await act(async () => { transport.setState("open"); });
      expect(client.getSnapshot().state.cards).toBe(cards);
      expect(values.mock.calls.filter(([arg]) => arg === cards)).toHaveLength(0);
    } finally {
      values.mockRestore();
    }
  });
});
