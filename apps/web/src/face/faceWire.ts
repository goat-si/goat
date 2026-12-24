// What the page and the face worker (face.worker.ts) say to each other, and the canvas both have to agree on.
import { type FaceEngine, faceSizeRule } from "@goat2/bot-face/engine/still";
import type { FaceSubject } from "./faceStage.ts";

/** What the worker needs to know to draw a face. */
export type FacePicture = Pick<FaceSubject, "rig" | "color" | "seed" | "size" | "state">;

/** The theme's colours, read on the page because a worker has no styles. */
export interface FaceInks {
  readonly high: string;
  readonly middle: string;
  readonly core: string;
  readonly sheen: string;
  readonly ground: string;
  readonly eyes: string;
  readonly near: string;
  readonly memberEyes: string;
  /** The light on the edge of a body that is nearly black, or null for a body that needs none. */
  readonly edge: string | null;
}

/** The canvas in device pixels. */
export interface FaceSheet {
  readonly width: number;
  readonly height: number;
  /** Device pixels per face unit, and where the face's 0,0 is. */
  readonly scale: number;
  readonly x: number;
  readonly y: number;
}

type InputName = "play" | "lookAt" | "setHover" | "tap" | "dragStart" | "dragBy" | "dragEnd";
/** A call of the engine. */
export type FaceInput = { [K in InputName]: readonly [K, ...Parameters<FaceEngine[K]>] }[InputName];

export type ToFaceWorker = { readonly id: number } & (
  | { readonly type: "start"; readonly canvas: OffscreenCanvas; readonly picture: FacePicture; readonly inks: FaceInks; readonly sheet: FaceSheet }
  | { readonly type: "update"; readonly picture: FacePicture; readonly inks: FaceInks; readonly sheet: FaceSheet }
  | { readonly type: "input"; readonly input: FaceInput }
  | { readonly type: "pause"; readonly paused: boolean }
  | { readonly type: "stop" }
);

/** shown: the canvas has a picture. lost: the browser has emptied it, and may give it back. */
export interface FromFaceWorker {
  readonly id: number;
  readonly type: "shown" | "lost" | "failed";
}

/** Room for the largest picture of this size, on whole device and CSS pixels, or the browser would stretch it. */
export function faceSheet(size: number, ratio: number): FaceSheet & { readonly style: string } {
  const [x0, y0, x1, y1] = faceSizeRule(size).bounds;
  const scale = (size * ratio) / 20;
  const step = Number.isInteger(ratio) ? ratio : 1;
  const low = (at: number) => Math.floor(((at - 2) * scale) / step) * step;
  const high = (at: number) => Math.ceil(((at - 2) * scale) / step) * step;
  const left = low(x0);
  const top = low(y0);
  const width = high(x1) - left;
  const height = high(y1) - top;
  return {
    width,
    height,
    scale,
    x: -left - 2 * scale,
    y: -top - 2 * scale,
    style: `position:absolute;pointer-events:none;max-width:none;left:${left / ratio}px;top:${top / ratio}px;width:${width / ratio}px;height:${height / ratio}px`,
  };
}
