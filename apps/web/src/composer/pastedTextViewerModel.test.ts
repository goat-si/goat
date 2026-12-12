// @vitest-environment jsdom
// P15-2: the viewer model holds a worker and at most one timer only while its scroll element is attached.
import { afterEach, beforeEach, expect, it } from "vitest";
import type { PastedTextViewerRequest } from "./pastedTextViewerProtocol.ts";
import { PastedTextViewerModel } from "./pastedTextViewerModel.ts";

const NativeResizeObserver = globalThis.ResizeObserver;
beforeEach(() => {
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver;
});
afterEach(() => {
  globalThis.ResizeObserver = NativeResizeObserver;
});

class FakeWorker {
  readonly posted: PastedTextViewerRequest[] = [];
  terminated = false;
  postMessage(message: PastedTextViewerRequest) { this.posted.push(message); }
  addEventListener() {}
  removeEventListener() {}
  terminate() { this.terminated = true; }
}

it("starts the worker on attach and ends it and its timer on detach", () => {
  const workers: FakeWorker[] = [];
  const model = new PastedTextViewerModel("a\nb\nc", 3, () => {
    const worker = new FakeWorker();
    workers.push(worker);
    return worker as unknown as Worker;
  });
  // The first screen is there before any worker answers.
  expect(model.getSnapshot().chunks.get(0)?.texts).toEqual(["a", "b", "c"]);
  expect(model.liveResources()).toEqual({ workers: 0, timers: 0 });
  const node = document.createElement("div");
  const detach = model.attachScroller(node);
  expect(model.liveResources()).toEqual({ workers: 1, timers: 0 });
  expect(workers[0]?.posted[0]).toEqual({ type: "load", doc: 0, text: "a\nb\nc" });
  model.markCopied();
  expect(model.liveResources()).toEqual({ workers: 1, timers: 1 });
  detach?.();
  expect(model.liveResources()).toEqual({ workers: 0, timers: 0 });
  expect(workers[0]?.terminated).toBe(true);
  expect(model.getSnapshot().copied).toBe(false);
  // A clipboard write that finishes after the viewer closed starts no timer.
  model.markCopied();
  expect(model.liveResources()).toEqual({ workers: 0, timers: 0 });
  expect(model.getSnapshot().copied).toBe(false);
  // Attached again (React's StrictMode double ref call): a new worker with the same body.
  const again = model.attachScroller(node);
  expect(workers).toHaveLength(2);
  expect(workers[1]?.posted[0]).toEqual({ type: "load", doc: 0, text: "a\nb\nc" });
  again?.();
  expect(model.liveResources()).toEqual({ workers: 0, timers: 0 });
});
