// Real Chromium pixels: an upright snapshot lands where the live frame of a turned simulator has the same content.
import { expect, it } from "vitest";

import { snapshotInLiveSpace } from "./snapshotOrientation.ts";

const RED = [255, 0, 0];
const BLUE = [0, 0, 255];

/** White, with a red mark at the upright top left and a blue one at the top right. */
async function upright(width: number, height: number): Promise<ImageBitmap> {
  const canvas = new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d")!;
  context.fillStyle = "#fff";
  context.fillRect(0, 0, width, height);
  context.fillStyle = "#f00";
  context.fillRect(0, 0, 10, 10);
  context.fillStyle = "#00f";
  context.fillRect(width - 10, 0, 10, 10);
  return createImageBitmap(canvas);
}

function pixel(picture: ImageBitmap | OffscreenCanvas, x: number, y: number): number[] {
  const canvas = new OffscreenCanvas(picture.width, picture.height);
  const context = canvas.getContext("2d")!;
  context.drawImage(picture, 0, 0);
  return [...context.getImageData(x, y, 1, 1).data.slice(0, 3)];
}

const screen = (orientation: "portrait" | "portrait_upside_down" | "landscape_left" | "landscape_right") => ({
  width: 60,
  height: 100,
  orientation,
});

it("turns a landscape snapshot into the portrait framebuffer, both ways", async () => {
  const left = snapshotInLiveSpace(await upright(100, 60), screen("landscape_left"));
  expect([left.width, left.height]).toEqual([60, 100]);
  expect(pixel(left, 5, 95)).toEqual(RED);
  expect(pixel(left, 5, 5)).toEqual(BLUE);

  const right = snapshotInLiveSpace(await upright(100, 60), screen("landscape_right"));
  expect([right.width, right.height]).toEqual([60, 100]);
  expect(pixel(right, 55, 5)).toEqual(RED);
  expect(pixel(right, 55, 95)).toEqual(BLUE);
});

it("turns an upside down snapshot by half", async () => {
  const down = snapshotInLiveSpace(await upright(60, 100), screen("portrait_upside_down"));
  expect([down.width, down.height]).toEqual([60, 100]);
  expect(pixel(down, 55, 95)).toEqual(RED);
  expect(pixel(down, 5, 95)).toEqual(BLUE);
});

it("leaves pictures alone that already match the live frame", async () => {
  const portrait = await upright(60, 100);
  expect(snapshotInLiveSpace(portrait, screen("portrait"))).toBe(portrait);
  expect(snapshotInLiveSpace(portrait, screen("landscape_left"))).toBe(portrait);
  expect(snapshotInLiveSpace(portrait, null)).toBe(portrait);
  const wide = await upright(100, 60);
  expect(snapshotInLiveSpace(wide, { width: 100, height: 60, orientation: "landscape_left" })).toBe(wide);
});
