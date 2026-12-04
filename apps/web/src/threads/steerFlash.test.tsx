// @vitest-environment jsdom
// Owner report 2026-12-04: a steer sent while a turn runs flashed a full-width "Queued" banner with a "Steer" button for
// a moment before the message showed in the timeline. GOAT 1 kept the message in the timeline as its optimistic bubble
// with a small inline "Steer" marker (v1 useComposerSend.ts:1236-1238, UserMessageIntentMarker.tsx). These tests drive
// the real ThreadColumn through the host's steer sequence (input.accepted -> input.steering -> input.delivered) and
// check what a person sees after every line.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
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
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : (props.ListFooterComponent ?? null),
    );
  },
}));

import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, LogLine, ThreadCard } from "../host/wire.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { ThreadColumn } from "./ThreadMode.tsx";
import { STEER_HANDOFF_GRACE_MS } from "../host/steerHandoff.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

/** One log event as the host writes it: a line without its seq and at. */
type ThreadEvent = LogLine extends infer L ? (L extends LogLine ? Omit<L, "seq" | "at"> : never) : never;

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() {}
}

const THREAD = "t-steer";
const AT = "2026-12-04T03:40:00Z";

function makeCard(patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id: THREAD, kind: "user", title: "Steer thread", projectId: null, botId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "running", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
    followUpMode: "steer", archivedAt: null, updatedAt: AT, epoch: "e1", appliedSeq: 1, cardSeq: 1, ...patch,
  } as ThreadCard;
}

let cleanup: (() => void) | null = null;
let seq = 0;

function mount(transport: TestTransport, client: HostClient) {
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  act(() => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date(AT) }}>
        <ProvidersProvider port={null}>
          <ThreadColumn card={makeCard()} onStarted={() => {}} />
        </ProvidersProvider>
      </HostProvider>,
    );
  });
  cleanup = () => { act(() => root.unmount()); el.remove(); };
  return el;
}

function seedCard(transport: TestTransport) {
  const sub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!sub || sub.type !== "subscribe_cards") throw new Error("no cards subscription");
  transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard() });
  transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
}

function threadSub(transport: TestTransport): string {
  const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.threadId === THREAD);
  if (!sub) throw new Error("no thread subscription");
  return sub.subId;
}

function emitLine(transport: TestTransport, event: ThreadEvent) {
  seq += 1;
  act(() => {
    transport.emit({ type: "thread_event", subId: threadSub(transport), threadId: THREAD, line: { seq, at: AT, ...event } as never });
  });
}

/** A run is going: the first message started it and the agent answered. */
function startRunningThread(transport: TestTransport) {
  emitLine(transport, { type: "input.accepted", inputId: "i-0", from: { kind: "user" }, mode: "followup", text: "Start the work", clientRequestId: "c-0" } as ThreadEvent);
  emitLine(transport, { type: "run.started", runId: "r-1", inputIds: ["i-0"], generation: 1, engineRef: null } as ThreadEvent);
  act(() => {
    transport.emit({ type: "thread_caught_up", subId: threadSub(transport), threadId: THREAD, cursor: { epoch: "e1", seq } });
  });
}

/** What a person sees: the queue banner, and every timeline bubble that shows the given text. */
function view(el: HTMLElement, text: string) {
  const banner = el.querySelector('[aria-label="Collapse queued messages"], [aria-label="Expand queued messages"]');
  const bubbles = [...el.querySelectorAll<HTMLElement>('[data-timeline-row-kind="message"]')].filter((row) => row.textContent?.includes(text));
  return {
    banner: banner !== null,
    queueRowSteerButtons: el.querySelectorAll('[aria-label="Steer now"]').length,
    bubbles: bubbles.length,
    steerMarkers: bubbles.map((row) => row.querySelector("[data-user-message-intent]")?.getAttribute("data-user-message-intent") ?? null),
    messageIds: bubbles.map((row) => row.getAttribute("data-message-id")),
  };
}

const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;

beforeEach(() => {
  seq = 0;
  // Frames publish on the next animation frame; run it at once so each emitted line is one rendered step.
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  }) as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = vi.fn() as unknown as typeof cancelAnimationFrame;
  window.localStorage.clear();
  document.body.innerHTML = "";
  window.matchMedia = vi.fn((query: string) => ({
    matches: false, media: query, onchange: null, addEventListener: vi.fn(), removeEventListener: vi.fn(),
    addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn(() => false),
  })) as unknown as typeof window.matchMedia;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.useRealTimers();
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
});

describe("a steer into the running turn shows in place (owner 2026-12-04 steer flash)", () => {
  it("a steer from another client: no queue banner at any step, one bubble with the inline Steer marker throughout", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    seedCard(transport);
    const el = mount(transport, client);
    startRunningThread(transport);
    const text = "Also check the mobile composer";

    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text, clientRequestId: "c-s" } as ThreadEvent);
    expect(view(el, text)).toEqual({ banner: false, queueRowSteerButtons: 0, bubbles: 1, steerMarkers: ["steer"], messageIds: ["req:c-s"] });

    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent);
    expect(view(el, text)).toEqual({ banner: false, queueRowSteerButtons: 0, bubbles: 1, steerMarkers: ["steer"], messageIds: ["req:c-s"] });

    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    expect(view(el, text)).toEqual({ banner: false, queueRowSteerButtons: 0, bubbles: 1, steerMarkers: ["steer"], messageIds: ["req:c-s"] });
  });

  it("my own steer: the outbox bubble already carries the Steer marker and stays one bubble through accept, steering and delivery", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    seedCard(transport);
    const el = mount(transport, client);
    startRunningThread(transport);
    const text = "Use the smaller chip";

    let crid = "";
    act(() => { crid = client.sendMessage({ threadId: THREAD }, text, "steer").clientRequestId; });
    expect(view(el, text)).toEqual({ banner: false, queueRowSteerButtons: 0, bubbles: 1, steerMarkers: ["steer"], messageIds: ["req:" + crid] });

    emitLine(transport, { type: "input.accepted", inputId: "i-own", from: { kind: "user" }, mode: "steer", text, clientRequestId: crid } as ThreadEvent);
    expect(view(el, text)).toEqual({ banner: false, queueRowSteerButtons: 0, bubbles: 1, steerMarkers: ["steer"], messageIds: ["req:" + crid] });

    emitLine(transport, { type: "input.steering", inputId: "i-own", runId: "r-1" } as ThreadEvent);
    expect(view(el, text)).toEqual({ banner: false, queueRowSteerButtons: 0, bubbles: 1, steerMarkers: ["steer"], messageIds: ["req:" + crid] });

    emitLine(transport, { type: "input.delivered", inputId: "i-own", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    expect(view(el, text)).toEqual({ banner: false, queueRowSteerButtons: 0, bubbles: 1, steerMarkers: ["steer"], messageIds: ["req:" + crid] });
  });

  it("a child report steered into the run never opens the queue banner", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    seedCard(transport);
    const el = mount(transport, client);
    startRunningThread(transport);
    const text = "Child finished: 3 files changed";

    emitLine(transport, { type: "input.accepted", inputId: "i-c", from: { kind: "child", threadId: "t-child" }, mode: "steer", text, clientRequestId: "child:1" } as ThreadEvent);
    expect(view(el, text).banner).toBe(false);
    emitLine(transport, { type: "input.steering", inputId: "i-c", runId: "r-1" } as ThreadEvent);
    expect(view(el, text).banner).toBe(false);
    emitLine(transport, { type: "input.delivered", inputId: "i-c", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    expect(view(el, text).banner).toBe(false);
  });

  it("a steer the host keeps queued (no input.steering follows) moves to the queue banner after the hand-off grace", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    seedCard(transport);
    const el = mount(transport, client);
    startRunningThread(transport);
    const text = "Queue this for the next turn";

    emitLine(transport, { type: "input.accepted", inputId: "i-q", from: { kind: "user" }, mode: "steer", text, clientRequestId: "c-q" } as ThreadEvent);
    expect(view(el, text)).toMatchObject({ banner: false, bubbles: 1 });

    act(() => { vi.advanceTimersByTime(STEER_HANDOFF_GRACE_MS + 50); });
    expect(view(el, text)).toMatchObject({ banner: true, queueRowSteerButtons: 1, bubbles: 0 });
  });

  it("a steer already waiting in the queue when the thread opens shows in the banner at once", () => {
    const transport = new TestTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    seedCard(transport);
    const text = "Waiting since before this view opened";
    const el = mount(transport, client);
    emitLine(transport, { type: "input.accepted", inputId: "i-0", from: { kind: "user" }, mode: "followup", text: "Start the work", clientRequestId: "c-0" } as ThreadEvent);
    emitLine(transport, { type: "run.started", runId: "r-1", inputIds: ["i-0"], generation: 1, engineRef: null } as ThreadEvent);
    emitLine(transport, { type: "input.accepted", inputId: "i-old", from: { kind: "user" }, mode: "steer", text, clientRequestId: "c-old" } as ThreadEvent);
    act(() => {
      transport.emit({ type: "thread_caught_up", subId: threadSub(transport), threadId: THREAD, cursor: { epoch: "e1", seq } });
    });
    expect(view(el, text)).toMatchObject({ banner: true, queueRowSteerButtons: 1, bubbles: 0 });
  });
});

