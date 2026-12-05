// GOAT 1's cursor motion (apps/web/src/components/preview/cursorMotion.ts:1-66 @ 916b5ccc1b2, the same curve and
// limits the macOS helper animates with in Overlay.swift:273-306), with its constants read from cursorSpec.json.
import { cursorSpec } from "./spec.ts";

export interface CursorPoint {
  readonly x: number;
  readonly y: number;
}

export interface CursorSample extends CursorPoint {
  readonly vx: number;
  readonly vy: number;
}

const m = cursorSpec.motion;
const clamp = (value: number, low: number, high: number) => Math.max(low, Math.min(high, value));

/** Fitts-style glide time: 150 + 75 log2(1 + d / 16) ms within 150..450 ms; 0 under the 4 px floor. */
export function cursorTravelMs(from: CursorPoint, to: CursorPoint, targetWidth = m.glideTargetWidthPx): number {
  const distance = Math.hypot(to.x - from.x, to.y - from.y);
  if (distance < m.minGlidePx) return 0;
  return clamp(
    m.glideBaseMs + m.glidePerBitMs * Math.log2(1 + distance / Math.max(1, targetWidth)),
    m.glideMinMs,
    m.glideMaxMs,
  );
}

/** Where a minimum-jerk glide (10t^3 - 15t^4 + 6t^5) is after elapsedMs, with its velocity per ms. */
export function minimumJerkSample(
  from: CursorPoint,
  to: CursorPoint,
  elapsedMs: number,
  durationMs: number,
): CursorSample {
  const t = durationMs <= 0 ? 1 : clamp(elapsedMs / durationMs, 0, 1);
  const progress = 10 * t ** 3 - 15 * t ** 4 + 6 * t ** 5;
  const derivative = durationMs <= 0 ? 0 : (30 * t ** 2 - 60 * t ** 3 + 30 * t ** 4) / durationMs;
  return {
    x: from.x + (to.x - from.x) * progress,
    y: from.y + (to.y - from.y) * progress,
    vx: (to.x - from.x) * derivative,
    vy: (to.y - from.y) * derivative,
  };
}

/**
 * A damped retarget starts at the presentation position and velocity, then snaps at 600 ms
 * (omega 18: the helper's CASpringAnimation stiffness 324, damping 36, mass 1).
 */
export function springRetargetSample(from: CursorSample, to: CursorPoint, elapsedMs: number): CursorSample {
  if (elapsedMs >= m.retargetMs) return { ...to, vx: 0, vy: 0 };
  const t = Math.max(0, elapsedMs) / 1000;
  const omega = m.retargetOmega;
  const axis = (position: number, velocity: number, target: number) => {
    const delta = position - target;
    const velocityPerSecond = velocity * 1000;
    const coefficient = velocityPerSecond + omega * delta;
    const decay = Math.exp(-omega * t);
    const raw = target + (delta + coefficient * t) * decay;
    const value = clamp(raw, Math.min(position, target), Math.max(position, target));
    return {
      value,
      velocity: value === raw ? ((velocityPerSecond - omega * coefficient * t) * decay) / 1000 : 0,
    };
  };
  const x = axis(from.x, from.vx, to.x);
  const y = axis(from.y, from.vy, to.y);
  return { x: x.value, y: y.value, vx: x.velocity, vy: y.velocity };
}
