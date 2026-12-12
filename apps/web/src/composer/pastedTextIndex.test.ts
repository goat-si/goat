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
  pastedTextPosition,
  pastedTextRow,
  pastedTextRowHighlights,
  pastedTextScrollTopForRow,
  pastedTextSearchLanding,
  pastedTextSearchPattern,
  PastedTextSearchRun,
  pastedTextViewport,
  replacePastedTextRow,
} from "./pastedTextIndex.ts";

const lines = (count: number) => Array.from({ length: count }, (_, i) => "line " + i).join("\n");

function allRows(text: string): string[] {
  const index = indexPastedText(text);
  return Array.from({ length: index.rowCount }, (_, row) => pastedTextRow(index, row));
}

describe("pasted-text line and row index", () => {
  it("counts lines as the chip does (a single trailing newline ends the last line), one row per short line", () => {
    for (const text of ["", "a", "a\n", "a\nb", "a\nb\n", "a\n\n", "\n\n\n", lines(200), lines(200) + "\n"]) {
      const index = indexPastedText(text);
      expect(index.lineCount, JSON.stringify(text)).toBe(text === "" ? 1 : countPastedTextLines(text));
      expect(index.rowCount).toBe(index.lineCount);
      expect(index.rows).toBeNull();
      expect(allRows(text).join("\n") + (text.endsWith("\n") ? "\n" : "")).toBe(text);
    }
  });

  it("continues a long line on the next rows, cut between code points, so every character is on a row", () => {
    const long = "x".repeat(PASTED_TEXT_ROW_MAX_CHARS - 1) + "😀" + "y".repeat(2 * PASTED_TEXT_ROW_MAX_CHARS + 5);
    const text = "head\n" + long + "\ntail";
    const index = indexPastedText(text);
    expect(index.lineCount).toBe(3);
    const rows = allRows(text);
    expect(rows.slice(1, -1).join("")).toBe(long);
    expect(rows[1]).toHaveLength(PASTED_TEXT_ROW_MAX_CHARS - 1);
    expect(rows[2]?.startsWith("😀")).toBe(true);
    for (const row of rows) expect(row.length).toBeLessThanOrEqual(PASTED_TEXT_ROW_MAX_CHARS);
    expect(index.rowCount).toBe(rows.length);
    const chunk = pastedTextChunk(index, 0);
    expect(chunk.lines).toEqual([0, 1, 1, 1, 1, 2]);
    expect(chunk.continued).toEqual([2, 3, 4]);
    expect(rows).toHaveLength(6);
  });

  it("serves 64-row chunks, and the same first screen straight from the text", () => {
    const text = lines(150).replace("line 3", "z".repeat(3 * PASTED_TEXT_ROW_MAX_CHARS));
    const index = indexPastedText(text);
    expect(pastedTextChunk(index, 0).texts).toHaveLength(PASTED_TEXT_CHUNK_LINES);
    expect(leadingPastedTextChunks(text, 2)).toEqual([pastedTextChunk(index, 0), pastedTextChunk(index, 1)]);
    expect(leadingPastedTextChunks("a\nb\n", 2)).toEqual([{ texts: ["a", "b"], lines: [0, 1], continued: [] }]);
    const oneLine = "q".repeat(5 * PASTED_TEXT_ROW_MAX_CHARS);
    expect(leadingPastedTextChunks(oneLine, 2)).toEqual([pastedTextChunk(indexPastedText(oneLine), 0)]);
  });

  it("finds a row and column for an offset", () => {
    const index = indexPastedText("ab\ncd\n\nef");
    expect(pastedTextPosition(index, 0)).toEqual({ row: 0, column: 0 });
    expect(pastedTextPosition(index, 4)).toEqual({ row: 1, column: 1 });
    expect(pastedTextPosition(index, 6)).toEqual({ row: 2, column: 0 });
    expect(pastedTextPosition(index, 8)).toEqual({ row: 3, column: 1 });
    const long = indexPastedText("a".repeat(2_500));
    expect(pastedTextPosition(long, 2_400)).toEqual({ row: 2, column: 400 });
  });

  it("replaces one row's text and keeps the line break; a replacement with breaks splits it", () => {
    const index = indexPastedText("one\ntwo\nthree\n");
    expect(replacePastedTextRow(index, 1, "TWO")).toBe("one\nTWO\nthree\n");
    expect(replacePastedTextRow(index, 2, "3")).toBe("one\ntwo\n3\n");
    expect(replacePastedTextRow(index, 0, "a\r\nb")).toBe("a\nb\ntwo\nthree\n");
    expect(replacePastedTextRow(index, 1, "")).toBe("one\n\nthree\n");
    const long = "a".repeat(PASTED_TEXT_ROW_MAX_CHARS) + "SECRET" + "b".repeat(10);
    expect(replacePastedTextRow(indexPastedText(long + "\nnext"), 1, "[redacted]")).toBe("a".repeat(PASTED_TEXT_ROW_MAX_CHARS) + "[redacted]\nnext");
  });
});

describe("pasted-text search", () => {
  it("matches literally and case-insensitively, never as a pattern", () => {
    expect(pastedTextSearchPattern("")).toBeNull();
    const ranges = (row: string, query: string) => pastedTextRowHighlights(row, pastedTextSearchPattern(query), null).map(({ start, end }) => [start, end]);
    expect(ranges("a.b axb A.B", "a.b")).toEqual([[0, 3], [8, 11]]);
    expect(ranges("(x) [y] {z} /w/ $", "{z} /w/ $")).toEqual([[8, 17]]);
  });

  it("marks the active match, also the part of one that crosses a row cut", () => {
    const pattern = pastedTextSearchPattern("ab");
    expect(pastedTextRowHighlights("xxab ab", pattern, { column: 5, length: 2 })).toEqual([
      { start: 2, end: 4, active: false },
      { start: 5, end: 7, active: true },
    ]);
    expect(pastedTextRowHighlights("xxxa", pattern, { column: 3, length: 2 })).toEqual([{ start: 3, end: 4, active: true }]);
  });

  it("runs in slices, lands on the first match from the view, and finds matches deep in a long line", () => {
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
    expect(run.match(0)).toEqual({ row: 9, column: 0, length: 6 });
    expect(run.match(run.firstFromRow(5_000))).toEqual({ row: 9_000, column: 0, length: 6 });
    expect(run.match(run.firstFromRow(9_999))).toEqual({ row: 9_999, column: 0, length: 6 });
    expect(run.generation).toBe(1);
    // No match at or after the view: the search lands on the first one, as find wraps around.
    const fives = new PastedTextSearchRun(index, "line 5", 2);
    while (!fives.step(Number.POSITIVE_INFINITY, () => 0)) {}
    expect(fives.match(fives.firstFromRow(6_000))).toEqual({ row: 5, column: 0, length: 6 });
    // One 5 MB-style line: the match is on the row that holds it.
    const oneLine = indexPastedText("{" + "\"k\":1,".repeat(100_000) + "\"needle\":2}");
    const deep = new PastedTextSearchRun(oneLine, "NEEDLE", 3);
    while (!deep.step(Number.POSITIVE_INFINITY, () => 0)) {}
    const offset = 1 + 6 * 100_000 + 1;
    expect(deep.match(0)).toEqual({ row: Math.floor(offset / PASTED_TEXT_ROW_MAX_CHARS), column: offset % PASTED_TEXT_ROW_MAX_CHARS, length: 6 });
  });

  it("stops counting at the cap and says so", () => {
    const index = indexPastedText("a".repeat(PASTED_TEXT_SEARCH_MAX_MATCHES + 5));
    const run = new PastedTextSearchRun(index, "a", 3);
    while (!run.step(Number.POSITIVE_INFINITY, () => 0)) {}
    expect(run.count).toBe(PASTED_TEXT_SEARCH_MAX_MATCHES);
    expect(run.capped).toBe(true);
  });

  it("lands on the first match at or after the view even while the run is still scanning", () => {
    const text = Array.from({ length: 1_000 }, (_, i) => (i === 10 || i === 900 ? "hit " + i : "row " + i)).join("\n");
    const index = indexPastedText(text);
    const run = new PastedTextSearchRun(index, "hit", 1);
    let clock = 0;
    // One match per slice: the match before the view (row 10) is found first and is not where the search lands.
    run.step(1, () => ++clock);
    expect(run.count).toBe(1);
    expect(pastedTextSearchLanding(run, 500)).toBeNull();
    run.step(clock + 1, () => ++clock);
    expect(pastedTextSearchLanding(run, 500)).toBe(1);
    while (!run.step(clock + 50, () => ++clock)) {}
    // Nothing at or after the view: once the run is done, it wraps to the first match.
    expect(pastedTextSearchLanding(run, 950)).toBe(0);
    expect(pastedTextSearchLanding(new PastedTextSearchRun(index, "absent", 2), 0)).toBeNull();
  });
});

describe("pasted-text viewport", () => {
  it("renders only the rows on screen and maps scroll to rows without a scaled track", () => {
    const view = pastedTextViewport(65_536, 400, 2_000 * PASTED_TEXT_ROW_HEIGHT + 7);
    expect(view.trackHeight).toBe(65_536 * PASTED_TEXT_ROW_HEIGHT);
    expect(view.scale).toBe(1);
    expect(view.first).toBe(2_000);
    expect(view.last - view.first).toBe(22);
    expect(view.rowsTop).toBe(2_000 * PASTED_TEXT_ROW_HEIGHT);
    expect(pastedTextChunksFor(view.first, view.last, 65_536)).toEqual([30, 31, 32]);
  });

  it("scales the track past Chromium's height cap and still reaches the last row", () => {
    const count = 2_500_000;
    const height = 400;
    const end = pastedTextViewport(count, height, PASTED_TEXT_MAX_TRACK_HEIGHT);
    expect(end.trackHeight).toBe(PASTED_TEXT_MAX_TRACK_HEIGHT);
    expect(end.scale).toBeGreaterThan(1);
    expect(end.last).toBe(count);
    const target = pastedTextScrollTopForRow(count, height, 1_234_567);
    const view = pastedTextViewport(count, height, target);
    expect(view.first).toBeLessThanOrEqual(1_234_567);
    expect(view.last).toBeGreaterThan(1_234_567);
  });
});
