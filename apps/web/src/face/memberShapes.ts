// GOAT 2 seam (lane F, face engine): member bot shapes in v1's face box. A member's body is its packages/bot-face shape
// (40-unit box) drawn into GOAT Bot's 20-unit box (viewBox "2 2 20 20") with translate(2 0) scale(0.5), with no horns,
// tuft or snout (owner FACE FINAL); its eye centres are the shape's eye rects' centres in that box (the reference's L, R, Y).
import { SHAPES } from "@goat2/bot-face";
import { type FaceState, SHAPE_RISE } from "@goat2/bot-face/engine/still";
import type { GoatBotEyeCentres } from "@goat2/client/bot-face-head";

export const MEMBER_BODY_TRANSFORM = "translate(2 0) scale(0.5)";
const EYE_HALF = { x: 1.6, y: 3.3 }; // the shape's eye rect is 3.2 x 6.6 (BotFace eye rects)

export type MemberShapeId = keyof typeof SHAPES;
export const memberShapeId = (shape: string): MemberShapeId => (Object.hasOwn(SHAPES, shape) ? shape : "squircle") as MemberShapeId;

/** The eye centres of a still face, at the height the engine starts from in that state. */
export function memberEyes(shape: MemberShapeId, state: FaceState): GoatBotEyeCentres {
  const [left, right] = SHAPES[shape].eyes;
  if (left === undefined || right === undefined) {
    throw new TypeError(`member shape ${shape} is missing an eye`);
  }
  const at = (eye: { readonly x: string; readonly y: string }) => ({ x: 2 + (Number(eye.x) + EYE_HALF.x) / 2, y: (Number(eye.y) + EYE_HALF.y) / 2 });
  const l = at(left), r = at(right);
  return { left: Number(l.x.toFixed(3)), right: Number(r.x.toFixed(3)), y: Number((l.y - (SHAPE_RISE[shape]?.[state] ?? 0)).toFixed(3)) };
}

export function memberBody(shape: MemberShapeId): string {
  return SHAPES[shape].body;
}
