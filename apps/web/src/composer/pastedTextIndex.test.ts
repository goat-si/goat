import { describe, expect, it } from "vitest";
import { countPastedTextLines } from "@goat2/client";
import {
  indexPastedText,
  leadingPastedTextChunks,
  PASTED_TEXT_CHUNK_LINES,
  PASTED_TEXT_MAX_TRACK_HEIGHT,
  PASTED_TEXT_ROW_HEIGHT,
  PASTED_TEXT_ROW_MAX_CHARS,
  PASTED_TEXT_SEARCH_MAX_MATCHES,
  pastedTextChunk,
  pastedTextChunksFor,
  pastedTextLine,
  pastedTextPosition,
  pastedTextRowMatches,
  pastedTextScrollTopForLine,
  pastedTextSearchPattern,
  PastedTextSearchRun,
  pastedTextViewport,
  replacePastedTextLine,
} from "./pastedTextIndex.ts";

const lines = (count: number) => Array.from({ length: count }, (_, i) => "line " + i).join("\n");

describe("pasted-text line index", () => {
  it("counts lines as the chip does: a single trailing newline ends the last line", () => {
    for (const text of ["", "a", "a\n", "a\nb", "a\nb\n", "a\n\n", "\n\n\n", lines(200), lines(200) + "\n"]) {
      const index = indexPastedText(text);
      expect(index.lineCount, JSON.stringify(text)).toBe(text === "" ? 1 : countPastedTextLines(text));
      const rebuilt = Array.from({ length: index.lineCount }, (_, line) => pastedTextLine(index, line)).join("\n");
      expect(rebuilt + (text.endsWith("\n") ? "\n" : "")).toBe(text);
    }
  });

  it("serves 64-line chunks and the same first screen from the raw text, clipping long rows at a code point", () => {
    const long = "x".repeat(PASTED_TEXT_ROW_MAX_CHARS - 1) + "😀" + "tail";
    const text = lines(150).replace("line 3", long);
    const index = indexPastedText(text);
    const first = pastedTextChunk(index, 0);
    expect(first.lines).toHaveLength(PASTED_TEXT_CHUNK_LINES);
    expect(first.clipped).toEqual([3]);
    expect(first.lines[3]).toHaveLength(PASTED_TEXT_ROW_MAX_CHARS - 1);
    expect(pastedTextChunk(index, 2).lines).toEqual(["line 128", ...Array.from({ length: 21 }, (_, i) => "line " + (129 + i))]);
    expect(leadingPastedTextChunks(text, 2)).toEqual([pastedTextChunk(index, 0), pastedTextChunk(index, 1)]);
    expect(leadingPastedTextChunks("a\nb\n", 2)).toEqual([{ lines: ["a", "b"], clipped: [] }]);
  });

  it("finds a line and column for an offset", () => {
    const index = indexPastedText("ab\ncd\n\nef");
    expect(pastedTextPosition(index, 0)).toEqual({ line: 0, column: 0 });
    expect(pastedTextPosition(index, 4)).toEqual({ line: 1, column: 1 });
    expect(pastedTextPosition(index, 6)).toEqual({ line: 2, column: 0 });
    expect(pastedTextPosition(index, 8)).toEqual({ line: 3, column: 1 });
  });

  it("replaces one line's text and keeps its line break; a replacement with breaks splits it", () => {
    const index = indexPastedText("one\ntwo\nthree\n");
    expect(replacePastedTextLine(index, 1, "TWO")).toBe("one\nTWO\nthree\n");
    expect(replacePastedTextLine(index, 2, "3")).toBe("one\ntwo\n3\n");
    expect(replacePastedTextLine(index, 0, "a\r\nb")).toBe("a\nb\ntwo\nthree\n");
    expect(replacePastedTextLine(index, 1, "")).toBe("one\n\nthree\n");
  });
});

describe("pasted-text search", () => {
  it("matches literally and case-insensitively, never as a pattern", () => {
    expect(pastedTextSearchPattern("")).toBeNull();
    expect(pastedTextRowMatches("a.b axb A.B", pastedTextSearchPattern("a.b"))).toEqual([{ start: 0, end: 3 }, { start: 8, end: 11 }]);
    expect(pastedTextRowMatches("(x) [y] {z} /w/ $", pastedTextSearchPattern("{z} /w/ $"))).toEqual([{ start: 8, end: 17 }]);
  });

  it("runs in slices that a newer generation replaces, and lands on the first match from the view", () => {
    const text = lines(10_000);
    const index = indexPastedText(text);
    const run = new PastedTextSearchRun(index, "LINE 9", 1);
    let clock = 0;
    // A deadline of one tick: the run yields after each match until it is done.
    expect(run.step(1, () => ++clock)).toBe(false);
    expect(run.count).toBe(1);
    while (!run.step(clock + 50, () => ++clock)) {}
    expect(run.done).toBe(true);
    expect(run.count).toBe(1 + 10 + 100 + 1_000);
    expect(run.match(0)).toEqual({ line: 9, column: 0, length: 6 });
    expect(run.match(run.firstFromLine(5_000))).toEqual({ line: 9_000, column: 0, length: 6 });
    expect(run.match(run.firstFromLine(9_999))).toEqual({ line: 9_999, column: 0, length: 6 });
    expect(run.generation).toBe(1);
    // No match at or after the view: the search lands on the first one, as find wraps around.
    const fives = new PastedTextSearchRun(index, "line 5", 2);
    while (!fives.step(Number.POSITIVE_INFINITY, () => 0)) {}
    expect(fives.match(fives.firstFromLine(6_000))).toEqual({ line: 5, column: 0, length: 6 });
  });

  it("stops counting at the cap and says so", () => {
    const index = indexPastedText("a".repeat(PASTED_TEXT_SEARCH_MAX_MATCHES + 5));
    const run = new PastedTextSearchRun(index, "a", 3);
    while (!run.step(Number.POSITIVE_INFINITY, () => 0)) {}
    expect(run.count).toBe(PASTED_TEXT_SEARCH_MAX_MATCHES);
    expect(run.capped).toBe(true);
  });
});

describe("pasted-text viewport", () => {
  it("renders only the rows on screen and maps scroll to lines without a scaled track", () => {
    const view = pastedTextViewport(65_536, 400, 2_000 * PASTED_TEXT_ROW_HEIGHT + 7);
    expect(view.trackHeight).toBe(65_536 * PASTED_TEXT_ROW_HEIGHT);
    expect(view.scale).toBe(1);
    expect(view.first).toBe(2_000);
    expect(view.last - view.first).toBe(22);
    expect(view.rowsTop).toBe(2_000 * PASTED_TEXT_ROW_HEIGHT);
    expect(pastedTextChunksFor(view.first, view.last, 65_536)).toEqual([30, 31, 32]);
  });

  it("scales the track past Chromium's height cap and still reaches the last line", () => {
    const count = 2_500_000;
    const height = 400;
    const end = pastedTextViewport(count, height, PASTED_TEXT_MAX_TRACK_HEIGHT);
    expect(end.trackHeight).toBe(PASTED_TEXT_MAX_TRACK_HEIGHT);
    expect(end.scale).toBeGreaterThan(1);
    expect(end.last).toBe(count);
    const target = pastedTextScrollTopForLine(count, height, 1_234_567);
    const view = pastedTextViewport(count, height, target);
    expect(view.first).toBeLessThanOrEqual(1_234_567);
    expect(view.last).toBeGreaterThan(1_234_567);
  });
});
