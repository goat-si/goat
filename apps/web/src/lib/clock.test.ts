import { afterEach, describe, expect, it, vi } from "vitest";
import { makeVisibilityAwareTickStore, minuteTick, secondTick } from "./clock.ts";

function installFakeDocument(initialState: DocumentVisibilityState = "visible") {
  let visibilityState = initialState;
  const listeners = new Set<() => void>();
  const fakeDoc = {
    get visibilityState() {
      return visibilityState;
    },
    addEventListener(type: string, cb: () => void) {
      if (type === "visibilitychange") listeners.add(cb);
    },
    removeEventListener(type: string, cb: () => void) {
      if (type === "visibilitychange") listeners.delete(cb);
    },
  };
  const prev = Object.getOwnPropertyDescriptor(globalThis, "document");
  Object.defineProperty(globalThis, "document", { value: fakeDoc, configurable: true, writable: true });
  return {
    setVisibility(next: DocumentVisibilityState) {
      visibilityState = next;
      for (const cb of [...listeners]) cb();
    },
    listenerCount: () => listeners.size,
    restore() {
      if (prev) Object.defineProperty(globalThis, "document", prev);
      else delete (globalThis as { document?: unknown }).document;
    },
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe("visibility-aware periodic UI clocks (perf.md #7)", () => {
  it("ticks while visible, pauses completely when hidden, and catches up immediately on visible", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-11-30T00:00:00.000Z"));
    const doc = installFakeDocument("visible");
    try {
      const clock = makeVisibilityAwareTickStore(() => Math.floor(Date.now() / 1000) * 1000, 1000);
      const ticks: number[] = [];
      const unsubscribe = clock.subscribe(() => ticks.push(clock.getSnapshot()));
      expect(doc.listenerCount()).toBe(1);

      vi.advanceTimersByTime(2500);
      expect(ticks).toHaveLength(2);

      // Hide the tab: timers must pause completely with zero notifications.
      doc.setVisibility("hidden");
      vi.advanceTimersByTime(10_000);
      expect(ticks).toHaveLength(2);
      expect(vi.getTimerCount()).toBe(0);

      // Return to visible: immediate catch-up notification + resume normal ticking.
      doc.setVisibility("visible");
      expect(ticks).toHaveLength(3);
      expect(ticks[2]).toBe(Date.parse("2026-11-30T00:00:12.000Z"));

      vi.advanceTimersByTime(1000);
      expect(ticks).toHaveLength(4);

      unsubscribe();
      expect(doc.listenerCount()).toBe(0);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      doc.restore();
    }
  });

  it("does not arm a timer when subscribed while already hidden until visible", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-11-30T00:00:00.000Z"));
    const doc = installFakeDocument("hidden");
    try {
      const fired = vi.fn();
      const unsubSecond = secondTick.subscribe(fired);
      const unsubMinute = minuteTick.subscribe(fired);
      expect(vi.getTimerCount()).toBe(0);

      vi.advanceTimersByTime(120_000);
      expect(fired).not.toHaveBeenCalled();

      doc.setVisibility("visible");
      expect(fired).toHaveBeenCalledTimes(2);
      expect(vi.getTimerCount()).toBe(2);

      unsubSecond();
      unsubMinute();
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      doc.restore();
    }
  });

  it("keeps cached snapshot stable while hidden so sibling subscribers are all notified on visible", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-11-30T00:00:00.000Z"));
    const doc = installFakeDocument("visible");
    try {
      const clock = makeVisibilityAwareTickStore(() => Math.floor(Date.now() / 1000) * 1000, 1000);
      const listenerA = vi.fn();
      const listenerB = vi.fn();
      const unsubA = clock.subscribe(listenerA);
      const unsubB = clock.subscribe(listenerB);
      const initial = clock.getSnapshot();

      doc.setVisibility("hidden");
      vi.advanceTimersByTime(5000);

      // Subscriber A reading getSnapshot() while hidden must NOT mutate cached value.
      expect(clock.getSnapshot()).toBe(initial);
      expect(listenerA).not.toHaveBeenCalled();
      expect(listenerB).not.toHaveBeenCalled();

      // Becoming visible notifies BOTH subscriber A and subscriber B immediately with the new time.
      doc.setVisibility("visible");
      expect(listenerA).toHaveBeenCalledTimes(1);
      expect(listenerB).toHaveBeenCalledTimes(1);
      expect(clock.getSnapshot()).toBe(Date.parse("2026-11-30T00:00:05.000Z"));

      unsubA();
      unsubB();
    } finally {
      doc.restore();
    }
  });
});
