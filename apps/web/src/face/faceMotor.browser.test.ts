// The clock and the canvas of the moving face, run here on the page so its frames can be counted. face.worker.ts runs the
// same class in the worker.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { FaceMotor } from "./faceMotor.ts";
import { faceSheet, type FaceInks, type FacePicture } from "./faceWire.ts";

const INKS: FaceInks = { high: "#2B2D32", middle: "#121316", core: "#08090B", sheen: "rgb(255 255 255 / 0.06)", ground: "rgb(0 0 0 / 0.14)", eyes: "#FFFFFF", near: "#30333A", memberEyes: "#FFFFFF", edge: null };
const HERO: FacePicture = { rig: "goat", color: null, seed: "motor", size: 140, state: "working" };

let motor: FaceMotor;
let canvas: OffscreenCanvas;
const asked = () => vi.mocked(globalThis.requestAnimationFrame).mock.calls.length;
const nextFrame = requestAnimationFrame.bind(globalThis);
/** Waits for frames of the page, which come whether or not the face asks for any. */
async function frames(count: number): Promise<void> {
  for (let i = 0; i < count; i++) await new Promise(nextFrame);
}
/** The engine rests: a timer far away is all it waits for. */
const rests = (timers: { readonly mock: { readonly calls: readonly (readonly unknown[])[] } }) =>
  vi.waitFor(() => expect(timers.mock.calls.some(([, ms]) => Number(ms) > 60_000)).toBe(true), { timeout: 10_000 });
beforeEach(() => {
  vi.spyOn(globalThis, "requestAnimationFrame");
});
afterEach(() => {
  motor.stop();
  vi.restoreAllMocks();
});

async function start(picture: FacePicture, inks = INKS, failed = () => {}, shown = () => {}, lost = () => {}): Promise<void> {
  const sheet = faceSheet(picture.size, 1);
  canvas = new OffscreenCanvas(sheet.width, sheet.height);
  await new Promise<void>((ready) => {
    motor = new FaceMotor(canvas, picture, inks, sheet, () => { shown(); ready(); }, lost, failed);
  });
}
/** What the face asks for while the page has this many frames. */
async function askedIn(count: number): Promise<number> {
  const before = asked();
  await frames(count);
  return asked() - before;
}
/** Frames per second over the next 30 that the face asks for. */
async function rate(): Promise<number> {
  const before = asked();
  const from = performance.now();
  await vi.waitFor(() => expect(asked() - before).toBeGreaterThanOrEqual(30), { timeout: 5000, interval: 5 });
  return ((asked() - before) * 1000) / (performance.now() - from);
}

it("draws a list face at most 30 times a second and a hero face more often", async () => {
  await start({ ...HERO, size: 40 });
  expect(await rate()).toBeLessThan(34);
  motor.stop();
  await start(HERO);
  expect(await rate()).toBeGreaterThan(36);
});

it("asks for no frame while the engine rests, and wakes for an input", async () => {
  const timers = vi.spyOn(globalThis, "setTimeout");
  await start({ ...HERO, state: "failed" });
  await rests(timers);
  expect(await askedIn(30)).toBe(0);
  motor.input(["tap"]);
  expect(await askedIn(20)).toBeGreaterThan(5);
});

it("draws a resting face again when the browser gives its canvas back, and asks for no frame", async () => {
  const timers = vi.spyOn(globalThis, "setTimeout");
  const shown = vi.fn();
  const lost = vi.fn();
  await start({ ...HERO, state: "failed" }, INKS, undefined, shown, lost);
  await rests(timers);
  const context = canvas.getContext("2d")!;
  const ink = () => context.getImageData(0, 0, canvas.width, canvas.height).data.reduce((sum, value, i) => sum + (i % 4 === 3 ? value : 0), 0);
  const before = ink();
  shown.mockClear();
  canvas.dispatchEvent(new Event("contextlost"));
  expect(lost).toHaveBeenCalledOnce();
  context.reset();
  expect(ink()).toBe(0);
  canvas.dispatchEvent(new Event("contextrestored"));
  // Edges may round a little differently.
  expect(Math.abs(ink() - before) / before).toBeLessThan(0.01);
  expect(shown).toHaveBeenCalledOnce();
  expect(await askedIn(10)).toBe(0);
});

it("asks for no frame while it is paused, not even for an input, and goes on after it", async () => {
  await start(HERO);
  motor.pause(true);
  motor.input(["tap"]);
  expect(await askedIn(20)).toBe(0);
  motor.pause(false);
  expect(await askedIn(20)).toBeGreaterThan(5);
  motor.stop();
  expect(await askedIn(20)).toBe(0);
});

it("leaves no frame and no timer when it stops in the middle of a spin", async () => {
  await start({ ...HERO, state: "idle" });
  motor.input(["play", "spin"]);
  expect(await askedIn(20)).toBeGreaterThan(5);
  const timers = vi.spyOn(globalThis, "setTimeout");
  motor.stop();
  expect(await askedIn(20)).toBe(0);
  expect(timers).not.toHaveBeenCalled();
});

it("keeps its picture and waits for no timer while it is paused at rest", async () => {
  const timers = vi.spyOn(globalThis, "setTimeout");
  const cleared = vi.spyOn(globalThis, "clearTimeout");
  await start({ ...HERO, state: "failed" });
  await rests(timers);
  const pending = timers.mock.results[timers.mock.calls.findIndex(([, ms]) => Number(ms) > 60_000)]!.value;
  const drawn = vi.spyOn(OffscreenCanvasRenderingContext2D.prototype, "clearRect");
  motor.pause(true);
  expect(cleared).toHaveBeenCalledWith(pending);
  expect(await askedIn(10)).toBe(0);
  expect(drawn).not.toHaveBeenCalled();
});

it("does not draw a frame that looks like the last one", async () => {
  await start({ ...HERO, state: "connecting" });
  const drawn = vi.spyOn(OffscreenCanvasRenderingContext2D.prototype, "clearRect");
  const before = asked();
  // Each ends the rest without a change to the picture.
  for (let i = 0; i < 5; i++) {
    motor.input(["setHover", false]);
    await frames(3);
  }
  expect(asked() - before).toBeGreaterThan(2);
  expect(drawn).not.toHaveBeenCalled();
});

it("puts the sheen on the lower right of the head and never on an eye", async () => {
  await start({ ...HERO, state: "idle" }, { ...INKS, sheen: "rgb(255 0 0)", eyes: "rgb(0 255 0)" });
  const sheet = faceSheet(HERO.size, 1);
  const at = (x: number, y: number) => [...canvas.getContext("2d")!.getImageData(Math.round(x * sheet.scale + sheet.x), Math.round(y * sheet.scale + sheet.y), 1, 1).data];
  expect(at(14.2, 17.8)[0]).toBeGreaterThan(200);
  expect(at(8, 8)[0]).toBeLessThan(80);
  expect(at(15.1, 12.4)).toEqual([0, 255, 0, 255]);
});

it("tells when it cannot draw, and stops", async () => {
  const failed = vi.fn();
  await start(HERO, INKS, failed);
  vi.spyOn(OffscreenCanvasRenderingContext2D.prototype, "clearRect").mockImplementation(() => {
    throw new Error("context lost");
  });
  await vi.waitFor(() => expect(failed).toHaveBeenCalledOnce(), { timeout: 3000 });
  expect(await askedIn(12)).toBe(0);
});
