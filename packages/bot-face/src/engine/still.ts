// What a page of still faces needs: names, types and size rules, without the engine and its rig.
import type { FaceState } from "./types.ts";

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
