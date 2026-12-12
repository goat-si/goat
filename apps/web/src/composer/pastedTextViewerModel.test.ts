// @vitest-environment jsdom
// P15-2: the viewer model holds a worker and at most one timer only while its scroll element is attached, and an edit
// sent just before the viewer closes still reaches the composer before the worker ends.
import { afterEach, beforeEach, expect, it } from "vitest";
import { buildPastedTextChipMeta } from "@goat2/client";
import type { PastedTextViewerRequest, PastedTextViewerResult } from "./pastedTextViewerProtocol.ts";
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
  readonly #listeners = new Set<(event: MessageEvent<PastedTextViewerResult>) => void>();
  terminated = false;
  postMessage(message: PastedTextViewerRequest) { this.posted.push(message); }
  addEventListener(type: string, listener: (event: MessageEvent<PastedTextViewerResult>) => void) { if (type === "message") this.#listeners.add(listener); }
  removeEventListener(type: string, listener: (event: MessageEvent<PastedTextViewerResult>) => void) { if (type === "message") this.#listeners.delete(listener); }
  terminate() { this.terminated = true; }
  answer(data: PastedTextViewerResult) { for (const listener of this.#listeners) listener({ data } as MessageEvent<PastedTextViewerResult>); }
}

function setup(text: string, lineCount: number) {
  const workers: FakeWorker[] = [];
  const model = new PastedTextViewerModel(text, lineCount, () => {
    const worker = new FakeWorker();
    workers.push(worker);
    return worker as unknown as Worker;
  });
  return { model, workers, node: document.createElement("div") };
}

it("starts the worker on attach and ends it and its timer on detach", () => {
  const { model, workers, node } = setup("a\nb\nc", 3);
  // The first screen is there before any worker answers.
  expect(model.getSnapshot().chunks.get(0)?.texts).toEqual(["a", "b", "c"]);
  expect(model.liveResources()).toEqual({ workers: 0, timers: 0 });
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

it("hands an edit sent just before the close to the composer, then ends the worker", async () => {
  const { model, workers, node } = setup("a\nb\nc", 3);
  const detach = model.attachScroller(node);
  model.beginEdit(1);
  model.setEditText("B");
  const edited = model.commitEdit();
  const sent = workers[0]?.posted.find((message) => message.type === "edit");
  expect(sent).toMatchObject({ type: "edit", row: 1, text: "B" });
  detach?.();
  // Closed with the edit on its way: the worker stays until it answers (bounded by a drain timer).
  expect(workers[0]?.terminated).toBe(false);
  expect(model.liveResources()).toEqual({ workers: 1, timers: 1 });
  const nextDoc = sent?.type === "edit" ? sent.nextDoc : -1;
  workers[0]?.answer({ type: "edited", doc: nextDoc, rowCount: 3, text: "a\nB\nc", meta: buildPastedTextChipMeta("a\nB\nc") });
  await expect(edited).resolves.toMatchObject({ text: "a\nB\nc" });
  expect(workers[0]?.terminated).toBe(true);
  expect(model.liveResources()).toEqual({ workers: 0, timers: 0 });
});

it("edits a row only once the worker has given it for the body on screen", () => {
  const { model, workers, node } = setup("a\nb\nc", 3);
  model.attachScroller(node);
  // Another revision (undo): its rows are not the ones on screen until the worker answers.
  model.load("x\ny\nz");
  model.beginEdit(0);
  expect(model.getSnapshot().editing).toBeNull();
  expect(model.getSnapshot().rowCount).toBe(3);
  const load = workers[0]?.posted.filter((message) => message.type === "load").at(-1);
  const doc = load?.type === "load" ? load.doc : -1;
  workers[0]?.answer({ type: "chunk", doc, chunk: 0, texts: ["x", "y", "z"], lines: [0, 1, 2], continued: [] });
  model.beginEdit(0);
  expect(model.getSnapshot().editing).toEqual({ row: 0, text: "x" });
});
