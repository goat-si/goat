import { MOTION_TOKENS } from "./tokens.ts";

export type MediaRevealPhase = "idle" | "loading" | "partial" | "ready" | "error";

export interface ResolvedMediaAspectRatio {
  readonly css: string;
  readonly numeric: number;
}

export interface MediaRevealPresentation {
  readonly showShimmer: boolean;
  readonly showPartialBlur: boolean;
  readonly crossfadeFinal: boolean;
  readonly transitionMs: number;
}

const DEFAULT_ASPECT: ResolvedMediaAspectRatio = {
  css: "16 / 9",
  numeric: 16 / 9,
};

const ASPECT_RATIO_PATTERN = /^\s*(\d+(?:\.\d+)?)\s*[:/]\s*(\d+(?:\.\d+)?)\s*$/;

/**
 * Parses an aspect ratio specification (`"16:9"`, `"4 / 3"`, `"1:1"`) into CSS and numeric ratios
 * so loading media containers reserve exact vertical space (zero CLS).
 */
export function resolveMediaAspectRatio(
  aspectRatio?: string | null,
): ResolvedMediaAspectRatio {
  if (!aspectRatio) return DEFAULT_ASPECT;
  const match = ASPECT_RATIO_PATTERN.exec(aspectRatio);
  if (!match) return DEFAULT_ASPECT;
  const width = Number(match[1]);
  const height = Number(match[2]);
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
    return DEFAULT_ASPECT;
  }
  const numeric = width / height;
  if (numeric < 0.1 || numeric > 10) return DEFAULT_ASPECT;
  return {
    css: `${match[1]} / ${match[2]}`,
    numeric,
  };
}

/**
 * Maps a media loading/reveal phase and reduced-motion preference to compositor-only visual flags.
 */
export function resolveMediaRevealState(
  phase: MediaRevealPhase,
  reducedMotion: boolean,
): MediaRevealPresentation {
  const transitionMs = reducedMotion ? 0 : MOTION_TOKENS.durations.mediaCrossfadeMs;
  if (phase === "loading") {
    return {
      showShimmer: !reducedMotion,
      showPartialBlur: false,
      crossfadeFinal: false,
      transitionMs,
    };
  }
  if (phase === "partial") {
    return {
      showShimmer: !reducedMotion,
      showPartialBlur: true,
      crossfadeFinal: false,
      transitionMs,
    };
  }
  if (phase === "ready") {
    return {
      showShimmer: false,
      showPartialBlur: false,
      crossfadeFinal: true,
      transitionMs,
    };
  }
  return {
    showShimmer: false,
    showPartialBlur: false,
    crossfadeFinal: false,
    transitionMs: 0,
  };
}
