// Frame-rate independent motion for the Live presence orb: a damped spring for the orb's pose and the pose each state
// pulls it to. Pure functions; the orb holds the state, so a dropped frame or a 144 Hz display moves the orb the same
// way a 60 Hz one does. The meter's level follower, noise floor and bands live in orbLevels.ts.
import type { BandEnergy } from "./orbLevels.ts";

export interface SpringState {
  readonly value: number;
  readonly velocity: number;
}

export interface SpringConfig {
  /** Pull towards the target per unit of distance (1/s^2). */
  readonly stiffness: number;
  /** Velocity loss (1/s). 2 * sqrt(stiffness) is critically damped. */
  readonly damping: number;
}

/** Follows syllables: settles in about 240 ms with no visible overshoot (damping ratio about 0.88). */
export const ORB_SPRING_SPEECH: SpringConfig = { stiffness: 220, damping: 26 };
/** The pose between states: slower and fully damped, so a state change glides instead of snapping. */
export const ORB_SPRING_REST: SpringConfig = { stiffness: 140, damping: 24 };

const MAX_STEP_MS = 64;
const SUBSTEP_MS = 8;

/**
 * Advances a spring by dtMs towards target with semi-implicit Euler in fixed substeps. A long gap (a background tab,
 * a stalled frame) is clamped, so the orb never jumps when frames resume.
 */
export function stepSpring(state: SpringState, target: number, dtMs: number, config: SpringConfig): SpringState {
  let remaining = Math.max(0, Math.min(MAX_STEP_MS, Number.isFinite(dtMs) ? dtMs : 0));
  let { value, velocity } = state;
  while (remaining > 0) {
    const step = Math.min(SUBSTEP_MS, remaining) / 1_000;
    velocity += (config.stiffness * (target - value) - config.damping * velocity) * step;
    value += velocity * step;
    remaining -= SUBSTEP_MS;
  }
  return { value, velocity };
}

/** Close enough to the target and slow enough that another frame would not move a pixel. */
export function springSettled(state: SpringState, target: number, epsilon = 0.002): boolean {
  return Math.abs(state.value - target) < epsilon && Math.abs(state.velocity) < epsilon * 10;
}

/** The orb's pose: disc radius and inner form as fractions of the resting radius, halo 0..1 (the person's voice). */
export interface OrbPose {
  readonly scale: number;
  readonly halo: number;
  readonly inner: number;
}

export interface OrbPoseInput {
  readonly inputLevel: number;
  readonly outputLevel: number;
  readonly inputBands: BandEnergy;
  readonly outputBands: BandEnergy;
}

const clamp01 = (v: number) => (Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : 0);

/**
 * Where each state pulls the orb. The person speaking opens a halo around a nearly still disc (the orb listens);
 * GOAT speaking moves the disc itself (the orb talks); a barge-in contracts it; waiting states sit slightly smaller
 * under their ring; everything else rests. Never color: shape and motion only.
 */
export function orbPoseTarget(state: string, levels: OrbPoseInput, reducedMotion = false): OrbPose {
  switch (state) {
    case "user_speaking": {
      const level = reducedMotion ? 0.5 : clamp01(levels.inputLevel);
      return { scale: 0.95 + 0.05 * level, halo: Math.max(0.35, level), inner: 0.3 + 0.22 * (reducedMotion ? 0.5 : clamp01(levels.inputBands.high)) };
    }
    case "assistant_speaking": {
      const level = reducedMotion ? 0.5 : clamp01(levels.outputLevel);
      return { scale: 0.92 + 0.16 * level, halo: 0, inner: 0.3 + 0.2 * (reducedMotion ? 0.5 : clamp01(levels.outputBands.low)) };
    }
    case "interrupted":
      return { scale: 0.86, halo: 0, inner: 0.26 };
    case "connecting":
    case "thinking":
    case "working":
    case "reconnecting":
    case "switching":
      return { scale: 0.9, halo: 0, inner: 0.3 };
    default:
      return { scale: 0.92, halo: 0, inner: 0.3 };
  }
}

/**
 * Four harmonic vertical scale factors (0.24..1.0) for the inner acoustic bars during assistant_speaking,
 * driven by the damped orb pose and an optional smooth phase (0 under reduced motion).
 */
export function orbHarmonicBars(pose: OrbPose, phase = 0, reducedMotion = false): readonly [number, number, number, number] {
  const energy = clamp01((pose.inner - 0.25) / 0.35 + (pose.scale - 0.92) / 0.22);
  const base = 0.28 + 0.56 * energy;
  if (reducedMotion) {
    return [
      Number((base * 0.68).toFixed(3)),
      Number(Math.min(1, base * 1.02).toFixed(3)),
      Number(Math.min(1, base * 0.92).toFixed(3)),
      Number((base * 0.64).toFixed(3)),
    ];
  }
  const mod = 0.22 * (0.35 + 0.65 * energy);
  const clampBar = (v: number) => Number(Math.max(0.22, Math.min(1, v)).toFixed(3));
  return [
    clampBar(base * 0.66 + Math.sin(phase * 1.15) * mod),
    clampBar(base * 0.98 + Math.sin(phase * 1.45 + 1.1) * mod),
    clampBar(base * 0.94 + Math.sin(phase * 1.3 + 2.3) * mod),
    clampBar(base * 0.64 + Math.sin(phase * 1.1 + 3.4) * mod),
  ];
}
