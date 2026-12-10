export { MOTION_TOKENS } from "./tokens.ts";
export {
  createIdleMotionGovernor,
  type IdleMotionGovernor,
  type IdleMotionGovernorOptions,
  type IdleMotionSnapshot,
  type IdleMotionState,
  type MotionTimerScheduler,
} from "./idleGovernor.ts";
export { createWorkShimmerArbiter, type WorkShimmerArbiter } from "./shimmerArbiter.ts";
export {
  createStreamingTextReveal,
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
