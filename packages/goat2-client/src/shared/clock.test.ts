import { afterEach, describe, expect, it, vi } from "vitest";
import { deadlineStore } from "./clock.ts";

describe("deadlineStore", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("re-arms deadlines beyond the 32-bit timer range instead of firing early", () => {
    vi.useFakeTimers({ now: 0 });
    const deadline = 2_147_483_647 + 1_000;
    const store = deadlineStore(deadline);
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);
    vi.advanceTimersByTime(2_147_483_647);
    expect(store.getSnapshot()).toBe(false);
    expect(listener).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1_000);
    expect(store.getSnapshot()).toBe(true);
    expect(listener).toHaveBeenCalledTimes(1);
    unsubscribe();
  });

  it("refresh catches up when the timer runs late", () => {
    vi.useFakeTimers({ now: 0 });
    const store = deadlineStore(2_000);
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);
    store.refresh();
    expect(listener).not.toHaveBeenCalled();
    // Wall clock jumps past the deadline without the timer firing (sleep, throttling).
    vi.setSystemTime(5_000);
    expect(store.getSnapshot()).toBe(false);
    store.refresh();
    expect(store.getSnapshot()).toBe(true);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
    unsubscribe();
  });
});
