// @vitest-environment jsdom
// GOAT 2 Perf-R4: width comes from the ResizeObserver entry, never a synchronous clientWidth read (forced layout),
// and the reading anchor still holds across a width change.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { preserveReadingPosition } from "./preserveReadingPosition";

let observerCallback: ResizeObserverCallback | null = null;
let frames = new Map<number, FrameRequestCallback>();
let nextFrame = 0;
let width = 600;
let scrollTop = 0;
let clientWidthReads = 0;
let scroller: HTMLDivElement;
let text: Text;

class FakeResizeObserver {
  constructor(callback: ResizeObserverCallback) {
    observerCallback = callback;
  }
  observe() {}
  unobserve() {}
  disconnect() {
    observerCallback = null;
  }
}

function resize(inlineSize: number, withBoxSize = true) {
  width = inlineSize;
  const entry = {
    target: scroller,
    contentRect: { width: inlineSize, height: 400 },
    ...(withBoxSize ? { contentBoxSize: [{ inlineSize, blockSize: 400 }] } : {}),
  } as unknown as ResizeObserverEntry;
  observerCallback?.([entry], {} as ResizeObserver);
}

function runFrames() {
  const pending = frames;
  frames = new Map();
  for (const frame of pending.values()) frame(performance.now());
}

// A line of text sits 124px down the content at 600px wide and reflows to 224px at 400px wide.
const lineTop = () => (width >= 600 ? 124 : 224);

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    nextFrame += 1;
    frames.set(nextFrame, callback);
    return nextFrame;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  width = 600;
  scrollTop = 0;
  clientWidthReads = 0;
  scroller = document.createElement("div");
  text = document.createTextNode("x".repeat(2000));
  scroller.append(text);
  document.body.append(scroller);
  Object.defineProperties(scroller, {
    clientWidth: { get: () => (clientWidthReads += 1, width) },
    clientHeight: { value: 400 },
    scrollTop: { get: () => scrollTop, set: (value: number) => (scrollTop = value) },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, left: 0, width, height: 400, bottom: 400, right: width, x: 0, y: 0, toJSON: () => ({}) });
  (document as unknown as { caretPositionFromPoint: () => unknown }).caretPositionFromPoint = () => ({ offsetNode: text, offset: 900 });
  Range.prototype.getBoundingClientRect = () => {
    const top = lineTop() - scrollTop;
    return { top, bottom: top + 16, left: 0, right: 10, width: 10, height: 16, x: 0, y: top, toJSON: () => ({}) };
  };
});

afterEach(() => {
  vi.unstubAllGlobals();
  delete (document as unknown as { caretPositionFromPoint?: unknown }).caretPositionFromPoint;
  delete (Range.prototype as unknown as { getBoundingClientRect?: unknown }).getBoundingClientRect;
  document.body.innerHTML = "";
  frames = new Map();
});

it("keeps the visible line in place across a width change without reading clientWidth", () => {
  const stop = preserveReadingPosition(scroller);
  resize(600);
  scrollTop = 100;
  scroller.dispatchEvent(new Event("scroll"));
  scroller.dispatchEvent(new Event("input"));
  // The line was 24px below the top; after narrowing it would sit 124px below it unless scrollTop follows.
  resize(400);
  expect(scrollTop).toBe(200);
  runFrames();
  expect(scrollTop).toBe(200);
  scroller.dispatchEvent(new Event("wheel"));
  runFrames();
  resize(400);
  stop();
  expect(clientWidthReads).toBe(0);
});

it("falls back to contentRect.width when the entry has no contentBoxSize", () => {
  const stop = preserveReadingPosition(scroller);
  resize(600, false);
  scrollTop = 100;
  scroller.dispatchEvent(new Event("scroll"));
  resize(400, false);
  expect(scrollTop).toBe(200);
  stop();
  expect(clientWidthReads).toBe(0);
});

it("does not move the reader when the observer redelivers the same width", () => {
  const stop = preserveReadingPosition(scroller);
  resize(600);
  scrollTop = 100;
  scroller.dispatchEvent(new Event("scroll"));
  resize(600);
  expect(scrollTop).toBe(100);
  expect(frames.size).toBe(0);
  stop();
});
