// @vitest-environment jsdom
// PR-059: visibleInterval polls only while the page is visible and catches up once when it shows again.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { visibleInterval, visibleTimeout } from "./visibleInterval.ts";

let visibility: DocumentVisibilityState = "visible";
const setVisibility = (next: DocumentVisibilityState) => {
  visibility = next;
  document.dispatchEvent(new Event("visibilitychange"));
};

beforeEach(() => {
  visibility = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
  delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState;
});

it("ticks while visible, stops while hidden, and catches up once when the page shows again", () => {
  const tick = vi.fn();
  const stop = visibleInterval(tick, 1_000);
  vi.advanceTimersByTime(3_000);
  expect(tick).toHaveBeenCalledTimes(3);

  setVisibility("hidden");
  vi.advanceTimersByTime(10_000);
  expect(tick).toHaveBeenCalledTimes(3);

  setVisibility("visible");
  expect(tick).toHaveBeenCalledTimes(4);
  vi.advanceTimersByTime(1_000);
  expect(tick).toHaveBeenCalledTimes(5);

  stop();
  vi.advanceTimersByTime(5_000);
  setVisibility("hidden");
  setVisibility("visible");
  expect(tick).toHaveBeenCalledTimes(5);
});

it("starts paused on a hidden page and arms on first show", () => {
  visibility = "hidden";
  const tick = vi.fn();
  const stop = visibleInterval(tick, 1_000);
  vi.advanceTimersByTime(5_000);
  expect(tick).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
  setVisibility("visible");
  expect(tick).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(1);
  stop();
  expect(vi.getTimerCount()).toBe(0);
});

it("runs onShow instead of the tick when the page shows again", () => {
  const tick = vi.fn();
  const onShow = vi.fn();
  const stop = visibleInterval(tick, 1_000, { onShow });
  setVisibility("hidden");
  setVisibility("visible");
  expect(onShow).toHaveBeenCalledTimes(1);
  expect(tick).not.toHaveBeenCalled();
  vi.advanceTimersByTime(1_000);
  expect(tick).toHaveBeenCalledTimes(1);
  stop();
});

it("stays stopped when the catch-up run on show stops it", () => {
  let stop = () => {};
  stop = visibleInterval(() => stop(), 1_000);
  setVisibility("hidden");
  setVisibility("visible");
  expect(vi.getTimerCount()).toBe(0);
});

it("a timeout due on a hidden page runs once when the page shows, and not after a cancel", () => {
  const run = vi.fn();
  visibleTimeout(run, 1_000);
  vi.advanceTimersByTime(1_000);
  expect(run).toHaveBeenCalledTimes(1);

  const cancel = visibleTimeout(run, 1_000);
  visibleTimeout(run, 1_000);
  setVisibility("hidden");
  vi.advanceTimersByTime(60_000);
  expect(run).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(0);
  cancel();
  setVisibility("visible");
  expect(run).toHaveBeenCalledTimes(2);
  setVisibility("hidden");
  setVisibility("visible");
  expect(run).toHaveBeenCalledTimes(2);
});
