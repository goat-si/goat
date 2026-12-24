// The calls and data every client uses to draw a bot's 3D face. The Rust engine has the same names, units and order
// (docs/design/2026-12-23-bot-face-3d-prd.md section 4.2).
import type { SHAPES } from "../shapes.ts";

export type BotShape = keyof typeof SHAPES;
export type FaceRigId = "goat" | BotShape;

export type FaceState =
  | "idle"
  | "reading"
  | "working"
  | "connecting"
  | "waiting"
  | "failed"
  | "finished"
  | "sleeping";

export type FaceMove =
  | "inspect"
  | "spin"
  | "flip"
  | "headbutt"
  | "hop"
  | "nod"
  | "shake"
  | "flick"
  | "wake";

export type FaceLayerRole = "back" | "body" | "eyes" | "front" | "near";

export interface FaceLayer {
  readonly role: FaceLayerRole;
  /** 0 to 1. Only "eyes" and "near" are ever below 1. */
  readonly opacity: number;
  /** x, y, x, y, ... of every contour, one after the other, before the frame's transform. */
  readonly points: Float32Array;
  /** For each contour, the index of the point after its last one. It counts points, so half an index into points. */
  readonly ends: Uint16Array;
}

/**
 * One picture, in units of the "2 2 20 20" view box. Layers come in paint order: back, body, eyes, front, near. All
 * five are always there and an unused one has no points. Contours are closed and run clockwise on screen, so one
 * nonzero fill joins them. A picture may leave the box; faceSizeRule has the largest bounds.
 *
 * The engine reuses the objects and arrays: a frame is valid until the next frame() call, a rest picture until the
 * next rest() call. Copy it to keep it.
 */
export interface FaceFrame {
  /** SVG and canvas order: x' = a x + c y + e, y' = b x + d y + f. */
  readonly transform: readonly [number, number, number, number, number, number];
  readonly layers: readonly FaceLayer[];
  /** Height above the ground, for the shadow. 0 on the ground. */
  readonly lift: number;
}

export interface FaceEngineOptions {
  readonly rig: FaceRigId;
  /** The bot id. It decides the order and timing of moves, so two bots do not move together. */
  readonly seed: string;
  /** Rendered width in px. It picks the size rule. */
  readonly sizePx: number;
  readonly state: FaceState;
}

export interface FaceEngine {
  setState(state: FaceState): void;
  setSize(sizePx: number): void;
  play(move: FaceMove): void;
  /** Looks at a point: -1 to 1 from the face centre, y up. Hero size only. */
  lookAt(x: number, y: number, holdMs: number): void;
  setHover(on: boolean): void;
  tap(): void;
  dragStart(): void;
  dragBy(dxPx: number, dyPx: number, dtMs: number): void;
  dragEnd(): void;
  /**
   * Moves the clock. Time that falls inside a rest counts in full, time inside motion counts at most 50 ms per call.
   */
  advance(dtMs: number): void;
  frame(): FaceFrame;
  /**
   * How long the picture stays the same, in ms: 0 while the face moves. The input calls (setState, setSize, play,
   * lookAt, setHover, tap and the drag calls) reset it to 0. advance, frame and rest do not.
   */
  nextWakeMs(): number;
  /** The still picture of the current state. */
  rest(): FaceFrame;
}
