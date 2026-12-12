import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { afterNextPaint, perfNow } from "./perfClock";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("perf clock", () => {
  it("reads performance.now", () => {
    vi.spyOn(performance, "now").mockReturnValue(123.5);
    expect(perfNow()).toBe(123.5);
  });

  it("runs the paint callback on the second animation frame, not the first", () => {
    const frames: Array<() => void> = [];
    vi.stubGlobal("requestAnimationFrame", (callback: () => void) => frames.push(callback));
    const painted = vi.fn();
    afterNextPaint(painted);
    frames.shift()?.();
    expect(painted).not.toHaveBeenCalled();
    frames.shift()?.();
    expect(painted).toHaveBeenCalledTimes(1);
    expect(frames).toHaveLength(0);
  });
});
