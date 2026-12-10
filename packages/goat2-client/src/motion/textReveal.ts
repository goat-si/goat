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

// Spaceless scripts (CJK Unified Ideographs, Hiragana, Katakana, Hangul, CJK Compatibility).
function isSpacelessScriptCodePoint(codePoint: number): boolean {
  return (
    (codePoint >= 0x2e80 && codePoint <= 0xd7ff) ||
    (codePoint >= 0xf900 && codePoint <= 0xffef)
  );
}

/**
 * Splits `text` into a plain settled prefix (`[0, fadeFrom)`) plus word / CJK token spans
 * starting at `fadeFrom`. Surrogate pairs (e.g. emoji) remain intact and offsets are UTF-16
 * indices so React keys stay stable across streaming appends.
 */
export function splitRevealSegments(
  text: string,
  fadeFrom: number,
  holdRange: TextRevealRange | null,
): ReadonlyArray<TextRevealSegment> {
  if (text.length === 0) return [];
  let effectiveStart = Math.max(0, Math.min(text.length, fadeFrom));
  if (holdRange !== null && holdRange.start < effectiveStart && holdRange.end > holdRange.start) {
    effectiveStart = Math.max(0, holdRange.start);
  }
  if (effectiveStart >= text.length) {
    return [{ kind: "plain", offset: 0, text }];
  }

  const segments: TextRevealSegment[] = [];
  if (effectiveStart > 0) {
    segments.push({ kind: "plain", offset: 0, text: text.slice(0, effectiveStart) });
  }

  let cursor = effectiveStart;
  while (cursor < text.length) {
    const codePoint = text.codePointAt(cursor);
    if (codePoint === undefined) break;
    const charLen = codePoint > 0xffff ? 2 : 1;

    if (isSpacelessScriptCodePoint(codePoint)) {
      segments.push({
        kind: "word",
        offset: cursor,
        text: text.slice(cursor, cursor + charLen),
      });
      cursor += charLen;
      continue;
    }

    const start = cursor;
    // Consume leading whitespace with the following token, or a non-whitespace word + trailing whitespace.
    let sawNonSpace = false;
    while (cursor < text.length) {
      const cp = text.codePointAt(cursor);
      if (cp === undefined) break;
      const step = cp > 0xffff ? 2 : 1;
      if (isSpacelessScriptCodePoint(cp)) break;
      const ch = text.slice(cursor, cursor + step);
      const isSpace = /\s/.test(ch);
      if (isSpace) {
        cursor += step;
        if (sawNonSpace) break;
      } else {
        sawNonSpace = true;
        cursor += step;
      }
    }
    if (cursor > start) {
      segments.push({ kind: "word", offset: start, text: text.slice(start, cursor) });
    }
  }

  return segments;
}

interface ArrivalMark {
  readonly offset: number;
  readonly atMs: number;
}

/**
 * Tracks arrival timestamps of appended text offsets so settled text collapses back to plain text
 * after `wordFadeWindowMs`, active user selections stay pinned via `holdRange`, and repeated slow
 * frames automatically degrade to whole-text rendering (`drawsWhole: true`).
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
        arrivals.push({ offset: lastText.length, atMs: nowMs });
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
      const fadeFrom =
        holdRange !== null && holdRange.start < rawFadeFrom && holdRange.end > holdRange.start
          ? Math.max(0, holdRange.start)
          : rawFadeFrom;

      if (firstFreshIndex > 0 && holdRange === null) {
        arrivals = arrivals.slice(firstFreshIndex);
      }

      return {
        fadeFrom,
        drawsWhole: fadeFrom >= text.length,
        segments: splitRevealSegments(text, fadeFrom, holdRange),
      };
    },
  };
}
