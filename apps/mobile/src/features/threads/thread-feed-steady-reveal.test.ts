import { describe, expect, it, vi } from "vite-plus/test";

import { FEED_STEADY_REVEAL_FRAMES, watchFeedSettle, type FeedGeometry } from "./thread-feed-steady-reveal";

function frames() {
  const queue: Array<() => void> = [];
  return {
    requestFrame: (run: () => void) => queue.push(run),
    cancelFrame: vi.fn(),
    step: (count = 1) => {
      for (let i = 0; i < count; i++) queue.shift()?.();
    },
  };
}

describe("watchFeedSettle", () => {
  it("settles once the list holds still for the stable frame count", () => {
    const f = frames();
    const onSettled = vi.fn();
    const geometry: FeedGeometry = { contentLength: 2_000, scrollLength: 600, scroll: 1_360 };
    watchFeedSettle({ onFrame: () => {}, read: () => geometry, onSettled, ...f });
    // The first frame is the baseline; each later still frame counts.
    f.step(FEED_STEADY_REVEAL_FRAMES);
    expect(onSettled).not.toHaveBeenCalled();
    f.step();
    expect(onSettled).toHaveBeenCalledTimes(1);
  });

  it("starts over whenever the list moves or is not measured", () => {
    const f = frames();
    const onSettled = vi.fn();
    let scroll = 1_000;
    let measured = true;
    watchFeedSettle({
      onFrame: () => {},
      read: () => (measured ? { contentLength: 2_000, scrollLength: 600, scroll } : null),
      onSettled,
      ...f,
    });
    f.step(3);
    scroll = 1_400;
    f.step(3);
    measured = false;
    f.step();
    measured = true;
    f.step(FEED_STEADY_REVEAL_FRAMES);
    expect(onSettled).not.toHaveBeenCalled();
    f.step();
    expect(onSettled).toHaveBeenCalledTimes(1);
  });

  it("stops when its landing check or its owner stops it", () => {
    const f = frames();
    const onSettled = vi.fn();
    const read = vi.fn(() => ({ contentLength: 2_000, scrollLength: 600, scroll: 1_400 }));
    let stop: () => void = () => {};
    stop = watchFeedSettle({ onFrame: () => stop(), read, onSettled, ...f });
    f.step(10);
    expect(read).not.toHaveBeenCalled();
    expect(onSettled).not.toHaveBeenCalled();
  });
});
