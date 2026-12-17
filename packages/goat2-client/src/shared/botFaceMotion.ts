// Shared bot face motion choreographies for Web, Desktop, and Mobile (compositor transforms only).
import type { GoatBotFaceState } from "./botFaceHead.ts";

/**
 * Locked unit-sphere eye projection constants (docs/MOTION.md §2.1):
 * Base eye longitude λ₀ = 26°, GOAT eye half-separation x₀ = 3.1 SVG units,
 * effective projection sphere radius R = x₀ / sin(26°) ≈ 7.0715 SVG units.
 */
export const SPHERE_EYE_BASE_LON_DEG = 26;
export const GOAT_EYE_HALF_SEP = 3.1;

export interface SphericalEyeProjection {
  readonly left: { readonly dx: number; readonly scaleX: number };
  readonly right: { readonly dx: number; readonly scaleX: number };
  readonly meanDx: number;
  readonly leftOffset: number;
  readonly rightOffset: number;
}

const DEG_TO_RAD = Math.PI / 180;
const BASE_LON_RAD = SPHERE_EYE_BASE_LON_DEG * DEG_TO_RAD;
const SIN_BASE_LON = Math.sin(BASE_LON_RAD);
const COS_BASE_LON = Math.cos(BASE_LON_RAD);

/**
 * Projects left and right eyes onto a unit-sphere exponential map for horizontal gaze turn Δψ (deg).
 * Near eye naturally grows (~1.11× crossing front pole) while far eye narrows (~0.69–0.72×),
 * converging smoothly without distortion.
 */
export function projectSphericalEyes(
  yawDeg: number,
  halfSep = GOAT_EYE_HALF_SEP,
): SphericalEyeProjection {
  const radius = halfSep / SIN_BASE_LON;
  const psi = yawDeg * DEG_TO_RAD;
  const lamL = -BASE_LON_RAD + psi;
  const lamR = BASE_LON_RAD + psi;
  const dxL = radius * (Math.sin(lamL) - -SIN_BASE_LON);
  const dxR = radius * (Math.sin(lamR) - SIN_BASE_LON);
  const scaleXL = Math.cos(lamL) / COS_BASE_LON;
  const scaleXR = Math.cos(lamR) / COS_BASE_LON;
  const meanDx = (dxL + dxR) / 2;
  return {
    left: { dx: dxL, scaleX: scaleXL },
    right: { dx: dxR, scaleX: scaleXR },
    meanDx,
    leftOffset: dxL - meanDx,
    rightOffset: dxR - meanDx,
  };
}

/**
 * One frame of a face's eye motion: when in the cycle (0..1), the eyes' sideways and optional
 * vertical shift in face units (the mark's 24-unit grid, 20 across the face), vertical scale,
 * and optional horizontal spherical gaze yaw in degrees (docs/MOTION.md §2.1).
 */
export interface FaceMotionFrame {
  readonly at: number;
  readonly x: number;
  readonly y?: number | undefined;
  readonly scaleY: number;
  readonly yawDeg?: number | undefined;
}

/**
 * One frame of a face's body motion: strictly GPU-compositor transforms (translate/rotate/scale)
 * in face units and degrees — never layout, filter, or paint properties.
 */
export interface FaceBodyMotionFrame {
  readonly at: number;
  readonly tx: number;
  readonly ty: number;
  readonly rotateDeg: number;
  readonly scaleX: number;
  readonly scaleY: number;
}

export interface FaceMotion {
  readonly cycleMs: number;
  readonly frames: ReadonlyArray<FaceMotionFrame>;
  readonly bodyFrames?: ReadonlyArray<FaceBodyMotionFrame> | undefined;
  /** Optional repeat count (defaults to Infinity; 1 for one-shot spring settle such as finished). */
  readonly iterations?: number | undefined;
}

/**
 * Authored multi-state choreographies:
 * - idle: varied single/double blinks + occasional curious spherical glance + subtle float & micro-tilt
 * - reading: spherical left-right scan (±24°, near eye ~1.11×, far eye ~0.72×) + gentle thoughtful tilt
 * - working: focused spherical gaze + blink + subtle body breath (1 -> 1.015) & micro-tilt
 * - waiting (needs_you): attentive perk-up glance + gentle curiosity tilt
 * - finished (happy/done): one-shot 280ms spring settle, then calm rest
 * - sleeping: calm slow breathing pulse
 * Each holds still for at least half of its cycle so faces feel alive without jitter.
 */
const IDLE_VARIANTS: readonly [FaceMotion, ...FaceMotion[]] = [
  {
    cycleMs: 6_800,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.08, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.1, x: 0, y: 0, scaleY: 0.12, yawDeg: 0 },
      { at: 0.125, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.36, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.4, x: 0.65, y: -0.15, scaleY: 1, yawDeg: 14 },
      { at: 0.48, x: 0.65, y: -0.15, scaleY: 1, yawDeg: 14 },
      { at: 0.52, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.74, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.76, x: 0, y: 0, scaleY: 0.12, yawDeg: 0 },
      { at: 0.785, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.805, x: 0, y: 0, scaleY: 0.14, yawDeg: 0 },
      { at: 0.83, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.35, tx: 0, ty: -0.28, rotateDeg: 0, scaleX: 1.008, scaleY: 1.012 },
      { at: 0.44, tx: 0.12, ty: -0.32, rotateDeg: 1.8, scaleX: 1.01, scaleY: 1.014 },
      { at: 0.54, tx: 0, ty: -0.08, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
  {
    cycleMs: 7_200,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.14, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.16, x: 0, y: 0, scaleY: 0.12, yawDeg: 0 },
      { at: 0.185, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.46, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.5, x: -0.7, y: -0.1, scaleY: 1, yawDeg: -15 },
      { at: 0.58, x: -0.7, y: -0.1, scaleY: 1, yawDeg: -15 },
      { at: 0.62, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.84, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.86, x: 0, y: 0, scaleY: 0.12, yawDeg: 0 },
      { at: 0.885, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.46, tx: 0, ty: -0.22, rotateDeg: 0, scaleX: 1.008, scaleY: 1.012 },
      { at: 0.54, tx: -0.12, ty: -0.32, rotateDeg: -2.0, scaleX: 1.01, scaleY: 1.014 },
      { at: 0.64, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
  {
    cycleMs: 6_400,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.18, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.2, x: 0, y: 0, scaleY: 0.12, yawDeg: 0 },
      { at: 0.22, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.245, x: 0, y: 0, scaleY: 0.14, yawDeg: 0 },
      { at: 0.27, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.58, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.62, x: 0.5, y: -0.32, scaleY: 1, yawDeg: 12 },
      { at: 0.69, x: 0.5, y: -0.32, scaleY: 1, yawDeg: 12 },
      { at: 0.73, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.58, tx: 0, ty: -0.26, rotateDeg: 0, scaleX: 1.01, scaleY: 1.012 },
      { at: 0.66, tx: 0.08, ty: -0.36, rotateDeg: 1.5, scaleX: 1.012, scaleY: 1.015 },
      { at: 0.76, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
];

const WORKING_VARIANTS: readonly [FaceMotion, ...FaceMotion[]] = [
  {
    cycleMs: 3_200,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.04, x: 0, y: 0, scaleY: 0.14, yawDeg: 0 },
      { at: 0.08, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.34, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.4, x: 0.85, y: -0.15, scaleY: 1, yawDeg: 20 },
      { at: 0.52, x: 0.85, y: -0.15, scaleY: 1, yawDeg: 20 },
      { at: 0.58, x: -0.65, y: -0.1, scaleY: 1, yawDeg: -16 },
      { at: 0.68, x: -0.65, y: -0.1, scaleY: 1, yawDeg: -16 },
      { at: 0.74, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.2, tx: 0, ty: -0.36, rotateDeg: -1.2, scaleX: 0.992, scaleY: 1.015 },
      { at: 0.42, tx: 0.14, ty: -0.32, rotateDeg: 1.8, scaleX: 0.994, scaleY: 1.015 },
      { at: 0.6, tx: -0.12, ty: -0.24, rotateDeg: -1.6, scaleX: 1, scaleY: 1.008 },
      { at: 0.76, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
  {
    cycleMs: 3_600,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.05, x: 0, y: 0, scaleY: 0.14, yawDeg: 0 },
      { at: 0.09, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.12, x: 0, y: 0, scaleY: 0.16, yawDeg: 0 },
      { at: 0.16, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.44, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.5, x: -0.85, y: -0.15, scaleY: 1, yawDeg: -22 },
      { at: 0.62, x: -0.85, y: -0.15, scaleY: 1, yawDeg: -22 },
      { at: 0.68, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.22, tx: 0, ty: -0.38, rotateDeg: 1.2, scaleX: 0.992, scaleY: 1.015 },
      { at: 0.52, tx: -0.14, ty: -0.34, rotateDeg: -1.8, scaleX: 0.994, scaleY: 1.015 },
      { at: 0.7, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
];

const FACE_MOTION: Partial<Record<GoatBotFaceState, FaceMotion>> = {
  idle: IDLE_VARIANTS[0],
  reading: {
    cycleMs: 2_800,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.1, x: -0.85, y: -0.35, scaleY: 1, yawDeg: -24 },
      { at: 0.26, x: 0.85, y: -0.32, scaleY: 1, yawDeg: 24 },
      { at: 0.34, x: 0.85, y: -0.32, scaleY: 1, yawDeg: 24 },
      { at: 0.4, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.44, x: 0, y: 0, scaleY: 0.16, yawDeg: 0 },
      { at: 0.48, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.12, tx: -0.12, ty: -0.26, rotateDeg: -2.4, scaleX: 1, scaleY: 1.01 },
      { at: 0.3, tx: 0.14, ty: -0.3, rotateDeg: 2.2, scaleX: 1, scaleY: 1.01 },
      { at: 0.44, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
  working: WORKING_VARIANTS[0],
  waiting: {
    cycleMs: 3_400,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.1, x: 0.35, y: -0.35, scaleY: 1.04, yawDeg: 10 },
      { at: 0.28, x: 0.35, y: -0.35, scaleY: 1.04, yawDeg: 10 },
      { at: 0.34, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.38, x: 0, y: 0, scaleY: 0.14, yawDeg: 0 },
      { at: 0.42, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.12, tx: 0, ty: -0.5, rotateDeg: -2.8, scaleX: 1.012, scaleY: 1.015 },
      { at: 0.28, tx: 0, ty: -0.4, rotateDeg: -2.4, scaleX: 1.01, scaleY: 1.01 },
      { at: 0.4, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
  finished: {
    // Loop-safe 2.2s cadence preserved for mobile NativeAnimated.loop consumers.
    cycleMs: 2_200,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.12, x: 0, y: -0.45, scaleY: 1.06, yawDeg: 0 },
      { at: 0.24, x: 0, y: 0, scaleY: 0.94, yawDeg: 0 },
      { at: 0.36, x: 0, y: -0.3, scaleY: 1.04, yawDeg: 0 },
      { at: 0.46, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 0.12, tx: 0, ty: -1.05, rotateDeg: -2.6, scaleX: 0.97, scaleY: 1.04 },
      { at: 0.24, tx: 0, ty: 0.15, rotateDeg: 1.4, scaleX: 1.035, scaleY: 0.965 },
      { at: 0.36, tx: 0, ty: -0.6, rotateDeg: 2.2, scaleX: 0.985, scaleY: 1.025 },
      { at: 0.48, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    ],
  },
  sleeping: {
    cycleMs: 4_800,
    frames: [
      { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 0.24, x: 0, y: 0.15, scaleY: 1, yawDeg: 0 },
      { at: 0.48, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
      { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    ],
    bodyFrames: [
      { at: 0, tx: 0, ty: 0, rotateDeg: 1.4, scaleX: 1, scaleY: 1 },
      { at: 0.24, tx: 0, ty: 0.22, rotateDeg: 2.2, scaleX: 1.015, scaleY: 0.98 },
      { at: 0.48, tx: 0, ty: -0.14, rotateDeg: 1.0, scaleX: 0.992, scaleY: 1.015 },
      { at: 1, tx: 0, ty: 0, rotateDeg: 1.4, scaleX: 1, scaleY: 1 },
    ],
  },
};

function hashSeed(seed: string): number {
  let h = 2166136261;
  for (let i = 0; i < seed.length; i++) h = Math.imul(h ^ seed.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** Deterministic negative phase offset in ms so multiple faces never blink or bounce in lockstep. */
export function botFacePhaseDelayMs(seed: string | null | undefined, cycleMs: number): number {
  if (!seed || cycleMs <= 0) return 0;
  return hashSeed(seed) % cycleMs;
}

/** Active work/attention states beat ambient idle/sleeping when competing for the screen's motion slot. */
export function faceMotionStatePriority(state: GoatBotFaceState): number {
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
    case "connecting":
    case "failed":
      return 0;
  }
}

/** Web one-shot 280ms spring settle (0..0.45 of 620ms = 279ms), then holds settled through 1.0. */
const FINISHED_ONE_SHOT: FaceMotion = {
  cycleMs: 620,
  iterations: 1,
  frames: [
    { at: 0, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    { at: 0.18, x: 0, y: -0.45, scaleY: 1.06, yawDeg: 0 },
    { at: 0.34, x: 0, y: 0.08, scaleY: 0.96, yawDeg: 0 },
    { at: 0.45, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
    { at: 1, x: 0, y: 0, scaleY: 1, yawDeg: 0 },
  ],
  bodyFrames: [
    { at: 0, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    { at: 0.18, tx: 0, ty: -0.85, rotateDeg: -2.2, scaleX: 0.98, scaleY: 1.03 },
    { at: 0.34, tx: 0, ty: 0.12, rotateDeg: 1.0, scaleX: 1.02, scaleY: 0.985 },
    { at: 0.45, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
    { at: 1, tx: 0, ty: 0, rotateDeg: 0, scaleX: 1, scaleY: 1 },
  ],
};

interface GoatBotFaceMotionOptions {
  /** Opt in to one-shot settle choreographies (Web WAAPI `iterations: 1` on `finished`). */
  readonly oneShot?: boolean | undefined;
}

/** The eye & body motion for a state (optionally varied deterministically by seed); null for still ones. */
export function goatBotFaceMotion(
  state: GoatBotFaceState,
  seed?: string | null,
  options?: GoatBotFaceMotionOptions,
): FaceMotion | null {
  if (state === "finished" && options?.oneShot === true) {
    return FINISHED_ONE_SHOT;
  }
  if (state === "idle" && seed) {
    return IDLE_VARIANTS[hashSeed(seed) % IDLE_VARIANTS.length] ?? IDLE_VARIANTS[0] ?? null;
  }
  if (state === "working" && seed) {
    return WORKING_VARIANTS[hashSeed(seed) % WORKING_VARIANTS.length] ?? WORKING_VARIANTS[0] ?? null;
  }
  return FACE_MOTION[state] ?? null;
}

/** A face may move only in a moving state while someone can see it and has not asked for less motion. */
export function faceMotionEligible(input: {
  readonly state: GoatBotFaceState;
  readonly visible: boolean;
  readonly active: boolean;
  readonly reducedMotion: boolean;
}): boolean {
  return (
    goatBotFaceMotion(input.state) !== null && input.visible && input.active && !input.reducedMotion
  );
}

/** Where a face sits; a higher rank takes the one motion a screen allows. */
export const FACE_MOTION_RANK = { rail: 0, list: 1, header: 2 } as const;

/**
 * At most one face moves on a screen. The highest rank wins, then the most recently started
 * work (a face without a start time ranks below any timed one), then the newest claim.
 * Pattern of apps/mobile/src/features/threads/work-shimmer-arbiter.ts.
 */
export interface FaceMotionArbiter {
  readonly claim: (label: number, rank: number, since: number | null) => void;
  readonly release: (label: number) => void;
  readonly owner: () => number | null;
  readonly subscribe: (listener: () => void) => () => void;
}

export function createFaceMotionArbiter(): FaceMotionArbiter {
  const claims = new Map<
    number,
    { readonly rank: number; readonly since: number; readonly seq: number }
  >();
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
    if (next === owner) return;
    owner = next;
    for (const listener of listeners) listener();
  };
  return {
    claim: (label, rank, since) => {
      seq += 1;
      claims.set(label, { rank, since: since ?? Number.NEGATIVE_INFINITY, seq });
      settle();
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
