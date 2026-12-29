// @goat2/motion: GOAT 2's motion core, pure TypeScript with no DOM, layout or platform imports (frontend lattice L2-leaf).
export { MOTION_TOKENS } from "./tokens.ts";
export {
  createIdleMotionGovernor,
  type IdleMotionGovernor,
  type IdleMotionGovernorOptions,
  type IdleMotionSnapshot,
  type IdleMotionState,
  type MotionTimerScheduler,
} from "./idleGovernor.ts";
export {
  createMotionClock,
  type MotionClock,
  type MotionClockOptions,
  type MotionFrameScheduler,
} from "./motionClock.ts";
export { createWorkShimmerArbiter, type WorkShimmerArbiter } from "./shimmerArbiter.ts";
export {
  clusterStartAtOrBefore,
  defaultGraphemeSegmenter,
  graphemeClusters,
  type GraphemeSegment,
  type GraphemeSegmenter,
  type GraphemeSegments,
} from "./graphemes.ts";
export {
  createStreamingTextReveal,
  isSpacelessScriptCodePoint,
  splitRevealSegments,
  type StreamingTextReveal,
  type StreamingTextRevealOptions,
  type StreamingTextRevealSnapshot,
  type TextRevealRange,
  type TextRevealSegment,
} from "./textReveal.ts";
export {
  resolveMediaAspectRatio,
  resolveMediaRevealState,
  type MediaRevealPhase,
  type MediaRevealPresentation,
  type ResolvedMediaAspectRatio,
} from "./mediaReveal.ts";
