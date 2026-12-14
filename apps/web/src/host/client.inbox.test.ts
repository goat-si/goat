import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, DecisionItem, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "closed";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();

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
  open() {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  close() {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
}

function makeInboxItem(index: number): DecisionItem {
  return {
    id: `pending:t-${index}:req-${index}`,
    source: "pending_request",
    kind: "question",
    counted: true,
    dock: { threadId: `t-${index}`, requestId: `req-${index}` },
    from: { threadId: `t-${index}`, threadTitle: `Thread ${index}` },
    title: `Question ${index}`,
    context: "",
    options: [],
    recommended: null,
    expiresAt: null,
    status: "open",
    answer: null,
    answeredBy: null,
    createdAt: "2026-12-06T01:00:00Z",
    updatedAt: "2026-12-06T01:00:00Z",
    humanRequired: true,
    routedTo: "person",
    pending: { threadId: `t-${index}`, requestId: `req-${index}`, questions: [] },
  };
}

function subscribeInboxFrames(transport: ScriptedTransport): Array<Extract<ClientFrame, { type: "subscribe_inbox" }>> {
  return transport.sent.filter(
    (f): f is Extract<ClientFrame, { type: "subscribe_inbox" }> => f.type === "subscribe_inbox",
  );
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("HostClient SubscribeInbox multi-part reassembly bounds, validation & stall timer (W9 P2-5)", () => {
  it("validates Array.isArray(frame.items), boolean part.last, and safe non-negative integer part.index without throwing", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const stop = client.watchInbox(() => {});

    // 1. Non-array items on whole frame -> resync (no TypeError).
    const sub1 = subscribeInboxFrames(transport).at(-1)?.subId;
    expect(sub1).toBeDefined();
    expect(() =>
      transport.emit({ type: "inbox", subId: sub1, items: null } as unknown as HostFrame),
    ).not.toThrow();
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub1 });
    vi.advanceTimersByTime(30);
    expect(subscribeInboxFrames(transport)).toHaveLength(2);

    // 2. Non-array items on split part 0 -> resync (no TypeError from spreading non-iterable).
    const sub2 = subscribeInboxFrames(transport).at(-1)?.subId;
    expect(() =>
      transport.emit({
        type: "inbox",
        subId: sub2,
        items: { not: "an-array" },
        part: { snapshotId: "s-bad-0", index: 0, last: false },
      } as unknown as HostFrame),
    ).not.toThrow();
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub2 });
    vi.advanceTimersByTime(60);
    expect(subscribeInboxFrames(transport)).toHaveLength(3);

    // 3. Non-boolean part.last -> resync.
    const sub3 = subscribeInboxFrames(transport).at(-1)?.subId;
    expect(() =>
      transport.emit({
        type: "inbox",
        subId: sub3,
        items: [makeInboxItem(0)],
        part: { snapshotId: "s-bad-last", index: 0, last: "false" },
      } as unknown as HostFrame),
    ).not.toThrow();
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub3 });
    vi.advanceTimersByTime(110);
    expect(subscribeInboxFrames(transport)).toHaveLength(4);

    // 4. Negative / non-integer part.index -> resync.
    const sub4 = subscribeInboxFrames(transport).at(-1)?.subId;
    expect(() =>
      transport.emit({
        type: "inbox",
        subId: sub4,
        items: [makeInboxItem(0)],
        part: { snapshotId: "s-bad-idx", index: -1, last: false },
      } as unknown as HostFrame),
    ).not.toThrow();
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub4 });
    vi.advanceTimersByTime(210);
    expect(subscribeInboxFrames(transport)).toHaveLength(5);

    // 5. Float part.index -> resync.
    const sub5 = subscribeInboxFrames(transport).at(-1)?.subId;
    expect(() =>
      transport.emit({
        type: "inbox",
        subId: sub5,
        items: [makeInboxItem(0)],
        part: { snapshotId: "s-bad-float", index: 0.5, last: true },
      } as unknown as HostFrame),
    ).not.toThrow();
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub5 });

    stop();
    client.close();
  });

  it("appends split parts via explicit loop (never push(...items) spread) and handles oversized parts without RangeError", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const published: number[] = [];
    const stop = client.watchInbox((feed) => {
      if (feed.loaded) published.push(feed.items.length);
    });

    const sub1 = subscribeInboxFrames(transport).at(-1)?.subId;
    expect(sub1).toBeDefined();

    // Verify Array.prototype.push is never called with >1 argument during multi-part reassembly (no spread).
    const origPush = Array.prototype.push;
    let maxPushArgs = 0;
    const pushSpy = vi.spyOn(Array.prototype, "push").mockImplementation(function (this: unknown[], ...args: unknown[]) {
      if (args.length > maxPushArgs) maxPushArgs = args.length;
      return origPush.apply(this, args);
    });
    try {
      const part0 = [makeInboxItem(0), makeInboxItem(1), makeInboxItem(2)];
      const part1 = [makeInboxItem(3), makeInboxItem(4), makeInboxItem(5)];
      transport.emit({
        type: "inbox",
        subId: sub1 ?? "",
        items: part0,
        part: { snapshotId: "no-spread", index: 0, last: false },
      });
      transport.emit({
        type: "inbox",
        subId: sub1 ?? "",
        items: part1,
        part: { snapshotId: "no-spread", index: 1, last: true },
      });
    } finally {
      pushSpy.mockRestore();
    }
    expect(maxPushArgs).toBe(1);
    expect(published).toEqual([6]);

    // Large 2-part snapshot up to MAX_INBOX_ITEMS (50,000) succeeds without stack overflow.
    const item = makeInboxItem(99);
    const half = Array.from({ length: 25_000 }, () => item);
    transport.emit({
      type: "inbox",
      subId: sub1 ?? "",
      items: half,
      part: { snapshotId: "exact-cap", index: 0, last: false },
    });
    transport.emit({
      type: "inbox",
      subId: sub1 ?? "",
      items: half,
      part: { snapshotId: "exact-cap", index: 1, last: true },
    });
    expect(published).toEqual([6, 50_000]);

    // Oversized part (150,000 items, which would throw RangeError with push(...items)) triggers resync cleanly.
    const huge = Array.from({ length: 150_000 }, () => item);
    transport.emit({
      type: "inbox",
      subId: sub1 ?? "",
      items: [item],
      part: { snapshotId: "huge-overflow", index: 0, last: false },
    });
    expect(() =>
      transport.emit({
        type: "inbox",
        subId: sub1 ?? "",
        items: huge,
        part: { snapshotId: "huge-overflow", index: 1, last: true },
      }),
    ).not.toThrow();
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub1 });

    stop();
    client.close();
  });

  it("enforces MAX_INBOX_PARTS (256) and MAX_INBOX_ITEMS (50_000) caps and triggers resync on exceed", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const published: number[] = [];
    const stop = client.watchInbox((feed) => {
      if (feed.loaded) published.push(feed.items.length);
    });

    // Exactly 256 parts (indices 0..255) succeeds.
    const sub1 = subscribeInboxFrames(transport).at(-1)?.subId ?? "";
    const item = makeInboxItem(1);
    for (let i = 0; i < 256; i++) {
      transport.emit({
        type: "inbox",
        subId: sub1,
        items: [item],
        part: { snapshotId: "parts-256", index: i, last: i === 255 },
      });
    }
    expect(published).toEqual([256]);
    expect(transport.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(0);

    // 257th part (index 256) exceeds MAX_INBOX_PARTS -> clears partial and triggers resync.
    for (let i = 0; i < 256; i++) {
      transport.emit({
        type: "inbox",
        subId: sub1,
        items: [item],
        part: { snapshotId: "parts-257", index: i, last: false },
      });
    }
    expect(transport.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(0);
    transport.emit({
      type: "inbox",
      subId: sub1,
      items: [item],
      part: { snapshotId: "parts-257", index: 256, last: true },
    });
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub1 });
    vi.advanceTimersByTime(30);
    expect(subscribeInboxFrames(transport)).toHaveLength(2);

    // Crossing MAX_INBOX_ITEMS (30,000 + 20,001 = 50,001) triggers resync.
    const sub2 = subscribeInboxFrames(transport).at(-1)?.subId ?? "";
    transport.emit({
      type: "inbox",
      subId: sub2,
      items: Array.from({ length: 30_000 }, () => item),
      part: { snapshotId: "items-cap", index: 0, last: false },
    });
    transport.emit({
      type: "inbox",
      subId: sub2,
      items: Array.from({ length: 20_001 }, () => item),
      part: { snapshotId: "items-cap", index: 1, last: true },
    });
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub2 });
    vi.advanceTimersByTime(60);
    expect(subscribeInboxFrames(transport)).toHaveLength(3);
    expect(published).toEqual([256]);

    stop();
    client.close();
  });

  it("arms a 10s partial stall timer, resets on valid next part, and clears on completion/disconnect/dispose/unsubscribe", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const stop = client.watchInbox(() => {});

    // 1. Stall after part 0: no resync at 9,999ms; resync triggers at 10,000ms.
    const sub1 = subscribeInboxFrames(transport).at(-1)?.subId ?? "";
    transport.emit({
      type: "inbox",
      subId: sub1,
      items: [makeInboxItem(0)],
      part: { snapshotId: "stall-1", index: 0, last: false },
    });
    vi.advanceTimersByTime(9_999);
    expect(transport.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(0);
    vi.advanceTimersByTime(1);
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub1 });
    vi.advanceTimersByTime(30);
    expect(subscribeInboxFrames(transport)).toHaveLength(2);

    // 2. Valid next part resets the 10s stall timer.
    const sub2 = subscribeInboxFrames(transport).at(-1)?.subId ?? "";
    transport.emit({
      type: "inbox",
      subId: sub2,
      items: [makeInboxItem(0)],
      part: { snapshotId: "stall-reset", index: 0, last: false },
    });
    vi.advanceTimersByTime(8_000);
    transport.emit({
      type: "inbox",
      subId: sub2,
      items: [makeInboxItem(1)],
      part: { snapshotId: "stall-reset", index: 1, last: false },
    });
    vi.advanceTimersByTime(9_999);
    expect(transport.sent).not.toContainEqual({ type: "unsubscribe", subId: sub2 });
    vi.advanceTimersByTime(1);
    expect(transport.sent).toContainEqual({ type: "unsubscribe", subId: sub2 });
    vi.advanceTimersByTime(60);
    expect(subscribeInboxFrames(transport)).toHaveLength(3);

    // 3. Completion clears the stall timer (no spurious resync after 10s).
    const sub3 = subscribeInboxFrames(transport).at(-1)?.subId ?? "";
    transport.emit({
      type: "inbox",
      subId: sub3,
      items: [makeInboxItem(0)],
      part: { snapshotId: "complete-ok", index: 0, last: false },
    });
    vi.advanceTimersByTime(3_000);
    transport.emit({
      type: "inbox",
      subId: sub3,
      items: [makeInboxItem(1)],
      part: { snapshotId: "complete-ok", index: 1, last: true },
    });
    vi.advanceTimersByTime(20_000);
    expect(transport.sent).not.toContainEqual({ type: "unsubscribe", subId: sub3 });
    expect(subscribeInboxFrames(transport)).toHaveLength(3);

    // 4. Last unsubscribe clears the stall timer.
    transport.emit({
      type: "inbox",
      subId: sub3,
      items: [makeInboxItem(0)],
      part: { snapshotId: "unsub-mid", index: 0, last: false },
    });
    stop();
    const sentCountAfterUnsub = transport.sent.length;
    vi.advanceTimersByTime(20_000);
    expect(transport.sent.length).toBe(sentCountAfterUnsub);

    // 5. Disconnect and close() clear the stall timer without dangling triggers.
    const stop2 = client.watchInbox(() => {});
    const sub4 = subscribeInboxFrames(transport).at(-1)?.subId ?? "";
    transport.emit({
      type: "inbox",
      subId: sub4,
      items: [makeInboxItem(0)],
      part: { snapshotId: "disconnect-mid", index: 0, last: false },
    });
    transport.close();
    const sentAfterClose = transport.sent.length;
    vi.advanceTimersByTime(20_000);
    expect(transport.sent.length).toBe(sentAfterClose);

    transport.open();
    const sub5 = subscribeInboxFrames(transport).at(-1)?.subId ?? "";
    transport.emit({
      type: "inbox",
      subId: sub5,
      items: [makeInboxItem(0)],
      part: { snapshotId: "dispose-mid", index: 0, last: false },
    });
    client.close();
    const sentAfterDispose = transport.sent.length;
    vi.advanceTimersByTime(20_000);
    expect(transport.sent.length).toBe(sentAfterDispose);
    stop2();
  });
});

it("drops private replay for a new reader until this connection answers, including empty", () => {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  const stop = client.watchInbox(() => {});
  const send = (items: DecisionItem[]) => transport.emit({ type: "inbox", subId: subscribeInboxFrames(transport).at(-1)!.subId, items });
  send([makeInboxItem(1)]);
  transport.close();
  transport.open();
  const late = vi.fn();
  const end = client.watchInbox(late);
  expect(late).not.toHaveBeenCalled();
  send([]);
  expect(late).toHaveBeenCalledWith(expect.objectContaining({ items: [], loaded: true }));
  end();
  stop();
  client.close();
});

it("invalidates the loaded inbox immediately on device refusal, even before close", () => {
  const transport = new ScriptedTransport();
  const callbacks = new Set<(reason: "permission") => void>();
  const client = new HostClient(Object.assign(transport, {
    onRefusal(cb: (reason: "permission") => void) { callbacks.add(cb); return () => { callbacks.delete(cb); }; },
  }), { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  const seen = vi.fn();
  const stop = client.watchInbox(seen);
  const subId = subscribeInboxFrames(transport).at(-1)!.subId;
  transport.emit({ type: "inbox", subId, items: [makeInboxItem(1)] });
  expect(seen.mock.lastCall?.[0].items).toHaveLength(1);
  for (const cb of callbacks) cb("permission");
  expect(seen.mock.lastCall?.[0].items).toEqual([]);
  transport.emit({ type: "inbox", subId, items: [makeInboxItem(2)] });
  expect(seen.mock.lastCall?.[0].items).toEqual([]);
  stop();
  client.close();
});

it("a denied fleet subscription clears the last peers for mounted and new readers", () => {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  const seen = vi.fn();
  const end = client.watchFleet(seen);
  const subId = transport.sent.find((f) => f.type === "subscribe_fleet")!.subId;
  transport.emit({ type: "fleet", subId, snapshot: { machines: [], alerts: [] } } as unknown as HostFrame);
  expect(seen.mock.lastCall?.[0].snapshot).not.toBeNull();
  transport.emit({ type: "error", subId, code: "permission_denied", message: "denied" });
  expect(seen.mock.lastCall?.[0].snapshot).toBeNull();
  const later = vi.fn();
  const release = client.watchFleet(later);
  expect(later.mock.lastCall?.[0].snapshot).toBeNull();
  end();
  release();
  client.close();
});

it("keeps confirmed work rows during negotiation and drops them when the host withdraws support", () => {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const status = (botWorkLedger: boolean) => {
    const subId = transport.sent.filter((f) => f.type === "subscribe_host_status").at(-1)!.subId;
    transport.emit({ type: "host_status", subId, botWorkLedger } as HostFrame);
  };
  transport.open();
  status(true);
  const subId = transport.sent.find((f) => f.type === "subscribe_cards")!.subId;
  transport.emit({ type: "bot_work_changed", subId, botId: "goat", rows: [{ workKey: "work" }] } as HostFrame);
  const work = () => client.getSnapshot().state.botWork?.goat;
  expect(work()).toHaveLength(1);
  transport.close();
  transport.open();
  expect(work()).toHaveLength(1);
  status(false);
  expect(work()).toBeUndefined();
  client.close();
});
