import { describe, expect, it } from "vitest";
import {
  clusterStartAtOrBefore,
  createStreamingTextReveal,
  defaultGraphemeSegmenter,
  graphemeClusters,
  splitRevealSegments,
  type GraphemeSegmenter,
} from "./index.ts";

const HEART = "\u2764\uFE0F"; // red heart + emoji presentation selector
const GA = "\u304B\u3099"; // decomposed hiragana ga: ka + combining voiced mark
const HAN = "\u1112\u1161\u11AB"; // conjoining jamo spelling one Hangul syllable
const TECHNOLOGIST = "\u{1F469}\u200D\u{1F4BB}"; // woman + ZWJ + laptop
const FLAG_KR = "\u{1F1F0}\u{1F1F7}";
const FLAG_JP = "\u{1F1EF}\u{1F1F5}";
const WAVE_DARK = "\u{1F44B}\u{1F3FF}"; // waving hand + skin tone modifier

const PATHS: ReadonlyArray<readonly [string, GraphemeSegmenter | null]> = [
  ["Intl.Segmenter", defaultGraphemeSegmenter()],
  ["built-in rules", null],
];

function boundaries(text: string, segmenter: GraphemeSegmenter | null): Set<number> {
  const set = new Set<number>([0, text.length]);
  for (const cluster of graphemeClusters(text, 0, segmenter)) set.add(cluster.start);
  return set;
}

describe.each(PATHS)("grapheme clusters (%s)", (_name, segmenter) => {
  it("keeps combining marks, selectors, modifiers, ZWJ sequences, flags and jamo in one cluster", () => {
    for (const cluster of [HEART, GA, HAN, TECHNOLOGIST, FLAG_KR, WAVE_DARK, "e\u0301", "\r\n"]) {
      expect(graphemeClusters(cluster, 0, segmenter)).toEqual([{ start: 0, end: cluster.length }]);
    }
    expect(graphemeClusters(FLAG_KR + FLAG_JP, 0, segmenter)).toEqual([
      { start: 0, end: 4 },
      { start: 4, end: 8 },
    ]);
  });

  it("snaps an offset inside a cluster back to the cluster start", () => {
    const text = "ab" + TECHNOLOGIST + "c";
    expect(clusterStartAtOrBefore(text, 3, segmenter)).toBe(2);
    expect(clusterStartAtOrBefore(text, 5, segmenter)).toBe(2);
    expect(clusterStartAtOrBefore(text, 7, segmenter)).toBe(7);
    expect(clusterStartAtOrBefore(text, 2, segmenter)).toBe(2);
  });

  it("never starts or ends a reveal segment inside a cluster", () => {
    const samples = [
      "Love " + HEART + " and " + GA + "\u3093\u3070\u308B " + HAN + "\uAD6D " + TECHNOLOGIST + " " + FLAG_KR + FLAG_JP + " " + WAVE_DARK,
      "\uD55C\uAD6D\uC5B4 \u65E5\u672C\u8A9E \u4E2D\u6587 cafe\u0301 na\u00EFve",
    ];
    for (const text of samples) {
      const legal = boundaries(text, segmenter);
      for (let fadeFrom = 0; fadeFrom <= text.length; fadeFrom += 1) {
        const segments = splitRevealSegments(text, fadeFrom, null, segmenter);
        expect(segments.map((segment) => segment.text).join("")).toBe(text);
        for (const segment of segments) {
          expect(legal.has(segment.offset)).toBe(true);
          expect(legal.has(segment.offset + segment.text.length)).toBe(true);
        }
      }
    }
  });

  it("fades each spaceless-script cluster on its own, joined jamo and decomposed kana included", () => {
    const words = splitRevealSegments(HAN + GA + HEART + "x", 0, null, segmenter).map((segment) => segment.text);
    expect(words).toEqual([HAN, GA, HEART + "x"]);
  });

  it("moves a streamed chunk that continues the last cluster back to that cluster's start", () => {
    const reveal = createStreamingTextReveal({ wordFadeWindowMs: 350, segmenter });
    reveal.push("Say \u304B", 0);
    reveal.push("Say " + GA + " now", 1_000);
    const snapshot = reveal.snapshot("Say " + GA + " now", 1_100, false);
    expect(snapshot.fadeFrom).toBe(4);
    expect(snapshot.segments[0]).toEqual({ kind: "plain", offset: 0, text: "Say " });
    expect(snapshot.segments[1]?.text.startsWith(GA)).toBe(true);
  });
});

describe("clusterStartAtOrBefore O(1) fast path", () => {
  it("skips segmenting when neither neighbor can join, and falls back when a neighbor can", () => {
    const real = defaultGraphemeSegmenter()!;
    let segmentCalls = 0;
    const spy: GraphemeSegmenter = {
      segment(input) {
        segmentCalls += 1;
        return real.segment(input);
      },
    };
    const fastSamples = ["Hello world", "한국어 문장", "日本語テスト", "中文段落\n第二行", "ＡＢＣ\t123"];
    for (const text of fastSamples) {
      for (let i = 1; i < text.length; i += 1) {
        expect(clusterStartAtOrBefore(text, i, spy)).toBe(i);
      }
    }
    expect(segmentCalls).toBe(0);

    // Joining neighbors still consult the segmenter and snap to the cluster start.
    expect(clusterStartAtOrBefore("Say " + GA, 5, spy)).toBe(4);
    expect(clusterStartAtOrBefore("a" + HAN, 2, spy)).toBe(1);
    expect(clusterStartAtOrBefore("a\r\nb", 2, spy)).toBe(1);
    expect(clusterStartAtOrBefore("ab" + TECHNOLOGIST, 4, spy)).toBe(2);
    expect(segmentCalls).toBe(4);
  });

  it("matches Intl.Segmenter on every boundary across representative script pairs", () => {
    const real = defaultGraphemeSegmenter()!;
    const chars = ["a", " ", "\t", "\n", "\r", "가", "힣", "あ", "ア", "中", "Ａ", "\u0301", "\u3099", "\u200D", "\uFE0F", "\u1112", "\u1161", "\u11AB", "\u{1F469}", "\u{1F1F0}"];
    for (const left of chars) {
      for (const right of chars) {
        const pair = left + right;
        const offset = left.length;
        const expected = real.segment(pair).containing(offset)?.index ?? offset;
        expect(clusterStartAtOrBefore(pair, offset, real)).toBe(expected);
      }
    }
  });
});
