import { describe, expect, it, vi } from "vite-plus/test";

import { createSourceLineScroll, sourceLineListWidth } from "./source-file-scroll";

const ROW_HEIGHT = 24;

// Mirrors a LegendList ref: rows it has measured sit at their real size, the rest at the
// average measured size, and scrollToIndex scrolls to that (possibly estimated) position.
function setup({
  lineCount = 1_203,
  measuredThrough = 79,
  rowHeight = (_index: number): number => ROW_HEIGHT,
} = {}) {
  vi.useFakeTimers();
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => setTimeout(callback, 16));
  vi.stubGlobal("cancelAnimationFrame", (frame: ReturnType<typeof setTimeout>) =>
    clearTimeout(frame),
  );
  const measured = new Set<number>();
  const state = {
    lineCount,
    offset: 0,
    measure(from: number, to: number) {
      for (let index = from; index <= to; index += 1) measured.add(index);
    },
  };
  state.measure(0, measuredThrough);
  const offsetOf = (index: number) => {
    let offset = 0;
    for (let row = 0; row < index; row += 1) offset += rowHeight(row);
    return offset;
  };
  const averageSize = () => {
    let total = 0;
    for (const index of measured) total += rowHeight(index);
    return total / measured.size;
  };
  const positionAtIndex = (index: number) => {
    let offset = 0;
    for (let row = 0; row < index; row += 1)
      offset += measured.has(row) ? rowHeight(row) : averageSize();
    return offset;
  };
  const scrollToIndex = vi.fn((params: { index: number }) => {
    state.offset = positionAtIndex(Math.min(params.index, state.lineCount - 1));
    return Promise.resolve();
  });
  const list = {
    getState: () => ({
      data: { length: state.lineCount },
      positionAtIndex,
      sizeAtIndex: (index: number) => (measured.has(index) ? rowHeight(index) : undefined),
    }),
    scrollToIndex,
  };
  const scroll = createSourceLineScroll();
  return {
    scroll,
    list,
    state,
    offsetOf,
    scrollToIndex,
    [Symbol.dispose]: () => {
      vi.unstubAllGlobals();
      vi.useRealTimers();
    },
  };
}

it("lands on an already measured line with one jump", () => {
  using t = setup();

  t.scroll.scrollToLine(t.list, 40);
  vi.runAllTimers();

  expect(t.state.offset).toBe(t.offsetOf(40));
  expect(t.scrollToIndex).toHaveBeenCalledTimes(1);
  expect(t.scrollToIndex).toHaveBeenCalledWith({ index: 40, animated: false, viewPosition: 0.3 });
  expect(vi.getTimerCount()).toBe(0);
});

it("jumps near an unmeasured wrapped line, then lands on it once rows measure", () => {
  using t = setup({ rowHeight: (index) => (index >= 80 ? ROW_HEIGHT * 3 : ROW_HEIGHT) });

  t.scroll.scrollToLine(t.list, 899);
  vi.advanceTimersToNextTimer();
  expect(t.state.offset).toBeGreaterThan(0);
  expect(t.state.offset).not.toBe(t.offsetOf(899));

  // The rows rendered after the estimated jump measure, and the next check re-aims at them.
  t.state.measure(80, 979);
  vi.runAllTimers();

  expect(t.state.offset).toBe(t.offsetOf(899));
  expect(vi.getTimerCount()).toBe(0);
});

it("stops retrying when the target never measures", () => {
  using t = setup({ measuredThrough: 10 });

  t.scroll.scrollToLine(t.list, 899);
  expect(() => vi.runAllTimers()).not.toThrow();

  expect(t.scrollToIndex.mock.calls.length).toBeLessThanOrEqual(6);
  expect(vi.getTimerCount()).toBe(0);
});

it("ignores a line outside the document", () => {
  using t = setup({ lineCount: 12 });

  expect(() => t.scroll.scrollToLine(t.list, 899)).not.toThrow();
  vi.runAllTimers();
  expect(t.scrollToIndex).not.toHaveBeenCalled();
});

it("drops a pending jump when the document shrinks or the jump is cancelled", () => {
  using t = setup();

  t.scroll.scrollToLine(t.list, 899);
  vi.advanceTimersToNextTimer();
  const beforeShrink = t.scrollToIndex.mock.calls.length;
  t.state.lineCount = 12;
  expect(() => vi.runAllTimers()).not.toThrow();
  expect(t.scrollToIndex).toHaveBeenCalledTimes(beforeShrink);

  t.state.lineCount = 1_203;
  t.scroll.scrollToLine(t.list, 899);
  vi.advanceTimersToNextTimer();
  const calls = t.scrollToIndex.mock.calls.length;
  t.scroll.cancel();
  t.state.measure(80, 999);
  vi.runAllTimers();
  expect(t.scrollToIndex).toHaveBeenCalledTimes(calls);
});

it("a drag before the first frame cancels the jump", () => {
  using t = setup();

  t.scroll.scrollToLine(t.list, 40);
  t.scroll.cancel();
  vi.runAllTimers();

  expect(t.scrollToIndex).not.toHaveBeenCalled();
});
describe("sourceLineListWidth", () => {
  const base = { fontSize: 10, gutterWidth: 40, viewportWidth: 300, maxWidth: 32_000 };

  it("fits the longest line, counting tabs as four columns and wide characters as two", () => {
    const plain = sourceLineListWidth({ ...base, lines: ["x".repeat(98), "short"] });
    expect(plain).toBe(40 + Math.ceil(100 * 10 * 0.62));
    expect(sourceLineListWidth({ ...base, lines: ["\t".repeat(10) + "x".repeat(58)] })).toBe(plain);
    expect(sourceLineListWidth({ ...base, lines: ["한".repeat(49)] })).toBe(plain);
  });

  it("is never narrower than the viewport or wider than the cap", () => {
    expect(sourceLineListWidth({ ...base, lines: ["a"] })).toBe(300);
    expect(sourceLineListWidth({ ...base, lines: ["a".repeat(100_000)] })).toBe(32_000);
  });
});
