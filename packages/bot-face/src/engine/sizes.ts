// Parity-Pair: crates/goat2-bot-face/src/size.rs
// What a face does at each size. Kept apart from the rig, so a page of still faces can ask for its rule without loading
// the engine. The generator copies FACE_SIZES into the rig, where the Rust engine reads it.
import { finite, item } from "./math.ts";
import type { FaceMove } from "./types.ts";

/** The public moves plus the variants the engine puts in their place. */
export type RigMove = FaceMove | "bump" | "shiver" | "wakeShiver" | "wakeLids";

export type FaceSizeName = "still" | "small" | "medium" | "hero";

export interface RigSize {
  readonly name: FaceSizeName;
  /** The rule holds from this many px (whole px, rounded down) to the next rule. */
  readonly minPx: number;
  readonly fps: 0 | 30 | 60;
  readonly touch: boolean;
  /** Share of the head turn that is drawn. Full turns are not scaled. */
  readonly turn: number;
  /** Share of the jump height that is drawn. */
  readonly jump: number;
  readonly breathMouth: boolean;
  /** Applied before memberMoves. */
  readonly replace: Partial<Record<RigMove, RigMove>>;
  /** Left, top, right, bottom of every picture this rule can make, shadow not included. */
  readonly bounds: readonly [number, number, number, number];
}

/** Sorted by minPx. */
export const FACE_SIZES: readonly RigSize[] = [
  { name: "still", minPx: 0, fps: 0, touch: false, turn: 0, jump: 0, breathMouth: false, replace: {}, bounds: [2, 2, 22, 22] },
  {
    name: "small",
    minPx: 21,
    fps: 30,
    touch: false,
    turn: 0.6,
    jump: 0.5,
    breathMouth: false,
    replace: { spin: "nod", flip: "nod", wake: "wakeLids" },
    bounds: [0, 0.5, 24, 23.5],
  },
  { name: "medium", minPx: 28, fps: 30, touch: false, turn: 1, jump: 0.5, breathMouth: false, replace: {}, bounds: [0, 0.5, 24, 23.5] },
  { name: "hero", minPx: 56, fps: 60, touch: true, turn: 1, jump: 1, breathMouth: true, replace: {}, bounds: [0, -1, 24, 23.5] },
];

export function sizeRule(sizes: readonly RigSize[], sizePx: number): RigSize {
  const px = Math.floor(finite(sizePx));
  let rule = item(sizes, 0);
  for (const size of sizes) if (px >= size.minPx) rule = size;
  return rule;
}

/** What a face of this size does: its frame rate, whether it takes touch, and the largest bounds it draws in. */
export const faceSizeRule = (sizePx: number): RigSize => sizeRule(FACE_SIZES, sizePx);
