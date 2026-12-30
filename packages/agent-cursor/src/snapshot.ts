// Maps wire cursor points onto each surface's own pixel size.
import type { AgentCursorPoint, AgentCursorSnapshot } from "@goat2/contracts-rs";

interface Pt {
  readonly x: number;
  readonly y: number;
}

export interface TargetSize {
  readonly width: number;
  readonly height: number;
}

/** The point in this surface's pixels, or null before the surface has a size. */
export function pointToPixels(point: AgentCursorPoint, size: TargetSize): Pt | null {
  if (!(size.width > 0 && size.height > 0)) return null;
  return { x: point.fx * size.width, y: point.fy * size.height };
}

/** Same owner and report, for stable surface-local animation state. */
export const snapshotSeed = (s: AgentCursorSnapshot): string =>
  `${s.identity.environmentId}|${s.identity.runId}|${s.identity.turnId}|${s.identity.targetId}|${s.identity.generation}|${s.identity.sequence}`;
