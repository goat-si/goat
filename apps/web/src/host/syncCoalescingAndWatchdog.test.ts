// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { item, line } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";
import { apply, applyBatch, emptyState, emptyThread, type HostState } from "./store.ts";
import {
  DEFAULT_UNANSWERED_REQUEST_TIMEOUT_MS,
  frameExpectsResponse,
  WebSocketTransport,
  type ConnectionState,
  type Transport,
} from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) {
    this.sent.push(f);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frames.add(cb);
    return () => this.frames.delete(cb);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.states.add(cb);
    return () => this.states.delete(cb);
  }
  close() {
    this.state = "closed";
  }
  open() {
    this.state = "open";
    for (const cb of this.states) cb("open");
  }
  emit(f: HostFrame) {
    for (const cb of this.frames) cb(f);
  }
}

class FakeWebSocket {
  static OPEN = 1;
  static instances: FakeWebSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  constructor(_url: string) {
    FakeWebSocket.instances.push(this);
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  close() {
    this.readyState = 3;
    this.onclose?.();
  }
  send(data: string) {
    this.sent.push(data);
  }
  receive(frame: unknown) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
}

const AT = "2026-12-01T12:00:00.000Z";

function buildReplayFrames(threadId: string, subId: string, turnCount: number): HostFrame[] {
  const frames: HostFrame[] = [];
  let seq = 1;
  for (let t = 1; t <= turnCount; t++) {
    const inputId = `in-${t}`;
    const runId = `run-${t}`;
    frames.push(
      {
        type: "thread_event",
        subId,
        threadId,
        line: line(seq++, AT, {
          type: "input.accepted",
          inputId,
          from: { kind: "user" },
          mode: "followup",
          text: `Prompt ${t}`,
          clientRequestId: `cr-${t}`,
        }),
      },
      {
        type: "thread_event",
        subId,
        threadId,
        line: line(seq++, AT, {
          type: "run.started",
          runId,
          inputIds: [inputId],
          generation: t,
          engineRef: null,
        }),
      },
      {
        type: "thread_event",
        subId,
        threadId,
        line: line(seq++, AT, {
          type: "item.completed",
          runId,
          engineLocator: null,
          item: item(threadId, runId, `msg-${t}`, AT, {
            type: "assistant_message",
            messageId: `m-${t}`,
            text: `Answer ${t}`,
            streaming: false,
          } as never),
        }),
      },
      {
        type: "thread_event",
        subId,
        threadId,
        line: line(seq++, AT, {
          type: "run.finished",
          runId,
          outcome: "completed",
        }),
      },
    );
  }
  return frames;
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  FakeWebSocket.instances = [];
});

describe("WS catch-up & delta coalescing", () => {
  it("applyBatch produces identical state & outgoing frames to sequential apply in O(N) time", () => {
    const initial: HostState = {
      ...emptyState(),
      cardsSubId: "c1",
      threads: { t1: emptyThread("t1", "s1") },
    };
    const replay = buildReplayFrames("t1", "s1", 300);
    const deltas: HostFrame[] = [];
    let offset = 0;
    for (let i = 0; i < 60; i++) {
      const chunk = `tok${i} `;
      deltas.push({
        type: "text_append",
        subId: "s1",
        threadId: "t1",
        itemId: "live-a",
        offset,
        text: chunk,
        streamKind: "assistant_text",
      });
      offset += chunk.length;
    }
    // Include a gap delta to verify outgoing resync_item equivalence.
    deltas.push({
      type: "text_append",
      subId: "s1",
      threadId: "t1",
      itemId: "live-a",
      offset: offset + 50,
      text: "gap",
      streamKind: "assistant_text",
    });
    const allFrames: HostFrame[] = [
      ...replay,
      ...deltas,
      { type: "thread_caught_up", subId: "s1", threadId: "t1", cursor: { epoch: "e1", seq: replay.length } },
    ];

    // Baseline sequential apply
    const tSeqStart = performance.now();
    let seqState = initial;
    const seqOutgoing: ClientFrame[] = [];
    for (const f of allFrames) {
      const res = apply(seqState, f);
      seqState = res.state;
      if (res.outgoing.length > 0) seqOutgoing.push(...res.outgoing);
    }
    const seqMs = performance.now() - tSeqStart;

    // Batched applyBatch
    const tBatchStart = performance.now();
    const batched = applyBatch(initial, allFrames);
    const batchMs = performance.now() - tBatchStart;

    expect(batched.state).toEqual(seqState);
    expect(batched.outgoing).toEqual(seqOutgoing);
    expect(batched.outgoing).toEqual([{ type: "resync_item", subId: "s1", itemId: "live-a" }]);
    expect(batched.state.threads.t1!.lines.length).toBe(1_200);
    expect(batched.state.threads.t1!.caughtUp).toBe(true);
    expect(batchMs).toBeLessThan(Math.max(seqMs + 50, 100));
    console.info(
      `[syncCoalesceBench] 300-turn replay + 61 deltas (${allFrames.length} frames): before=${allFrames.length} commits (${seqMs.toFixed(2)}ms), after=1 batch commit (${batchMs.toFixed(2)}ms)`,
    );
  });

  it("coalesces a 300-turn thread_event catch-up burst and rapid text_append deltas into single batched flushes", () => {
    const rafQueue: Array<() => void> = [];
    let rafCounter = 0;
    const cancelled = new Set<number>();
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = ++rafCounter;
      rafQueue.push(() => {
        if (!cancelled.has(id)) cb(performance.now());
      });
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      cancelled.add(id);
    });
    const flushRaf = () => {
      const pending = rafQueue.splice(0);
      for (const fn of pending) fn();
    };

    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const stop = client.watchThread("t-300");
    flushRaf();

    const subFrame = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread")
      .at(-1)!;

    let notifications = 0;
    const unsub = client.subscribe(() => {
      notifications += 1;
    });

    // 1) Catch-up burst: 300 turns (1,200 thread_event frames) + thread_caught_up -> 1 single batched flush!
    const replay = buildReplayFrames("t-300", subFrame.subId, 300);
    for (const frame of replay) {
      transport.emit(frame);
    }
    // Still buffered until animation frame or thread_caught_up barrier: zero premature notifications!
    expect(notifications).toBe(0);

    transport.emit({
      type: "thread_caught_up",
      subId: subFrame.subId,
      threadId: "t-300",
      cursor: { epoch: "e1", seq: replay.length },
    });
    flushRaf();

    expect(notifications).toBe(1);
    const snapAfterReplay = client.getSnapshot();
    expect(snapAfterReplay.state.threads["t-300"]!.lines.length).toBe(1_200);
    expect(snapAfterReplay.state.threads["t-300"]!.caughtUp).toBe(true);

    // 2) Streaming delta burst: 100 rapid text_append frames -> 1 single animation-frame flush!
    notifications = 0;
    let offset = 0;
    for (let i = 0; i < 100; i++) {
      const chunk = `w${i} `;
      transport.emit({
        type: "text_append",
        subId: subFrame.subId,
        threadId: "t-300",
        itemId: "stream-1",
        offset,
        text: chunk,
        streamKind: "assistant_text",
      });
      offset += chunk.length;
    }
    expect(notifications).toBe(0);
    flushRaf();
    expect(notifications).toBe(1);
    expect(client.getSnapshot().state.threads["t-300"]!.streaming["stream-1"]!.length).toBe(offset);

    // 3) getSnapshot() synchronously flushes pending frames before returning (never stale!).
    transport.emit({
      type: "text_append",
      subId: subFrame.subId,
      threadId: "t-300",
      itemId: "stream-1",
      offset,
      text: "tail",
      streamKind: "assistant_text",
    });
    expect(client.getSnapshot().state.threads["t-300"]!.streaming["stream-1"]!.endsWith("tail")).toBe(true);

    unsub();
    stop();
    client.close();
  });
});

describe("WebSocketTransport unanswered-request watchdog", () => {
  it("classifies request and subscribe frames accurately vs fire-and-forget frames", () => {
    expect(frameExpectsResponse({ type: "subscribe_cards", subId: "c1", after: null })).toBe(true);
    expect(frameExpectsResponse({ type: "subscribe_thread", subId: "s1", threadId: "t1", after: null })).toBe(true);
    expect(frameExpectsResponse({ type: "read_page", reqId: "r1", threadId: "t1", before: 10, limit: 50 })).toBe(true);
    expect(frameExpectsResponse({ type: "resync_item", subId: "s1", itemId: "i1" })).toBe(true);
    expect(frameExpectsResponse({ type: "pong", at: AT })).toBe(false);
    expect(frameExpectsResponse({ type: "unsubscribe", subId: "s1" })).toBe(false);
    expect(frameExpectsResponse({ type: "terminal_input", terminalId: "term1", data: "ls\n" })).toBe(false);
  });

  it("recycles a silent hung socket after unansweredRequestTimeoutMs without postponing on extra sends", () => {
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeWebSocket);

    const states: ConnectionState[] = [];
    const transport = new WebSocketTransport("ws://localhost:9000/ws", "tok", {
      unansweredRequestTimeoutMs: 5_000,
    });
    transport.onState((s) => states.push(s));

    const first = FakeWebSocket.instances[0]!;
    first.open();
    expect(DEFAULT_UNANSWERED_REQUEST_TIMEOUT_MS).toBe(15_000);

    // Fire-and-forget pong does NOT arm watchdog.
    transport.send({ type: "pong", at: AT });
    vi.advanceTimersByTime(10_000);
    expect(FakeWebSocket.instances).toHaveLength(1);
    expect(first.readyState).toBe(1);

    // Outbound subscribe_thread arms watchdog.
    transport.send({ type: "subscribe_thread", subId: "s1", threadId: "t1", after: null });
    vi.advanceTimersByTime(3_000);
    // Sending another unanswered request does NOT postpone the original deadline.
    transport.send({ type: "read_page", reqId: "req-1", threadId: "t1", before: 100, limit: 50 });
    vi.advanceTimersByTime(1_999);
    expect(FakeWebSocket.instances).toHaveLength(1);

    // At 5,000ms of silence, socket is cleanly recycled once and a fresh socket opens.
    vi.advanceTimersByTime(1);
    expect(first.readyState).toBe(3);
    expect(FakeWebSocket.instances).toHaveLength(2);
    expect(states.slice(-2)).toEqual(["closed", "connecting"]);

    // No duplicate timer fires afterward.
    vi.advanceTimersByTime(2_000);
    expect(FakeWebSocket.instances).toHaveLength(2);
    transport.close();
  });

  it("cancels the watchdog on any inbound frame, suspend, or close", () => {
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeWebSocket);

    const transport = new WebSocketTransport("ws://localhost:9000/ws", "tok", {
      unansweredRequestTimeoutMs: 5_000,
    });
    const ws = FakeWebSocket.instances[0]!;
    ws.open();

    // 1) Any inbound frame cancels the watchdog cleanly.
    transport.send({ type: "read_page", reqId: "req-1", threadId: "t1", before: 50, limit: 20 });
    vi.advanceTimersByTime(4_000);
    ws.receive({ type: "ping", at: AT });
    vi.advanceTimersByTime(20_000);
    expect(FakeWebSocket.instances).toHaveLength(1);
    expect(ws.readyState).toBe(1);

    // 2) Suspend cancels the watchdog cleanly.
    transport.send({ type: "subscribe_cards", subId: "c1", after: null });
    vi.advanceTimersByTime(2_000);
    transport.wake("suspend");
    vi.advanceTimersByTime(20_000);
    expect(FakeWebSocket.instances).toHaveLength(1);
    expect(ws.readyState).toBe(1);

    // 3) close() cancels the watchdog cleanly without opening a replacement socket.
    transport.wake("application-active-probe");
    ws.receive({ type: "ping", at: AT });
    transport.send({ type: "read_page", reqId: "req-2", threadId: "t1", before: 50, limit: 20 });
    transport.close();
    vi.advanceTimersByTime(20_000);
    expect(FakeWebSocket.instances).toHaveLength(1);
  });
});
