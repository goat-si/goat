export type * from "./types.ts";
export { createFaceEngine } from "./engine.ts";
export { FACE_RIG, type FaceRig, type FaceSizeName, type RigSize } from "./rig.ts";
import { sizeRule } from "./motion.ts";
import { FACE_RIG, type RigSize } from "./rig.ts";

/** What a face of this size does: its frame rate, whether it takes touch, and the largest bounds it draws in. */
export const faceSizeRule = (sizePx: number): RigSize => sizeRule(FACE_RIG, sizePx);
