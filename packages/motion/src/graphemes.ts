/**
 * Grapheme cluster boundaries for the streaming text reveal. A fade span must never start or end inside a cluster:
 * a combining mark, variation selector, emoji modifier, ZWJ sequence or conjoining Hangul jamo drawn in another
 * element than its base character renders as a separate glyph (a dotted circle, a split syllable, two emoji).
 *
 * Offsets are UTF-16 code unit offsets, as everywhere in the reveal.
 */

/** One grapheme cluster as Intl.Segmenter reports it. */
export interface GraphemeSegment {
  readonly index: number;
  readonly segment: string;
}

/** The part of Intl.Segments the reveal uses. */
export interface GraphemeSegments extends Iterable<GraphemeSegment> {
  readonly containing: (codeUnitIndex?: number) => GraphemeSegment | undefined;
}

/** The part of Intl.Segmenter (granularity "grapheme") the reveal uses; null selects the built-in fallback rules. */
export interface GraphemeSegmenter {
  readonly segment: (input: string) => GraphemeSegments;
}

let defaultSegmenter: GraphemeSegmenter | null | undefined;

/** Intl.Segmenter with grapheme granularity where the runtime has it (every current browser and Node), else null. */
export function defaultGraphemeSegmenter(): GraphemeSegmenter | null {
  if (defaultSegmenter === undefined) {
    const Segmenter = (globalThis.Intl as { readonly Segmenter?: typeof Intl.Segmenter } | undefined)?.Segmenter;
    defaultSegmenter = typeof Segmenter === "function" ? new Segmenter(undefined, { granularity: "grapheme" }) : null;
  }
  return defaultSegmenter;
}

const ZWJ = 0x200d;
// Combining marks (Mn, Mc, Me), ZWNJ, variation selectors, emoji modifiers and tag characters extend the cluster before them.
const EXTEND = /^[\p{M}\u200C\uFE00-\uFE0F\u{1F3FB}-\u{1F3FF}\u{E0020}-\u{E007F}\u{E0100}-\u{E01EF}]$/u;

type HangulType = "L" | "V" | "T" | "LV" | "LVT";

function hangulType(codePoint: number): HangulType | null {
  if ((codePoint >= 0x1100 && codePoint <= 0x115f) || (codePoint >= 0xa960 && codePoint <= 0xa97c)) return "L";
  if ((codePoint >= 0x1160 && codePoint <= 0x11a7) || (codePoint >= 0xd7b0 && codePoint <= 0xd7c6)) return "V";
  if ((codePoint >= 0x11a8 && codePoint <= 0x11ff) || (codePoint >= 0xd7cb && codePoint <= 0xd7fb)) return "T";
  if (codePoint >= 0xac00 && codePoint <= 0xd7a3) return (codePoint - 0xac00) % 28 === 0 ? "LV" : "LVT";
  return null;
}

// UAX #29 GB6-GB8: L x (L | V | LV | LVT), (LV | V) x (V | T), (LVT | T) x T.
function hangulJoins(previous: number, next: number): boolean {
  const before = hangulType(previous);
  const after = hangulType(next);
  if (before === null || after === null) return false;
  if (before === "L") return after !== "T";
  if (before === "LV" || before === "V") return after === "V" || after === "T";
  return after === "T";
}

const isRegionalIndicator = (codePoint: number) => codePoint >= 0x1f1e6 && codePoint <= 0x1f1ff;
const codePointLength = (codePoint: number) => (codePoint > 0xffff ? 2 : 1);

/** End of the cluster that starts at `start` under the built-in rules (a UAX #29 subset for runtimes without Intl.Segmenter). */
function fallbackClusterEnd(text: string, start: number): number {
  const first = text.codePointAt(start);
  if (first === undefined) return start;
  let previous = first;
  let regionalIndicators = isRegionalIndicator(first) ? 1 : 0;
  let cursor = start + codePointLength(first);
  while (cursor < text.length) {
    const codePoint = text.codePointAt(cursor) ?? 0;
    const joins =
      (previous === 0x0d && codePoint === 0x0a) ||
      codePoint === ZWJ ||
      EXTEND.test(String.fromCodePoint(codePoint)) ||
      (previous === ZWJ && codePoint > 0x7f) ||
      (regionalIndicators % 2 === 1 && isRegionalIndicator(codePoint)) ||
      hangulJoins(previous, codePoint);
    if (!joins || previous === 0x0a || (previous === 0x0d && codePoint !== 0x0a)) break;
    if (isRegionalIndicator(codePoint)) regionalIndicators += 1;
    previous = codePoint;
    cursor += codePointLength(codePoint);
  }
  return cursor;
}

// BMP code units that cannot join with each other under UAX #29: printable ASCII, tab, Hiragana/Katakana letters
// (excluding combining voiced marks), CJK ideographs, precomposed Hangul syllables (which only join with conjoining
// L/V/T jamo outside this set), and fullwidth ASCII (excluding halfwidth voiced marks).
function isSimpleClusterUnit(codeUnit: number): boolean {
  return (
    (codeUnit >= 0x20 && codeUnit <= 0x7e) ||
    codeUnit === 0x09 ||
    (codeUnit >= 0x3041 && codeUnit <= 0x3096) ||
    (codeUnit >= 0x30a1 && codeUnit <= 0x30fa) ||
    (codeUnit >= 0x3400 && codeUnit <= 0x4dbf) ||
    (codeUnit >= 0x4e00 && codeUnit <= 0x9fff) ||
    (codeUnit >= 0xac00 && codeUnit <= 0xd7a3) ||
    (codeUnit >= 0xff01 && codeUnit <= 0xff60)
  );
}

/** O(1) check: true when UAX #29 guarantees a cluster boundary between `offset - 1` and `offset`. */
function isGuaranteedBoundary(text: string, offset: number): boolean {
  const prev = text.charCodeAt(offset - 1);
  const next = text.charCodeAt(offset);
  if (prev === 0x0a) return true;
  if (next === 0x0a && prev !== 0x0d) return true;
  return isSimpleClusterUnit(prev) && isSimpleClusterUnit(next);
}

/** Start offset of the cluster that holds `offset` (`offset` itself when it is a boundary). */
export function clusterStartAtOrBefore(
  text: string,
  offset: number,
  segmenter: GraphemeSegmenter | null = defaultGraphemeSegmenter(),
): number {
  if (offset <= 0) return 0;
  if (offset >= text.length) return text.length;
  if (isGuaranteedBoundary(text, offset)) return offset;
  if (segmenter !== null) return segmenter.segment(text).containing(offset)?.index ?? offset;
  let cursor = 0;
  while (cursor < text.length) {
    const end = fallbackClusterEnd(text, cursor);
    if (end > offset) return cursor;
    cursor = end;
  }
  return text.length;
}

/** The clusters of `text` from the cluster that holds `from` to the end, as [start, end) code unit ranges. */
export function graphemeClusters(
  text: string,
  from: number,
  segmenter: GraphemeSegmenter | null = defaultGraphemeSegmenter(),
): Array<{ readonly start: number; readonly end: number }> {
  const start = clusterStartAtOrBefore(text, from, segmenter);
  const clusters: Array<{ readonly start: number; readonly end: number }> = [];
  if (segmenter !== null) {
    for (const { index, segment } of segmenter.segment(text.slice(start))) {
      clusters.push({ start: start + index, end: start + index + segment.length });
    }
    return clusters;
  }
  for (let cursor = start; cursor < text.length; ) {
    const end = fallbackClusterEnd(text, cursor);
    clusters.push({ start: cursor, end });
    cursor = end;
  }
  return clusters;
}

