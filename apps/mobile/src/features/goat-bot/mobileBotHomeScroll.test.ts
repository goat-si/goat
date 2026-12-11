import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { createMobileBotHomeScroll, type MobileBotHomeScrollList } from "./mobileBotHomeScroll";

/** A list whose entries measure as the test says, recording every scroll it is asked for. */
function fakeList(keys: string[]) {
  const sizes = new Map<string, number>();
  const positions = new Map<string, number>();
  const scrolls: Array<{ key: string; viewOffset: number; animated?: boolean }> = [];
  const list: MobileBotHomeScrollList = {
    getState: () => ({
      data: keys.map((key) => ({ key })),
      sizeAtIndex: (index) => sizes.get(keys[index] ?? ""),
      positionAtIndex: (index) => positions.get(keys[index] ?? ""),
    }),
    scrollToIndex: ({ index, viewOffset, animated }) => {
      scrolls.push({ key: keys[index] ?? "missing", viewOffset, animated });
    },
  };
  const measure = (key: string, position: number) => {
    sizes.set(key, 40);
    positions.set(key, position);
  };
  return { list, keys, scrolls, measure };
}

const target = { key: "routines", viewPosition: 0, viewOffset: 56 };

describe("createMobileBotHomeScroll", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("scrolls once to an entry that is measured and stays put", () => {
    const fake = fakeList(["identity", "tabs", "routines"]);
    fake.measure("routines", 400);
    createMobileBotHomeScroll().scrollTo(() => fake.list, target);
    vi.advanceTimersByTime(1_000);
    expect(fake.scrolls).toEqual([{ key: "routines", viewOffset: 56, animated: undefined }]);
  });

  it("aims again, without animating, once an unmeasured entry measures, then stops when it holds", () => {
    const fake = fakeList(["identity", "tabs", "routines"]);
    createMobileBotHomeScroll().scrollTo(() => fake.list, target);
    fake.measure("routines", 900);
    vi.advanceTimersByTime(100);
    fake.measure("routines", 960);
    vi.advanceTimersByTime(100);
    vi.advanceTimersByTime(1_000);
    expect(fake.scrolls).toEqual([
      { key: "routines", viewOffset: 56, animated: undefined },
      { key: "routines", viewOffset: 56, animated: false },
      { key: "routines", viewOffset: 56, animated: false },
    ]);
  });

  it("aims at most three more times while the entry keeps moving", () => {
    const fake = fakeList(["identity", "tabs", "routines"]);
    createMobileBotHomeScroll().scrollTo(() => fake.list, target);
    for (let step = 1; step <= 10; step += 1) {
      fake.measure("routines", 900 + step * 10);
      vi.advanceTimersByTime(100);
    }
    expect(fake.scrolls).toHaveLength(4);
  });

  it("finds the entry by key on every attempt, and drops the scroll once the entry is gone", () => {
    const fake = fakeList(["identity", "tabs", "routines"]);
    createMobileBotHomeScroll().scrollTo(() => fake.list, target);
    fake.keys.splice(2, 0, "status");
    fake.measure("routines", 500);
    vi.advanceTimersByTime(100);
    expect(fake.scrolls.map((scroll) => scroll.key)).toEqual(["routines", "routines"]);
    fake.keys.splice(fake.keys.indexOf("routines"), 1);
    fake.measure("routines", 520);
    vi.advanceTimersByTime(1_000);
    expect(fake.scrolls).toHaveLength(2);
  });

  it("a new scroll or a cancel stops the one being aimed", () => {
    const fake = fakeList(["identity", "tabs", "routines", "task"]);
    const scroll = createMobileBotHomeScroll();
    scroll.scrollTo(() => fake.list, target);
    scroll.scrollTo(() => fake.list, { key: "task", viewPosition: 0, viewOffset: 56 });
    fake.measure("routines", 400);
    fake.measure("task", 600);
    vi.advanceTimersByTime(1_000);
    expect(fake.scrolls.map((entry) => entry.key)).toEqual(["routines", "task", "task"]);
    scroll.scrollTo(() => fake.list, target);
    scroll.cancel();
    fake.measure("routines", 480);
    vi.advanceTimersByTime(1_000);
    expect(fake.scrolls.map((entry) => entry.key)).toEqual(["routines", "task", "task", "routines"]);
  });

  it("does nothing without a mounted list", () => {
    const scroll = createMobileBotHomeScroll();
    expect(() => scroll.scrollTo(() => null, target)).not.toThrow();
    vi.advanceTimersByTime(1_000);
  });
});
