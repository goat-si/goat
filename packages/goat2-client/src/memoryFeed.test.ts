// Memory feed core (Part 3 slice 5A): the status subscription on an injected timer port, the command helpers on a
// structural frame source, and the wire parsers, with no DOM or Node timer globals.
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MemoryStatusSnapshot } from "@goat2/contracts-rs";
import type { TimerPort } from "./ports.ts";
import {
  MemoryStatusFeedController,
  type MemoryStatusFeed,
} from "./memoryFeed.ts";

function fakeTimers() {
  const armed = new Map<number, { callback: () => void; ms: number }>();
  let next = 0;
  const port: TimerPort<number> = {
    setTimeout: (callback, ms) => { next += 1; armed.set(next, { callback, ms }); return next; },
    clearTimeout: (handle) => { armed.delete(handle); },
  };
  const fire = () => { for (const [id, t] of [...armed]) { armed.delete(id); t.callback(); } };
  return { port, armed, fire };
}

const snapshot = { enabled: true } as unknown as MemoryStatusSnapshot;

describe("MemoryStatusFeedController", () => {
  it("asks again from an unavailable feed", () => {
    const sent: ClientFrame[] = [];
    let ids = 0;
    const feed = new MemoryStatusFeedController((f) => sent.push(f), () => "memory-" + ++ids, fakeTimers().port, 0);
    const seen: MemoryStatusFeed[] = [];
    feed.onOpen();
    feed.watch((f) => seen.push(f));
    feed.onFrame({ type: "error", subId: "memory-1", code: "internal", message: "locked" } as unknown as HostFrame);
    seen.at(-1)!.retry!();
    expect(seen.at(-1)?.state).toBe("loading");
    expect(sent.at(-1)).toEqual({ type: "subscribe_memory", subId: "memory-2" });
    feed.onFrame({ type: "memory_status", subId: "memory-2", status: snapshot } as unknown as HostFrame);
    expect(seen.at(-1)).toEqual({ state: "ready", status: snapshot, message: null });
  });

  it("clears the deadline when memory_status arrives and keeps the last status while disconnected", () => {
    const timers = fakeTimers();
    const sent: ClientFrame[] = [];
    const feed = new MemoryStatusFeedController((f) => sent.push(f), () => "memory-1", timers.port, 50);
    const seen: MemoryStatusFeed[] = [];
    feed.onOpen();
    const stop = feed.watch((f) => seen.push(f));
    expect(feed.onFrame({ type: "memory_status", subId: "memory-1", status: snapshot } as unknown as HostFrame)).toBe(true);
    expect(timers.armed.size).toBe(0);
    feed.onClosed();
    expect(seen.at(-1)).toEqual({ state: "disconnected", status: snapshot, message: "Disconnected from host." });
    feed.onOpen();
    stop();
    expect(sent.at(-1)).toEqual({ type: "unsubscribe", subId: "memory-1" });
  });
});
