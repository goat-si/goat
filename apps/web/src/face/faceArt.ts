// GOAT 2 seam (lane F, face engine; owner FACE FINAL, PRD goat2-design b794ff3): v1 faceHead.ts's eye drawing for any face.
// v1 draws GOAT Bot's eyes at fixed centres (faceHead.ts:41-43 LEFT 8.9, RIGHT 15.1, EYE_Y 12.4); member bots use the
// same drawing at their shape's eye centres in the same 20-unit box (the owner's reference, goat2-design motion/index.html
// art(), is this code parameterised). Everything below is v1's (faceHead.ts:44-160), with LEFT / RIGHT / EYE_Y as inputs.
import type { GoatBotFaceState, GoatBotHeadArt } from "@goat2/client/bot-face-head";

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

/** An arc across an eye; a negative bend bows it upward. */
function arc(x: number, y: number, halfSpan: number, bend: number): string {
  return "M" + n(x - halfSpan) + " " + n(y) + " Q" + n(x) + " " + n(y + bend) + " " + n(x + halfSpan) + " " + n(y);
}

export interface FaceEyeCentres {
  readonly left: number;
  readonly right: number;
  readonly y: number;
}

/** v1's HEAD_ART for a state (faceHead.ts:112-160), drawn at these eye centres. */
export function faceArt(state: GoatBotFaceState, { left: LEFT, right: RIGHT, y: EYE_Y }: FaceEyeCentres): GoatBotHeadArt {
  const eyePair = (halfWidth: number, halfHeight: number, drop: number) =>
    capsule(LEFT, EYE_Y + drop, halfWidth, halfHeight, LEAN) + " " + capsule(RIGHT, EYE_Y + drop, halfWidth, halfHeight, -LEAN);
  const cx = (LEFT + RIGHT) / 2;
  const mouthY = EYE_Y + 3.45;
  switch (state) {
    // Looking down at what it reads; the sweep is faceMotion's.
    case "reading":
      return {
        eyes: eyePair(0.81, 1.48, 0.7),
        strokes: "",
        sleepMark: false,
        accent: "M" + n(cx - 1.1) + " " + n(EYE_Y + 4.05) + " H" + n(cx + 1.1),
      };
    case "working":
      return {
        eyes: eyePair(HALF_WIDTH, 1.02, 0.3),
        strokes: "",
        sleepMark: false,
        accent: arc(cx, EYE_Y + 3.65, 1.05, 0.55),
      };
    case "waiting":
      return {
        eyes: capsule(RIGHT, EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN),
        strokes: arc(LEFT, EYE_Y + 0.6, 1.4, -1.8),
        sleepMark: false,
        accent: arc(cx, mouthY, 1.25, 0.9),
      };
    case "failed":
      return {
        eyes: "",
        strokes: "M" + n(LEFT + 1.2) + " " + n(EYE_Y - 0.3) + " L" + n(LEFT - 1.2) + " " + n(EYE_Y + 0.8) +
          " M" + n(RIGHT - 1.2) + " " + n(EYE_Y - 0.3) + " L" + n(RIGHT + 1.2) + " " + n(EYE_Y + 0.8),
        sleepMark: false,
        accent: arc(cx, EYE_Y + 4.2, 1.25, -0.9),
      };
    case "finished":
      return {
        eyes: "",
        strokes: arc(LEFT, EYE_Y + 0.9, 1.4, -2.4) + " " + arc(RIGHT, EYE_Y + 0.9, 1.4, -2.4),
        sleepMark: false,
        accent: arc(cx, EYE_Y + 3.25, 1.6, 1.45),
      };
    case "sleeping":
      return {
        eyes: "",
        strokes: "M" + n(LEFT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(LEFT + 1.3) + " M" + n(RIGHT - 1.3) + " " + n(EYE_Y + 0.4) + " H" + n(RIGHT + 1.3),
        sleepMark: true,
      };
    default:
      return { eyes: eyePair(HALF_WIDTH, HALF_HEIGHT, 0), strokes: "", sleepMark: false };
  }
}

/** GOAT Bot's own centres (faceHead.ts:41-43); faceArt(state, GOAT_BOT_EYES) equals v1 goatBotHeadArt(state). */
export const GOAT_BOT_EYES: FaceEyeCentres = { left: 8.9, right: 15.1, y: 12.4 };
