import { clusterStartAtOrBefore, defaultGraphemeSegmenter, graphemeClusters, type GraphemeSegmenter } from "./graphemes.ts";
import { MOTION_TOKENS } from "./tokens.ts";

export interface TextRevealRange {
  readonly start: number;
  readonly end: number;
}

export interface TextRevealSegment {
  readonly kind: "plain" | "word";
  readonly offset: number;
  readonly text: string;
}

export interface StreamingTextRevealSnapshot {
  readonly fadeFrom: number;
  readonly drawsWhole: boolean;
  readonly segments: ReadonlyArray<TextRevealSegment>;
}

export interface StreamingTextRevealOptions {
  readonly wordFadeWindowMs?: number;
  readonly slowFrameBudgetMs?: number;
  readonly slowFrameStreakLimit?: number;
  /** Grapheme boundaries (default: Intl.Segmenter; null uses the built-in rules). */
  readonly segmenter?: GraphemeSegmenter | null;
}

export interface StreamingTextReveal {
  readonly push: (text: string, nowMs: number) => void;
  readonly setHoldRange: (range: TextRevealRange | null) => void;
  readonly recordStepDuration: (durationMs: number) => void;
  readonly isDegraded: () => boolean;
  readonly reset: () => void;
  readonly snapshot: (
    text: string,
    nowMs: number,
    reducedMotion: boolean,
  ) => StreamingTextRevealSnapshot;
}

/**
 * Scripts written without spaces between words (CJK ideographs, kana, Hangul syllables and jamo, CJK compatibility,
 * vertical, small and fullwidth forms, supplementary ideographs): each grapheme cluster fades on its own.
 */
export function isSpacelessScriptCodePoint(codePoint: number): boolean {
  return (
    (codePoint >= 0x1100 && codePoint <= 0x11ff) ||
    (codePoint >= 0x2e80 && codePoint <= 0xd7ff) ||
    (codePoint >= 0xf900 && codePoint <= 0xfaff) ||
    (codePoint >= 0xfe10 && codePoint <= 0xfe1f) ||
    (codePoint >= 0xfe30 && codePoint <= 0xfe6f) ||
    (codePoint >= 0xff00 && codePoint <= 0xffef) ||
    (codePoint >= 0x20000 && codePoint <= 0x3ffff)
  );
}

const WHITESPACE = /^\s/;

/**
 * Splits "text" into a plain settled prefix ([0, fadeFrom)) plus word / CJK token spans starting at fadeFrom. Every
 * boundary is a grapheme cluster boundary: fadeFrom and the hold range start snap back to the start of the cluster
 * that holds them, a spaceless-script cluster is one token, and other clusters join whitespace-delimited words
 * (leading whitespace and one trailing whitespace cluster travel with the word). Offsets are UTF-16 indices, so
 * React keys stay stable across streaming appends.
 */
export function splitRevealSegments(
  text: string,
  fadeFrom: number,
  holdRange: TextRevealRange | null,
  segmenter: GraphemeSegmenter | null = defaultGraphemeSegmenter(),
): ReadonlyArray<TextRevealSegment> {
  if (text.length === 0) return [];
  let effectiveStart = Math.max(0, Math.min(text.length, fadeFrom));
  if (holdRange !== null && holdRange.start < effectiveStart && holdRange.end > holdRange.start) {
    effectiveStart = Math.max(0, holdRange.start);
  }
  effectiveStart = clusterStartAtOrBefore(text, effectiveStart, segmenter);
  if (effectiveStart >= text.length) {
    return [{ kind: "plain", offset: 0, text }];
  }

  const segments: TextRevealSegment[] = [];
  if (effectiveStart > 0) {
    segments.push({ kind: "plain", offset: 0, text: text.slice(0, effectiveStart) });
  }

  const clusters = graphemeClusters(text, effectiveStart, segmenter);
  let index = 0;
  while (index < clusters.length) {
    const cluster = clusters[index];
    if (cluster === undefined) break;
    if (isSpacelessScriptCodePoint(text.codePointAt(cluster.start) ?? 0)) {
      segments.push({ kind: "word", offset: cluster.start, text: text.slice(cluster.start, cluster.end) });
      index += 1;
      continue;
    }
    // Leading whitespace joins the following token; a word keeps one trailing whitespace cluster.
    const start = cluster.start;
    let end = start;
    let sawNonSpace = false;
    while (index < clusters.length) {
      const next = clusters[index];
      if (next === undefined || isSpacelessScriptCodePoint(text.codePointAt(next.start) ?? 0)) break;
      const isSpace = WHITESPACE.test(text.slice(next.start, next.end));
      end = next.end;
      index += 1;
      if (isSpace) {
        if (sawNonSpace) break;
      } else {
        sawNonSpace = true;
      }
    }
    if (end > start) segments.push({ kind: "word", offset: start, text: text.slice(start, end) });
  }

  return segments;
}

interface ArrivalMark {
  readonly offset: number;
  readonly atMs: number;
}

/**
 * Tracks arrival timestamps of appended text offsets so settled text collapses back to plain text after
 * wordFadeWindowMs, active user selections stay pinned via holdRange, and repeated slow frames degrade to whole-text
 * rendering (drawsWhole: true). An append that continues the last cluster (a combining mark, a ZWJ emoji part, a
 * jamo) moves its arrival back to that cluster's start, so the cluster fades as one.
 */
export function createStreamingTextReveal(
  options: StreamingTextRevealOptions = {},
): StreamingTextReveal {
  const wordFadeWindowMs = Math.max(
    0,
    options.wordFadeWindowMs ?? MOTION_TOKENS.governance.wordFadeWindowMs,
  );
  const slowFrameBudgetMs = Math.max(
    1,
    options.slowFrameBudgetMs ?? MOTION_TOKENS.governance.slowFrameBudgetMs,
  );
  const slowFrameStreakLimit = Math.max(
    1,
    options.slowFrameStreakLimit ?? MOTION_TOKENS.governance.slowFrameStreakLimit,
  );
  const segmenter = options.segmenter === undefined ? defaultGraphemeSegmenter() : options.segmenter;

  let lastText = "";
  let arrivals: ArrivalMark[] = [];
  let holdRange: TextRevealRange | null = null;
  let slowStreak = 0;
  let degraded = false;

  const reset = () => {
    lastText = "";
    arrivals = [];
    holdRange = null;
    slowStreak = 0;
    degraded = false;
  };

  return {
    push: (text, nowMs) => {
      if (text === lastText) return;
      if (!text.startsWith(lastText)) {
        arrivals = text.length > 0 ? [{ offset: 0, atMs: nowMs }] : [];
        lastText = text;
        return;
      }
      if (text.length > lastText.length) {
        arrivals.push({ offset: clusterStartAtOrBefore(text, lastText.length, segmenter), atMs: nowMs });
        lastText = text;
      }
    },
    setHoldRange: (range) => {
      holdRange = range;
    },
    recordStepDuration: (durationMs) => {
      if (durationMs > slowFrameBudgetMs) {
        slowStreak += 1;
        if (slowStreak >= slowFrameStreakLimit) degraded = true;
      } else {
        slowStreak = 0;
      }
    },
    isDegraded: () => degraded,
    reset,
    snapshot: (text, nowMs, reducedMotion) => {
      if (reducedMotion || degraded || text.length === 0) {
        return {
          fadeFrom: text.length,
          drawsWhole: true,
          segments: text.length === 0 ? [] : [{ kind: "plain", offset: 0, text }],
        };
      }

      const cutoff = nowMs - wordFadeWindowMs;
      let firstFreshIndex = arrivals.length;
      for (let i = 0; i < arrivals.length; i += 1) {
        const mark = arrivals[i];
        if (mark && mark.atMs > cutoff) {
          firstFreshIndex = i;
          break;
        }
      }

      const rawFadeFrom =
        firstFreshIndex < arrivals.length ? (arrivals[firstFreshIndex]?.offset ?? text.length) : text.length;
      const heldFadeFrom =
        holdRange !== null && holdRange.start < rawFadeFrom && holdRange.end > holdRange.start
          ? Math.max(0, holdRange.start)
          : rawFadeFrom;
      const fadeFrom = clusterStartAtOrBefore(text, heldFadeFrom, segmenter);

      if (firstFreshIndex > 0 && holdRange === null) {
        arrivals = arrivals.slice(firstFreshIndex);
      }

      return {
        fadeFrom,
        drawsWhole: fadeFrom >= text.length,
        segments: splitRevealSegments(text, fadeFrom, holdRange, segmenter),
      };
    },
  };
}
