import { ReduceMotion } from "react-native-reanimated";

/**
 * Shared Image Studio UI-thread motion constants aligned with GOAT 2 motion tokens.
 * Feedback-only timing; every helper respects system ReduceMotion / useReducedMotion().
 */
export const MEDIA_STUDIO_MOTION = {
  fastMs: 90,
  disclosureMs: 180,
  disclosureExitMs: 120,
  crossfadeMs: 240,
  shimmerHalfCycleMs: 720,
  shimmerMinOpacity: 0.34,
  shimmerMaxOpacity: 0.72,
  tilePressScale: 0.975,
  buttonPressScale: 0.94,
  viewerEnterScale: 0.95,
  dismissThresholdY: 110,
  dismissVelocityY: 900,
  dismissBackdropRangeY: 260,
  dismissMaxScaleDrop: 0.14,
} as const;

export const MEDIA_VIEWER_SPRING = {
  damping: 24,
  stiffness: 280,
  mass: 0.9,
  reduceMotion: ReduceMotion.System,
} as const;

export const MEDIA_PRESS_SPRING = {
  damping: 22,
  stiffness: 360,
  mass: 0.7,
  reduceMotion: ReduceMotion.System,
} as const;

export function mediaTimingConfig(duration: number) {
  return {
    duration,
    reduceMotion: ReduceMotion.System,
  } as const;
}
