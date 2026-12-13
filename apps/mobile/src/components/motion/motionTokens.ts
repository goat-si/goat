/** Default ease-out reveal duration (ms) for GPU-composited content entrances. */
export const MOTION_DURATION_REVEAL_MS = 180;

/** Exiting skeleton fade duration (ms) during passive skeleton-to-content crossfades. */
export const MOTION_DURATION_SKELETON_EXIT_MS = 140;

/** Reduced-motion fallback duration (ms): opacity-only, <= 100ms, zero translation. */
export const MOTION_DURATION_REDUCED_MS = 90;

/** Subtle upward settle distance (px), strictly <= 8px to avoid rubbery or floating drift. */
export const MOTION_TRANSLATE_Y_PX = 6;

/** Upper bound on vertical translation distance (px) for screen content reveals. */
export const MOTION_MAX_TRANSLATE_Y_PX = 8;

/** Calm UI-thread shimmer half-cycle duration (ms) for perceived-latency skeletons. */
export const MOTION_SHIMMER_HALF_CYCLE_MS = 600;

/** Resting shimmer opacity when Reduce Motion is enabled, backgrounded, or inactive. */
export const MOTION_SHIMMER_STATIC_OPACITY = 0.62;

/** Shimmer opacity bounds during active UI-thread pulse. */
export const MOTION_SHIMMER_MIN_OPACITY = 0.42;
export const MOTION_SHIMMER_MAX_OPACITY = 0.84;

/** Stagger step (ms) between stacked sections, capped so lower sections never lag. */
export const MOTION_STAGGER_STEP_MS = 24;
export const MOTION_STAGGER_MAX_DELAY_MS = 96;

/** Cubic-bezier control points for crisp ease-out deceleration with zero overshoot. */
export const MOTION_EASE_OUT_BEZIER = [0.22, 1, 0.36, 1] as const;

/** Critically damped spring parameters for interactive UI-thread settles, zero rubbery bounce. */
export const MOTION_SPRING_CRISP = {
  damping: 28,
  stiffness: 360,
  mass: 0.75,
  overshootClamping: true,
} as const;

export interface RevealMotionConfig {
  readonly durationMs: number;
  readonly exitDurationMs: number;
  readonly initialOpacity: number;
  readonly initialTranslateY: number;
  readonly delayMs: number;
}

/**
 * Resolves bounded GPU-composited reveal parameters for both standard and reduced-motion modes.
 * Clamps translation to `<= MOTION_MAX_TRANSLATE_Y_PX` and stagger delay to `<= MOTION_STAGGER_MAX_DELAY_MS`.
 */
export function resolveRevealMotionConfig(options: {
  readonly reducedMotion: boolean;
  readonly opacityOnly?: boolean;
  readonly distance?: number;
  readonly durationMs?: number;
  readonly delayMs?: number;
}): RevealMotionConfig {
  if (options.reducedMotion) {
    return {
      durationMs: MOTION_DURATION_REDUCED_MS,
      exitDurationMs: MOTION_DURATION_REDUCED_MS,
      initialOpacity: 0,
      initialTranslateY: 0,
      delayMs: 0,
    };
  }
  const rawDistance = options.opacityOnly ? 0 : (options.distance ?? MOTION_TRANSLATE_Y_PX);
  const clampedDistance = Math.max(0, Math.min(MOTION_MAX_TRANSLATE_Y_PX, rawDistance));
  const rawDuration = options.durationMs ?? MOTION_DURATION_REVEAL_MS;
  const clampedDuration = Math.max(120, Math.min(240, rawDuration));
  const rawDelay = options.delayMs ?? 0;
  const clampedDelay = Math.max(0, Math.min(MOTION_STAGGER_MAX_DELAY_MS, rawDelay));
  return {
    durationMs: clampedDuration,
    exitDurationMs: Math.min(MOTION_DURATION_SKELETON_EXIT_MS, clampedDuration),
    initialOpacity: 0,
    initialTranslateY: clampedDistance,
    delayMs: clampedDelay,
  };
}
