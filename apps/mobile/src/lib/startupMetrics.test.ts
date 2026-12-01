import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  getStartupMetrics,
  markInteractive,
  resetStartupMetricsForTests,
  subscribeStartupMetrics,
} from "./startupMetrics";

describe("startupMetrics", () => {
  beforeEach(() => {
    resetStartupMetricsForTests(1_000);
  });

  it("records first-paint interactive timing idempotently", () => {
    const onMark = vi.fn();
    const listener = vi.fn();
    const unsubscribe = subscribeStartupMetrics(listener);

    expect(getStartupMetrics()).toEqual({
      jsReadyAt: 1_000,
      interactiveAt: null,
      durationMs: null,
      source: null,
    });

    const first = markInteractive({
      source: "frame-0-hot-shell",
      now: () => 1_042.5,
      onMark,
    });
    expect(first).toEqual({
      jsReadyAt: 1_000,
      interactiveAt: 1_042.5,
      durationMs: 42.5,
      source: "frame-0-hot-shell",
    });
    expect(onMark).toHaveBeenCalledTimes(1);
    expect(listener).toHaveBeenCalledTimes(1);

    const second = markInteractive({
      source: "late-retrigger",
      now: () => 2_500,
      onMark,
    });
    expect(second).toBe(first);
    expect(onMark).toHaveBeenCalledTimes(1);
    expect(listener).toHaveBeenCalledTimes(1);
    unsubscribe();
  });

  it("clamps negative clock skew to zero duration", () => {
    const result = markInteractive({ now: () => 950 });
    expect(result.durationMs).toBe(0);
    expect(result.interactiveAt).toBe(950);
  });
});
