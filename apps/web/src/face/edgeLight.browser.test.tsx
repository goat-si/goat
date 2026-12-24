// The light on the edge of a nearly black bot in dark is painted twice: by the still SVG and by the canvas that covers it.
// Both are painted here with the page's own colours and compared, so neither can lose the light alone.
import { createFaceEngine, FACE_RIG } from "@goat2/bot-face/engine";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { afterEach, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import { BotFaceDrawing } from "./BotFaceV1.tsx";
import { FacePainter } from "./facePainter.ts";
import type { ToFaceWorker } from "./faceWire.ts";

const SIZE = 200;
/** The page's dark ground, so a see-through pixel counts as what a person sees. */
const GROUND = [0x16, 0x17, 0x1b] as const;

afterEach(() => {
  document.documentElement.classList.remove("dark");
  vi.restoreAllMocks();
});

const pixels = (picture: CanvasImageSource): Uint8ClampedArray => {
  const canvas = new OffscreenCanvas(SIZE, SIZE);
  const context = canvas.getContext("2d")!;
  context.fillStyle = `rgb(${GROUND.join(" ")})`;
  context.fillRect(0, 0, SIZE, SIZE);
  context.drawImage(picture, 0, 0);
  return context.getImageData(0, 0, SIZE, SIZE).data;
};

/** Percent of the head's pixels that look different in the two pictures. */
function difference(one: Uint8ClampedArray, other: Uint8ClampedArray): number {
  const furthest = (a: ArrayLike<number>, at: number, b: ArrayLike<number>, from: number) => Math.max(...[0, 1, 2].map((i) => Math.abs(a[at + i]! - b[from + i]!)));
  let different = 0;
  let head = 0;
  for (let at = 0; at < one.length; at += 4) {
    if (furthest(one, at, GROUND, 0) > 2 || furthest(other, at, GROUND, 0) > 2) head++;
    if (furthest(one, at, other, at) > 6) different++;
  }
  expect(head).toBeGreaterThan(10_000);
  return (100 * different) / head;
}

/** The still face as the page paints it. An SVG in an image has no page around it, so the theme's colours go in first. */
async function stillPixels(face: HTMLElement): Promise<Uint8ClampedArray> {
  const svg = face.querySelector<SVGSVGElement>("[data-face] > svg")!.cloneNode(true) as SVGSVGElement;
  const style = getComputedStyle(face);
  // GOAT's body takes the person's colour from the page.
  svg.style.color = style.color;
  svg.setAttribute("width", String(SIZE));
  svg.setAttribute("height", String(SIZE));
  const drawn = new XMLSerializer().serializeToString(svg).replace(/var\((--[\w-]+)(?:, (?:[^()]|\([^()]*\))*)?\)/g, (_, name: string) => style.getPropertyValue(name).trim());
  const image = new Image();
  image.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(drawn);
  await image.decode();
  return pixels(image);
}

it.each(["goat", "round", "cat", "star"] as const)("a black %s in dark has the same edge light still and on the canvas", async (shape) => {
  document.documentElement.classList.add("dark");
  const told = vi.spyOn(Worker.prototype, "postMessage");
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    flushSync(() => root.render(<BotFaceDrawing shape={shape} color="#101114" main={shape === "goat"} size={SIZE} place="header" state="idle" seed="edge" />));
    const start = await vi.waitFor(() => {
      const message = told.mock.calls.map(([sent]) => sent as ToFaceWorker).find(({ type }) => type === "start");
      if (message?.type !== "start") throw new Error("The face has not started to move.");
      return message;
    }, { timeout: 5000 });
    const { picture, inks } = start;
    const still = await stillPixels(host.querySelector<HTMLElement>("[data-bot-face]")!);

    const sheet = { width: SIZE, height: SIZE, scale: SIZE / 20, x: -SIZE / 10, y: -SIZE / 10 };
    const moving = (edge: string | null) => {
      const canvas = new OffscreenCanvas(SIZE, SIZE);
      new FacePainter(FACE_RIG, canvas, picture, { ...inks, edge }, sheet).draw(createFaceEngine({ rig: picture.rig, seed: "edge", sizePx: SIZE, state: "idle" }).rest());
      return pixels(canvas);
    };
    expect(difference(still, moving(inks.edge)), "the still picture and the canvas").toBeLessThan(5);
    expect(difference(still, moving(null)), "the light itself").toBeGreaterThan(20);
  } finally {
    root.unmount();
    host.remove();
  }
});
