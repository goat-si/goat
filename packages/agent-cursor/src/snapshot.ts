// From the wire snapshot to a planned move on one surface. The host sends the point as a fraction of
// the target (fx, fy); each surface maps it onto its own pixel size and plans the glide with the
// goat-cu motion, so every surface draws the same path for the same report.
import type { AgentCursorPoint, AgentCursorSnapshot } from "@goat2/contracts-rs";
import { planMove, type MotionParams, type Pt, type Rect, type Trajectory } from "./motion/index.ts";
import { cursorMotion, phaseLook } from "./spec.ts";

export interface TargetSize {
  readonly width: number;
  readonly height: number;
}

/** The point in this surface's pixels, or null before the surface has a size. */
export function pointToPixels(point: AgentCursorPoint, size: TargetSize): Pt | null {
  if (!(size.width > 0 && size.height > 0)) return null;
  return { x: point.fx * size.width, y: point.fy * size.height };
}

/** Same owner, same report, same motion: the seed the motion's random choices draw from. */
export const snapshotSeed = (s: AgentCursorSnapshot): string =>
  `${s.identity.environmentId}|${s.identity.runId}|${s.identity.turnId}|${s.identity.targetId}|${s.identity.generation}|${s.identity.sequence}`;

export interface SnapshotMoveOptions {
  /** Where the hotspot is drawn now, in this surface's pixels. */
  readonly from: Pt;
  readonly fromHeading?: number;
  /** The element rect in this surface's pixels, when known (sets the Fitts width). */
  readonly target?: Rect | null;
  readonly reducedMotion?: boolean;
  readonly params?: Partial<MotionParams>;
}

/**
 * The glide to the snapshot's point, or null when nothing should move (no point, no size, or a
 * phase that draws nothing, including a phase this build does not know).
 */
export function planSnapshotMove(
  snapshot: AgentCursorSnapshot,
  size: TargetSize,
  options: SnapshotMoveOptions,
): Trajectory | null {
  if (!phaseLook(snapshot.phase).visible || snapshot.point === undefined) return null;
  const to = pointToPixels(snapshot.point, size);
  if (to === null) return null;
  return planMove(
    { ...cursorMotion, ...options.params },
    {
      from: options.from,
      to,
      seed: snapshotSeed(snapshot),
      ...(options.fromHeading === undefined ? {} : { fromHeading: options.fromHeading }),
      ...(options.target === undefined ? {} : { target: options.target }),
      ...(options.reducedMotion === undefined ? {} : { reducedMotion: options.reducedMotion }),
    },
  );
}
