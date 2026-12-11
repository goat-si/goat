import { afterEach, describe, expect, it, vi } from "vitest";
import { createRecallActivityAdapter } from "./recallActivity.ts";

describe("recall activity adapter", () => {
  afterEach(() => vi.useRealTimers());

  it("shows a running search only after 300 ms and then the real count", () => {
    vi.useFakeTimers();
    const adapter = createRecallActivityAdapter();
    const changed = vi.fn();
    adapter.subscribe(changed);
    adapter.recallStarted("thread", "run");
    vi.advanceTimersByTime(299);
    expect(adapter.getSnapshot("thread", "run")).toBeNull();
    expect(changed).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(adapter.getSnapshot("thread", "run")).toEqual({ status: "running" });
    adapter.recallFinished("thread", "run", 3);
    expect(adapter.getSnapshot("thread", "run")).toEqual({ status: "finished", count: 3 });
    expect(adapter.getSnapshot("other", "run")).toBeNull();
  });

  it("never flashes a fast empty search and removes a visible empty search", () => {
    vi.useFakeTimers();
    const adapter = createRecallActivityAdapter();
    const changed = vi.fn();
    adapter.subscribe(changed);
    adapter.recallStarted("thread", "fast");
    adapter.recallFinished("thread", "fast", 0);
    vi.advanceTimersByTime(300);
    expect(changed).not.toHaveBeenCalled();
    expect(adapter.getSnapshot("thread", "fast")).toBeNull();
    adapter.recallStarted("thread", "slow");
    vi.advanceTimersByTime(300);
    adapter.recallFinished("thread", "slow", 0);
    expect(adapter.getSnapshot("thread", "slow")).toBeNull();
  });

  it("cancels pending and visible searches and ignores late completion", () => {
    vi.useFakeTimers();
    const adapter = createRecallActivityAdapter();
    adapter.recallStarted("thread", "pending");
    adapter.recallCancelled("thread", "pending");
    adapter.recallFinished("thread", "pending", 2);
    vi.advanceTimersByTime(300);
    expect(adapter.getSnapshot("thread", "pending")).toBeNull();
    adapter.recallStarted("thread", "visible");
    vi.advanceTimersByTime(300);
    adapter.recallCancelled("thread", "visible");
    expect(adapter.getSnapshot("thread", "visible")).toBeNull();
  });

  it("publishes a fast positive result without a running state", () => {
    vi.useFakeTimers();
    const adapter = createRecallActivityAdapter();
    adapter.recallStarted("thread", "run");
    adapter.recallFinished("thread", "run", 1);
    vi.advanceTimersByTime(300);
    expect(adapter.getSnapshot("thread", "run")).toEqual({ status: "finished", count: 1 });
  });
});
