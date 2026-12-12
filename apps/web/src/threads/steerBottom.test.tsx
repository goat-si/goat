// @vitest-environment jsdom
// Owner report 2026-12-07 (lane ST): a steer sent while a turn ran landed up among the reasoning rows instead of at the
// bottom, and what the agent produced after it did not show below it. Expected (GOAT 1, Codex, Antigravity): the bubble
// shows at the bottom the moment it is sent, below everything already on screen (the text streaming then included), and
// every row the agent produces after it shows below it, live. These tests drive the real ThreadColumn through the host's
// frames and check the order a person sees after every step (host/firstSeen.ts, v1/seam/goat2/timeline/steerOrder.ts).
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

const THREAD = "t-steer-bottom";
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

function mount(transport: TestTransport, client: HostClient, patch: Partial<ThreadCard> = {}) {
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  act(() => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date(AT) }}>
        <ProvidersProvider port={null}>
          <ThreadColumn card={makeCard(patch)} onStarted={() => {}} />
        </ProvidersProvider>
      </HostProvider>,
    );
  });
  cleanup = () => { act(() => root.unmount()); el.remove(); };
  return el;
}

function seedCard(transport: TestTransport, patch: Partial<ThreadCard> = {}) {
  const sub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!sub || sub.type !== "subscribe_cards") throw new Error("no cards subscription");
  transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard(patch) });
  transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
}

function threadSub(transport: TestTransport): string {
  const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread" && f.threadId === THREAD);
  if (!sub) throw new Error("no thread subscription");
  return sub.subId;
}

function emitLine(transport: TestTransport, event: ThreadEvent, at: string = AT) {
  seq += 1;
  act(() => {
    transport.emit({ type: "thread_event", subId: threadSub(transport), threadId: THREAD, line: { seq, at, ...event } as never });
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


function textAppend(transport: TestTransport, itemId: string, offset: number, text: string, streamKind?: string) {
  act(() => {
    transport.emit({ type: "text_append", subId: threadSub(transport), threadId: THREAD, itemId, offset, text, ...(streamKind ? { streamKind } : {}) } as never);
  });
}

function itemStarted(transport: TestTransport, item: ReturnType<typeof turnItem>) {
  act(() => { transport.emit({ type: "item_started", subId: threadSub(transport), threadId: THREAD, item } as never); });
}

function turnItem(id: string, type: string, extra: Record<string, unknown>, startedAt: string = AT, status = "completed") {
  return {
    id, threadId: THREAD, runId: "r-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
    ordinal: 0, status, title: null, startedAt, completedAt: status === "completed" ? startedAt : null, updatedAt: startedAt, type, ...extra,
  };
}

const completed = (transport: TestTransport, item: ReturnType<typeof turnItem>, at: string = AT) =>
  emitLine(transport, { type: "item.completed", runId: "r-1", item } as ThreadEvent, at);

/** Markers in the rows' text, in the order the rows show (rows without a marker are left out). */
const MARKERS = ["Start the work", "Early thought", "Answer before", "Report before", "STEER", "Late thought", "Answer after", "earlyprobe", "lateprobe"] as const;
function order(el: HTMLElement): string[] {
  const rows = [...el.querySelectorAll<HTMLElement>("[data-timeline-row-kind]")];
  const out: string[] = [];
  for (const row of rows) {
    const text = row.textContent ?? "";
    for (const marker of MARKERS) if (text.includes(marker) && !out.includes(marker)) out.push(marker);
  }
  return out;
}
const lastRowKind = (el: HTMLElement) => [...el.querySelectorAll<HTMLElement>("[data-timeline-row-kind]")].at(-1)?.getAttribute("data-timeline-row-kind");

function setup(patch: Partial<ThreadCard> = {}) {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  seedCard(transport, patch);
  const el = mount(transport, client, patch);
  return { transport, client, el };
}

describe("a steer lands at the bottom and the work after it shows below it (owner 2026-12-07, lane ST)", () => {
  it("my steer mid-answer: at the bottom at once, the answer in flight stays above it, later rows go below it, through every host step", () => {
    const { transport, client, el } = setup();
    startRunningThread(transport);
    completed(transport, turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }));
    textAppend(transport, "m-1", 0, "Answer before the steer");
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before"]);

    let crid = "";
    act(() => { crid = client.sendMessage({ threadId: THREAD }, "STEER: use the small chip", "steer").clientRequestId; });
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);

    // The engine has not taken the steer yet and starts thinking again: that shows below the steer.
    textAppend(transport, "rs-2", 0, "Late thought", "reasoning_text");
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);
    expect(lastRowKind(el)).toBe("work-live");

    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER: use the small chip", clientRequestId: crid } as ThreadEvent);
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);
    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent);
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);
    // Logged: the bubble stays where it was (no jump above the answer that was streaming).
    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);

    // The answer in flight finishes after the steer: it stays above it, whole.
    textAppend(transport, "m-1", 23, " and its last words");
    completed(transport, turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer and its last words", streaming: false }));
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);

    completed(transport, turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }));
    textAppend(transport, "m-2", 0, "Answer after the steer");
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought", "Answer after"]);
    expect(lastRowKind(el)).toBe("message");
  });

  it("a steer from another device: below the streaming answer when it arrives, and the rows after it below it", () => {
    const { transport, el } = setup();
    startRunningThread(transport);
    completed(transport, turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }));
    textAppend(transport, "m-1", 0, "Answer before the steer");

    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER from the phone", clientRequestId: "c-phone" } as ThreadEvent);
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);
    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent);
    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER"]);

    completed(transport, turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer", streaming: false }));
    textAppend(transport, "rs-2", 0, "Late thought", "reasoning_text");
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);
  });

  it("tool rows: one running before the steer stays above it, one started after it shows below it", () => {
    const { transport, client, el } = setup();
    startRunningThread(transport);
    itemStarted(transport, turnItem("cmd-1", "command_execution", { input: "earlyprobe --once" }, AT, "running"));
    act(() => { client.sendMessage({ threadId: THREAD }, "STEER: stop after this", "steer"); });
    itemStarted(transport, turnItem("cmd-2", "command_execution", { input: "lateprobe --once" }, AT, "running"));
    expect(order(el)).toEqual(["Start the work", "earlyprobe", "STEER", "lateprobe"]);
    expect(lastRowKind(el)).toBe("work-live");

    completed(transport, turnItem("cmd-1", "command_execution", { input: "earlyprobe --once", exitCode: 0 }));
    expect(order(el)).toEqual(["Start the work", "earlyprobe", "STEER", "lateprobe"]);
  });

  it("a reopened thread: an item the engine started before the steer stays above it, one started after shows below it", () => {
    const { transport, el } = setup();
    const t0 = "2026-12-07T11:33:00.000Z";
    const tSteer = "2026-12-07T11:33:05.000Z";
    const tLate = "2026-12-07T11:33:07.000Z";
    emitLine(transport, { type: "input.accepted", inputId: "i-0", from: { kind: "user" }, mode: "followup", text: "Start the work", clientRequestId: "c-0" } as ThreadEvent, t0);
    emitLine(transport, { type: "run.started", runId: "r-1", inputIds: ["i-0"], generation: 1, engineRef: null } as ThreadEvent, t0);
    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER sent earlier", clientRequestId: "c-s" } as ThreadEvent, tSteer);
    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent, tSteer);
    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent, tSteer);
    completed(transport, turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer", streaming: false }, t0), tLate);
    completed(transport, turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }, tLate), tLate);
    act(() => { transport.emit({ type: "thread_caught_up", subId: threadSub(transport), threadId: THREAD, cursor: { epoch: "e1", seq } }); });
    expect(order(el)).toEqual(["Start the work", "Answer before", "STEER", "Late thought"]);
  });


  it("a forked thread (inherited history composed): the same order, in the fork's own ids", () => {
    const parent = "t-steer-parent";
    const { transport, client, el } = setup({ forkedFrom: { threadId: parent, epoch: "e0", seq: 4, runId: "p-1" } } as Partial<ThreadCard>);
    emitLine(transport, { type: "input.accepted", inputId: "i-0", from: { kind: "user" }, mode: "followup", text: "Start the work", clientRequestId: "c-0" } as ThreadEvent);
    emitLine(transport, { type: "run.started", runId: "r-1", inputIds: ["i-0"], generation: 1, engineRef: null } as ThreadEvent);
    const parentLine = (s: number, event: Record<string, unknown>) => ({ v: 1, seq: s, at: AT, ...event });
    act(() => {
      transport.emit({
        type: "thread_caught_up", subId: threadSub(transport), threadId: THREAD, cursor: { epoch: "e1", seq },
        inheritedHistory: { status: "resolved", segments: [{ threadId: parent, epoch: "e0", through: 4, contextLines: [], lines: [
          parentLine(1, { type: "input.accepted", inputId: "p-in", from: { kind: "user" }, mode: "followup", text: "Parent question", clientRequestId: "c-p" }),
          parentLine(2, { type: "run.started", runId: "p-1", inputIds: ["p-in"], generation: 1, engineRef: null }),
          parentLine(3, { type: "item.completed", runId: "p-1", item: { ...turnItem("p-m", "assistant_message", { messageId: "p-m", text: "Parent answer", streaming: false }), threadId: parent, runId: "p-1" } }),
          parentLine(4, { type: "run.finished", runId: "p-1", outcome: "completed" }),
        ] }] },
      } as never);
    });
    completed(transport, turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }));
    textAppend(transport, "m-1", 0, "Answer before the steer");
    expect(el.textContent).toContain("Parent answer");

    let crid = "";
    act(() => { crid = client.sendMessage({ threadId: THREAD }, "STEER: in the fork", "steer").clientRequestId; });
    textAppend(transport, "rs-2", 0, "Late thought", "reasoning_text");
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);

    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER: in the fork", clientRequestId: crid } as ThreadEvent);
    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent);
    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought"]);

    completed(transport, turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer", streaming: false }));
    completed(transport, turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }));
    textAppend(transport, "m-2", 0, "Answer after the steer");
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought", "Answer after"]);
  });

  it("the finished run keeps the order: the work before the steer above it, the work after it below it", () => {
    const { transport, client, el } = setup();
    startRunningThread(transport);
    completed(transport, turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }));
    textAppend(transport, "m-1", 0, "Answer before the steer");
    let crid = "";
    act(() => { crid = client.sendMessage({ threadId: THREAD }, "STEER: one more thing", "steer").clientRequestId; });
    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER: one more thing", clientRequestId: crid } as ThreadEvent);
    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent);
    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    textAppend(transport, "rs-2", 0, "Late thought", "reasoning_text");
    completed(transport, turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer", streaming: false }));
    completed(transport, turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }));
    completed(transport, turnItem("m-2", "assistant_message", { messageId: "m-2", text: "Answer after the steer", streaming: false, phase: "final_answer" }));
    emitLine(transport, { type: "run.finished", runId: "r-1", outcome: "completed" } as ThreadEvent);
    // Folded: the work before the steer under "Worked for" above it, the work after it under its own fold below it.
    const rows = [...el.querySelectorAll<HTMLElement>("[data-timeline-row-kind]")].map((row) => {
      const kind = row.getAttribute("data-timeline-row-kind");
      const text = row.textContent ?? "";
      return kind === "message" ? MARKERS.find((m) => text.includes(m)) ?? kind : kind;
    });
    expect(rows).toEqual(["Start the work", "turn-fold", "STEER", "turn-fold", "Answer after"]);
    // Opened, each fold holds its own side of the steer.
    for (const fold of [...el.querySelectorAll<HTMLElement>('[data-timeline-row-kind="turn-fold"] button')]) act(() => fold.click());
    expect(order(el)).toEqual(["Start the work", "Early thought", "Answer before", "STEER", "Late thought", "Answer after"]);
  });

  it("retains a pre-steer final_answer reply visible above the steer without an empty Worked fold", () => {
    const { transport, client, el } = setup();
    startRunningThread(transport);
    textAppend(transport, "m-1", 0, "Answer before the steer");
    let crid = "";
    act(() => { crid = client.sendMessage({ threadId: THREAD }, "STEER: follow up", "steer").clientRequestId; });
    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER: follow up", clientRequestId: crid } as ThreadEvent);
    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent);
    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    completed(transport, turnItem("m-1", "assistant_message", { messageId: "m-1", text: "Answer before the steer", streaming: false, phase: "final_answer" }));
    textAppend(transport, "rs-2", 0, "Late thought", "reasoning_text");
    completed(transport, turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }));
    completed(transport, turnItem("m-2", "assistant_message", { messageId: "m-2", text: "Answer after the steer", streaming: false, phase: "final_answer" }));
    emitLine(transport, { type: "run.finished", runId: "r-1", outcome: "completed" } as ThreadEvent);

    const rows = [...el.querySelectorAll<HTMLElement>("[data-timeline-row-kind]")].map((row) => {
      const kind = row.getAttribute("data-timeline-row-kind");
      const text = row.textContent ?? "";
      return kind === "message" ? MARKERS.find((m) => text.includes(m)) ?? kind : kind;
    });
    // Pre-steer final_answer stays visible with NO empty turn-fold; post-steer reasoning folds under its own turn-fold.
    expect(rows).toEqual(["Start the work", "Answer before", "STEER", "turn-fold", "Answer after"]);
  });

  it("keeps contiguous unphased trailing assistant replies visible outside Worked fold while folding explicit commentary", () => {
    const { transport, el } = setup();
    startRunningThread(transport);
    completed(transport, turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }));
    completed(transport, turnItem("m-commentary", "assistant_message", { messageId: "m-commentary", text: "Checking deploy status...", streaming: false, phase: "commentary" }));
    completed(transport, turnItem("m-main", "assistant_message", { messageId: "m-main", text: "Main multi-section report", streaming: false }));
    completed(transport, turnItem("m-tail", "assistant_message", { messageId: "m-tail", text: "Deploy complete.", streaming: false, phase: "final_answer" }));
    emitLine(transport, { type: "run.finished", runId: "r-1", outcome: "completed" } as ThreadEvent);

    const visibleTexts = [...el.querySelectorAll<HTMLElement>('[data-timeline-row-kind="message"]')].map(
      (row) => row.textContent ?? "",
    );
    expect(visibleTexts.some((t) => t.includes("Main multi-section report"))).toBe(true);
    expect(visibleTexts.some((t) => t.includes("Deploy complete."))).toBe(true);
    expect(visibleTexts.some((t) => t.includes("Checking deploy status..."))).toBe(false);
    expect(el.querySelectorAll('[data-timeline-row-kind="turn-fold"]').length).toBe(1);
  });

  it("keeps an unphased substantive reply from before the steer visible once the run folds", () => {
    const { transport, client, el } = setup();
    startRunningThread(transport);
    completed(transport, turnItem("rs-1", "reasoning", { text: "Early thought", streaming: false }));
    const report = "Report before the steer:\n- the cache is stale\n- the lock is never released";
    completed(transport, turnItem("m-1", "assistant_message", { messageId: "m-1", text: report, streaming: false }));
    completed(transport, turnItem("c-1", "command_execution", { input: "ls", exitCode: 0, output: "ok" }));
    let crid = "";
    act(() => { crid = client.sendMessage({ threadId: THREAD }, "STEER: check the lock too", "steer").clientRequestId; });
    emitLine(transport, { type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "STEER: check the lock too", clientRequestId: crid } as ThreadEvent);
    emitLine(transport, { type: "input.steering", inputId: "i-s", runId: "r-1" } as ThreadEvent);
    emitLine(transport, { type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" } as ThreadEvent);
    completed(transport, turnItem("rs-2", "reasoning", { text: "Late thought", streaming: false }));
    completed(transport, turnItem("m-2", "assistant_message", { messageId: "m-2", text: "Answer after the steer", streaming: false, phase: "final_answer" }));
    emitLine(transport, { type: "run.finished", runId: "r-1", outcome: "completed" } as ThreadEvent);
    // The thoughts fold; the report stays above the steer it was written before.
    expect(order(el)).toEqual(["Start the work", "Report before", "STEER", "Answer after"]);
  });
});

