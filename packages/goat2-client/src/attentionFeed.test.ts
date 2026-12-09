import { describe, expect, it } from "vitest";
import type { ChannelAttentionEvent, ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { ATTENTION_PAGE_SIZE, AttentionFeedController, type AttentionBatch } from "./attentionFeed.ts";

const event = (sequence: number) => ({ sequence }) as unknown as ChannelAttentionEvent;
const page = (from: number, count: number) => Array.from({ length: count }, (_, i) => event(from + i));

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const feed = new AttentionFeedController((f) => void sent.push(f), (prefix) => `${prefix}-${++n}`);
  const batches: AttentionBatch[] = [];
  const served: boolean[] = [];
  const subs = () => sent.filter((f) => f.type === "subscribe_attention") as Array<{ subId: string; afterSequence?: number }>;
  const subId = () => subs().at(-1)!.subId;
  const attention = (events: ChannelAttentionEvent[], gap: { from: number; to: number } | null = null, id = subId()) =>
    feed.onFrame({ type: "attention", subId: id, events, gap } as unknown as HostFrame);
  const watch = () => feed.watch({ events: (b) => void batches.push(b), served: (s) => void served.push(s) });
  return { sent, feed, batches, served, subs, subId, attention, watch };
}

describe("AttentionFeedController", () => {
  it("subscribes once, on open with a watcher, and only then", () => {
    const t = setup();
    t.watch();
    expect(t.sent).toEqual([]);
    t.feed.onOpen();
    t.watch();
    expect(t.subs()).toEqual([{ type: "subscribe_attention", subId: "attention-1" }]);
    // The first watcher hears it on subscribe; the second gets the known answer replayed.
    expect(t.served).toEqual([true, true]);
  });

  it("replays a cursorless backlog until a short page, then delivers live events", () => {
    const t = setup();
    t.feed.onOpen();
    t.watch();
    t.attention(page(1, ATTENTION_PAGE_SIZE));
    t.attention(page(ATTENTION_PAGE_SIZE + 1, 2));
    t.attention([event(ATTENTION_PAGE_SIZE + 3)]);
    expect(t.batches.map((b) => [b.events.length, b.replay, b.caughtUp])).toEqual([
      [ATTENTION_PAGE_SIZE, true, false],
      [2, true, true],
      [1, false, true],
    ]);
  });

  it("resumes after a reconnect from the newest sequence and drops events already delivered", () => {
    const t = setup();
    t.feed.onOpen();
    t.watch();
    t.attention([event(1), event(2)]);
    t.feed.onClosed();
    t.feed.onOpen();
    expect(t.subs().at(-1)).toEqual({ type: "subscribe_attention", subId: "attention-2", afterSequence: 2 });
    t.attention([event(2), event(3)]);
    expect(t.batches.at(-1)).toMatchObject({ events: [event(3)], replay: false });
  });

  it("moves the cursor past a gap and reports it once", () => {
    const t = setup();
    t.feed.onOpen();
    t.watch();
    t.attention([event(1)]);
    t.attention([], { from: 2, to: 9 });
    expect(t.batches.at(-1)).toMatchObject({ events: [], gap: { from: 2, to: 9 } });
    t.attention([event(5), event(10)]);
    expect(t.batches.at(-1)!.events).toEqual([event(10)]);
  });

  it("ignores frames of another subscription and drops empty batches", () => {
    const t = setup();
    t.feed.onOpen();
    t.watch();
    expect(t.attention([event(1)], null, "other")).toBe(false);
    expect(t.attention([])).toBe(true);
    expect(t.batches).toEqual([]);
  });

  it("publishes a refusal as not served and retries on the next connection", () => {
    const t = setup();
    t.feed.onOpen();
    t.watch();
    expect(t.feed.onFrame({ type: "error", subId: t.subId(), code: "not_available", message: "" } as unknown as HostFrame)).toBe(true);
    expect(t.served).toEqual([true, false]);
    t.feed.onClosed();
    t.feed.onOpen();
    expect(t.subs()).toHaveLength(2);
    expect(t.served).toEqual([true, false, true]);
  });

  it("unsubscribes when the last watcher leaves and starts a later watcher over without a cursor", () => {
    const t = setup();
    t.feed.onOpen();
    const stop = t.watch();
    t.attention([event(1)]);
    stop();
    expect(t.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "attention-1" });
    t.watch();
    expect(t.subs().at(-1)).toEqual({ type: "subscribe_attention", subId: "attention-2" });
  });
});
