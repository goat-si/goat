/**
 * Shared motion tokens for GOAT 2 across Web/Desktop CSS and Mobile Reanimated.
 * Purposeful feedback-only timing (no cinematic utility motion).
 */
export const MOTION_TOKENS = {
  durations: {
    instantMs: 0,
    resizeIntentMs: 55,
    hoverLeaveMs: 90,
    fastMs: 90,
    disclosureMs: 180,
    disclosureExitMs: 120,
    revealMs: 180,
    mediaCrossfadeMs: 240,
  },
  easingCss: {
    expoOut: "cubic-bezier(0.16, 1, 0.3, 1)",
    easeOut: "cubic-bezier(0.22, 1, 0.36, 1)",
    linear: "linear",
  },
  easingBezier: {
    expoOut: [0.16, 1, 0.3, 1] as const,
    easeOut: [0.22, 1, 0.36, 1] as const,
  },
  governance: {
    idleFreezeMs: 20_000,
    shimmerCycleMs: 4_000,
    shimmerSteps: 30,
    mobileShimmerSweepMs: 1_350,
    mobileShimmerPauseMs: 1_450,
    mobileShimmerSteps: 12,
    wordFadeWindowMs: 350,
    slowFrameBudgetMs: 16,
    slowFrameStreakLimit: 3,
  },
} as const;
