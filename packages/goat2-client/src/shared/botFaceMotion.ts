// Which bot face may move on a screen, and which one goes first. The moves themselves are in packages/bot-face.
import type { GoatBotFaceState } from "./botFaceHead.ts";

/**
 * Active work and attention beat ambient idle and sleeping when faces compete for the screen's motion slot. A run that
 * has just failed counts as attention until its one head shake is over, then it gives way to everything else.
 */
export function faceMotionStatePriority(state: GoatBotFaceState, justFailed = false): number {
  switch (state) {
    case "reading":
    case "working":
      return 3;
    case "waiting":
    case "finished":
      return 2;
    case "idle":
    case "sleeping":
      return 1;
    case "failed":
      return justFailed ? 2 : 0;
    case "connecting":
      return 0;
  }
}

/**
 * A face may move while someone can see it and has not asked for less motion. Connecting is one still picture, so it
 * never asks for the slot.
 */
export function faceMotionEligible(input: {
  readonly state: GoatBotFaceState;
  readonly visible: boolean;
  readonly active: boolean;
  readonly reducedMotion: boolean;
}): boolean {
  return input.state !== "connecting" && input.visible && input.active && !input.reducedMotion;
}

/**
 * Where a face sits; a higher rank takes the one motion a screen allows. The guide of the welcome
 * flow and the preview a person picks a face with go before every other face, whatever their states are.
 */
export const FACE_MOTION_RANK = { rail: 0, list: 1, header: 2, guide: 40 } as const;

/**
 * At most one face moves on a screen. The highest rank wins, then the most recently started
 * work (a face without a start time ranks below any timed one), then the newest claim.
 * A face the person touches goes before all of them until its touch is released.
 */
export interface FaceMotionArbiter {
  readonly claim: (label: number, rank: number, since: number | null) => void;
  /** Gives the slot to the face under the person's hand, the last one touched first. */
  readonly touch: (label: number) => void;
  readonly releaseTouch: (label: number) => void;
  readonly release: (label: number) => void;
  readonly owner: () => number | null;
  readonly subscribe: (listener: () => void) => () => void;
}

export function createFaceMotionArbiter(): FaceMotionArbiter {
  const claims = new Map<
    number,
    { readonly rank: number; readonly since: number; readonly seq: number }
  >();
  /** Touched faces, the last one touched at the end. */
  const touched = new Set<number>();
  const listeners = new Set<() => void>();
  let seq = 0;
  let owner: number | null = null;
  const beats = (
    a: { readonly rank: number; readonly since: number; readonly seq: number },
    b: { readonly rank: number; readonly since: number; readonly seq: number },
  ) =>
    a.rank !== b.rank ? a.rank > b.rank : a.since !== b.since ? a.since > b.since : a.seq > b.seq;
  const settle = () => {
    let next: number | null = null;
    let best: { readonly rank: number; readonly since: number; readonly seq: number } | null = null;
    for (const [label, entry] of claims) {
      if (best === null || beats(entry, best)) {
        next = label;
        best = entry;
      }
    }
    for (const label of touched) next = label;
    if (next === owner) return;
    owner = next;
    for (const listener of listeners) listener();
  };
  return {
    claim: (label, rank, since) => {
      const start = since ?? Number.NEGATIVE_INFINITY;
      const before = claims.get(label);
      // The same claim again is not a newer one.
      if (before !== undefined && before.rank === rank && before.since === start) return;
      seq += 1;
      claims.set(label, { rank, since: start, seq });
      settle();
    },
    touch: (label) => {
      touched.delete(label);
      touched.add(label);
      settle();
    },
    releaseTouch: (label) => {
      if (touched.delete(label)) settle();
    },
    release: (label) => {
      if (claims.delete(label)) settle();
    },
    owner: () => owner,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}
