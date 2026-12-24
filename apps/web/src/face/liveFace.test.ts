// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import type { FaceSubject } from "./faceStage.ts";
import { createLiveFace, IDLE_WORKER_MS, RECLAIM_WORKER_MIN_IDLE_MS } from "./liveFace.ts";

const workers: FakeWorker[] = [];
class FakeWorker {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onerror: ((event: { preventDefault(): void }) => void) | null = null;
  readonly sent: { type: string }[] = [];
  readonly terminate = vi.fn();
  constructor() { workers.push(this); }
  postMessage(message: { type: string }) { this.sent.push(message); }
}
const subject = { rig: "goat", color: null, seed: "s", size: 96, state: "idle", rank: 1, since: null, preview: false } as unknown as FaceSubject;
const face = () => createLiveFace(document.body.appendChild(document.createElement("div")), subject, () => {})!;
const alive = () => workers.filter((worker) => worker.terminate.mock.calls.length === 0).length;

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("Worker", FakeWorker);
  HTMLCanvasElement.prototype.transferControlToOffscreen = () => ({}) as OffscreenCanvas;
});
afterEach(() => {
  vi.advanceTimersByTime(IDLE_WORKER_MS);
  expect(alive()).toBe(0);
  workers.length = 0;
  document.body.replaceChildren();
  Reflect.deleteProperty(HTMLCanvasElement.prototype, "transferControlToOffscreen");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("ends the worker a while after its last face, never under one, and starts a new one for the next face", () => {
  const first = face();
  const second = face();
  vi.advanceTimersByTime(IDLE_WORKER_MS * 2);
  first.stop(false);
  vi.advanceTimersByTime(IDLE_WORKER_MS * 2);
  expect([workers.length, alive()]).toEqual([1, 1]);
  second.stop(false);
  vi.advanceTimersByTime(IDLE_WORKER_MS - 1);
  // A face that comes back in time keeps the worker.
  const back = face();
  vi.advanceTimersByTime(IDLE_WORKER_MS * 2);
  expect([workers.length, alive()]).toEqual([1, 1]);
  back.stop(false);
  vi.advanceTimersByTime(IDLE_WORKER_MS);
  expect(alive()).toBe(0);
  const next = face();
  expect(workers).toHaveLength(2);
  expect(workers[1]!.sent.map(({ type }) => type)).toEqual(["start"]);
  next.play("nod");
  expect(workers[1]!.sent.at(-1)).toMatchObject({ type: "input", input: ["play", "nod"] });
  next.stop(false);
});

it("ends an idle worker on a deep reclaim pass, but not one that draws or just handed back", () => {
  const shown = face();
  noteIdleReclaimCandidate("memory-watchdog");
  expect(alive()).toBe(1);
  shown.stop(true);
  noteIdleReclaimCandidate("memory-watchdog");
  expect(alive()).toBe(1);
  vi.advanceTimersByTime(RECLAIM_WORKER_MIN_IDLE_MS);
  noteIdleReclaimCandidate("thread-switch");
  expect(alive()).toBe(1);
  noteIdleReclaimCandidate("window-hidden");
  expect(alive()).toBe(0);
});

it("leaves no worker behind a face that cannot start", () => {
  HTMLCanvasElement.prototype.transferControlToOffscreen = () => { throw new Error("no offscreen canvas"); };
  expect(createLiveFace(document.createElement("div"), subject, () => {})).toBeNull();
  expect(alive()).toBe(1);
  vi.advanceTimersByTime(IDLE_WORKER_MS);
  expect(alive()).toBe(0);
});

it("measures every keystroke on one 1x1 canvas", () => {
  const measureText = vi.fn(() => ({ width: 40 }));
  const context = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ font: "", measureText } as never);
  const shown = face();
  const input = document.body.appendChild(document.createElement("textarea"));
  const made = vi.spyOn(document, "createElement");
  for (const text of ["a", "ab", "abc"]) {
    input.value = text;
    shown.lookToward(input, 100);
  }
  expect(measureText.mock.calls).toEqual([["a"], ["ab"], ["abc"]]);
  expect(made.mock.results.filter(({ value }) => value instanceof HTMLCanvasElement)).toHaveLength(1);
  expect(context).toHaveBeenCalledTimes(1);
  expect(context.mock.contexts[0]).toMatchObject({ width: 1, height: 1 });
  shown.stop(false);
});
