// The clock and the canvas of the moving face, run here on the page so its frames can be counted. face.worker.ts runs the
// same class in the worker.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { FaceMotor } from "./faceMotor.ts";
import { faceSheet, type FaceInks, type FacePicture } from "./faceWire.ts";

const INKS: FaceInks = { high: "#2B2D32", middle: "#121316", core: "#08090B", sheen: "rgb(255 255 255 / 0.06)", ground: "rgb(0 0 0 / 0.14)", eyes: "#FFFFFF", near: "#30333A", memberEyes: "#FFFFFF" };
const HERO: FacePicture = { rig: "goat", color: null, seed: "motor", size: 140, state: "working" };

let motor: FaceMotor;
let canvas: OffscreenCanvas;
const asked = () => vi.mocked(globalThis.requestAnimationFrame).mock.calls.length;
const pass = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
beforeEach(() => {
  vi.spyOn(globalThis, "requestAnimationFrame");
});
afterEach(() => {
  motor.stop();
  vi.restoreAllMocks();
});

async function start(picture: FacePicture, inks = INKS, failed = () => {}): Promise<void> {
  const sheet = faceSheet(picture.size, 1);
  canvas = new OffscreenCanvas(sheet.width, sheet.height);
  await new Promise<void>((shown) => {
    motor = new FaceMotor(canvas, picture, inks, sheet, shown, failed);
  });
}
async function framesIn(ms: number): Promise<number> {
  const before = asked();
  await pass(ms);
  return asked() - before;
}

it("draws a list face at most 30 times a second and a hero face more often", async () => {
  await start({ ...HERO, size: 40 });
  expect(await framesIn(1000)).toBeLessThan(34);
  motor.stop();
  await start(HERO);
  expect(await framesIn(1000)).toBeGreaterThan(36);
});

it("asks for no frame while the engine rests, and wakes for an input", async () => {
  await start({ ...HERO, state: "failed" });
  await pass(3000);
  expect(await framesIn(600)).toBe(0);
  motor.input(["tap"]);
  expect(await framesIn(300)).toBeGreaterThan(5);
});

it("asks for no frame while it is paused, not even for an input, and goes on after it", async () => {
  await start(HERO);
  motor.pause(true);
  motor.input(["tap"]);
  expect(await framesIn(300)).toBe(0);
  motor.pause(false);
  expect(await framesIn(300)).toBeGreaterThan(5);
  motor.stop();
  expect(await framesIn(300)).toBe(0);
});

it("does not draw a frame that looks like the last one", async () => {
  await start({ ...HERO, state: "connecting" });
  const drawn = vi.spyOn(OffscreenCanvasRenderingContext2D.prototype, "clearRect");
  const before = asked();
  // Each ends the rest without a change to the picture.
  for (let i = 0; i < 5; i++) {
    motor.input(["setHover", false]);
    await pass(40);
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
  expect(await framesIn(200)).toBe(0);
});
