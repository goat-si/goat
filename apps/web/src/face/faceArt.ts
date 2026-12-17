// GOAT 2 seam (lane F, face engine; 2026-12-17 Recessed Precision Phase 13-14): eye drawing for any face,
// plus independent left/right split eye art for spherical perspective compositor layers.
import type { GoatBotFaceState, GoatBotHeadArt, GoatBotSplitEyeArt } from "@goat2/client/bot-face-head";

const HALF_WIDTH = 0.9;
const HALF_HEIGHT = 1.85;
/** Degrees the eyes' tops lean toward each other. */
const LEAN = 6;

const n = (value: number) => Number(value.toFixed(3));

/** A tall capsule centred on (x, y), its top turned by tilt degrees (positive leans right). */
function capsule(x: number, y: number, halfWidth: number, halfHeight: number, tilt: number) {
  const angle = (tilt * Math.PI) / 180;
  const up = { x: Math.sin(angle), y: -Math.cos(angle) };
  const side = { x: Math.cos(angle), y: Math.sin(angle) };
  const reach = Math.max(0, halfHeight - halfWidth);
  const top = { x: x + up.x * reach, y: y + up.y * reach };
  const bottom = { x: x - up.x * reach, y: y - up.y * reach };
  const r = halfWidth;
  return (
    "M" + n(top.x - side.x * r) + " " + n(top.y - side.y * r) +
    " A" + r + " " + r + " 0 0 1 " + n(top.x + side.x * r) + " " + n(top.y + side.y * r) +
    " L" + n(bottom.x + side.x * r) + " " + n(bottom.y + side.y * r) +
    " A" + r + " " + r + " 0 0 1 " + n(bottom.x - side.x * r) + " " + n(bottom.y - side.y * r) + " Z"
  );
}

/** Half-lidded eye (flat upper lid, rounded lower bowl, 0.42× idle height = 1.554u) for connecting state. */
function halfLid(x: number, y: number, halfWidth: number, lidHeight: number): string {
  const top = y - lidHeight * 0.32;
  const rx = halfWidth;
  const ry = Math.max(0.25, lidHeight);
  return (
    "M" + n(x - rx) + " " + n(top) +
    " L" + n(x + rx) + " " + n(top) +
    " A" + n(rx) + " " + n(ry) + " 0 0 1 " + n(x - rx) + " " + n(top) + " Z"
  );
}

/** An arc across an eye; a negative bend bows it upward. */
function arc(x: number, y: number, halfSpan: number, bend: number): string {
  return "M" + n(x - halfSpan) + " " + n(y) + " Q" + n(x) + " " + n(y + bend) + " " + n(x + halfSpan) + " " + n(y);
}

export interface FaceEyeCentres {
  readonly left: number;
  readonly right: number;
  readonly y: number;
}

/** Per-eye split art for any face (member or GOAT) so left/right eyes run on separate compositor layers. */
export function faceSplitEyeArt(state: GoatBotFaceState, { left: LEFT, right: RIGHT, y: EYE_Y }: FaceEyeCentres): GoatBotSplitEyeArt {
  const cx = (LEFT + RIGHT) / 2;
  const mouthY = EYE_Y + 3.45;
  switch (state) {
    case "reading":
      return {
        left: { fill: capsule(LEFT, EYE_Y + 0.7, 0.81, 1.48, LEAN), stroke: "" },
        right: { fill: capsule(RIGHT, EYE_Y + 0.7, 0.81, 1.48, -LEAN), stroke: "" },
        sleepMark: false,
        accent: "M" + n(cx - 1.1) + " " + n(EYE_Y + 4.05) + " H" + n(cx + 1.1),
      };
    case "working":
      return {
        left: { fill: capsule(LEFT, EYE_Y + 0.3, HALF_WIDTH, 1.02, LEAN), stroke: "" },
        right: { fill: capsule(RIGHT, EYE_Y + 0.3, HALF_WIDTH, 1.02, -LEAN), stroke: "" },
        sleepMark: false,
        accent: arc(cx, EYE_Y + 3.65, 1.05, 0.55),
      };
    case "connecting":
      return {
        left: { fill: halfLid(LEFT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42), stroke: "" },
        right: { fill: halfLid(RIGHT, EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42), stroke: "" },
        sleepMark: false,
        eyesOpacity: 0.72,
      };
    case "waiting":
      return {
        left: { fill: "", stroke: arc(LEFT, EYE_Y + 0.6, 1.4, -1.8) },
        right: { fill: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), stroke: "" },
        sleepMark: false,
        accent: arc(cx, mouthY, 1.25, 0.9),
      };
    case "failed":
      return {
        left: { fill: "", stroke: "M" + n(LEFT + 1.2) + " " + n(EYE_Y - 0.3) + " L" + n(LEFT - 1.2) + " " + n(EYE_Y + 0.8) },
        right: { fill: "", stroke: "M" + n(RIGHT - 1.2) + " " + n(EYE_Y - 0.3) + " L" + n(RIGHT + 1.2) + " " + n(EYE_Y + 0.8) },
        sleepMark: false,
        accent: arc(cx, EYE_Y + 4.2, 1.25, -0.9),
      };
    case "finished":
      return {
        left: { fill: "", stroke: arc(LEFT, EYE_Y + 0.9, 1.4, -2.4) },
        right: { fill: "", stroke: arc(RIGHT, EYE_Y + 0.9, 1.4, -2.4) },
        sleepMark: false,
        accent: arc(cx, EYE_Y + 3.25, 1.6, 1.45),
      };
    case "sleeping":
      return {
        left: { fill: "", stroke: "M" + n(LEFT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(LEFT + 1.3) },
        right: { fill: "", stroke: "M" + n(RIGHT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(RIGHT + 1.3) },
        sleepMark: true,
      };
    default:
      return {
        left: { fill: capsule(LEFT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, LEAN), stroke: "" },
        right: { fill: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), stroke: "" },
        sleepMark: false,
      };
  }
}

/** v1's HEAD_ART for a state (faceHead.ts:112-160), drawn at these eye centres. */
export function faceArt(state: GoatBotFaceState, centres: FaceEyeCentres): GoatBotHeadArt {
  const split = faceSplitEyeArt(state, centres);
  const eyes = [split.left.fill, split.right.fill].filter(Boolean).join(" ");
  const strokes = [split.left.stroke, split.right.stroke].filter(Boolean).join(" ");
  return {
    eyes,
    strokes,
    sleepMark: split.sleepMark,
    ...(split.accent !== undefined ? { accent: split.accent } : {}),
    ...(split.eyesOpacity !== undefined ? { eyesOpacity: split.eyesOpacity } : {}),
  };
}

/** GOAT Bot's own centres (faceHead.ts:41-43); faceArt(state, GOAT_BOT_EYES) equals v1 goatBotHeadArt(state). */
export const GOAT_BOT_EYES: FaceEyeCentres = { left: 8.9, right: 15.1, y: 12.4 };
