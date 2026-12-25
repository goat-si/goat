// What a page of still faces needs: names, types and size rules, without the engine and its rig.
import type { BotShape, FaceState } from "./types.ts";

export type * from "./types.ts";
export { faceSizeRule, type FaceSizeName, type RigSize } from "./sizes.ts";

export const FACE_STATES: readonly FaceState[] = [
  "idle",
  "reading",
  "working",
  "connecting",
  "waiting",
  "failed",
  "finished",
  "sleeping",
];

/**
 * How far eyes and mouth of a shape stand higher in a state, in face units, still and moving. The clover's face sits right
 * above the notches beside its stem, so a look to the side takes the mouth over one. These are the least heights at which
 * each state's own looks leave it whole. In the other states none does, and a higher face would take the eyes into the
 * upper notches. test/mouth.test.ts holds them to both.
 */
export const SHAPE_RISE: Partial<Record<BotShape, Partial<Record<FaceState, number>>>> = {
  clover: { reading: 0.7, working: 0.4, failed: 0.75 },
};
