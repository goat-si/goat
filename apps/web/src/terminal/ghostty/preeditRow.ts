import { GHOSTTY_CELL_WIDE, type GhosttyCell, type GhosttySnapshot } from "./core";

let segmenter: Intl.Segmenter | undefined;

/** Use terminal grapheme widths for IME text.
 * Skip the overlay if the cursor is hidden or offscreen or the text exceeds the row. */
export function composePreedit(
  snapshot: GhosttySnapshot,
  text: string,
  widthOf: (grapheme: string) => number,
): GhosttySnapshot | null {
  const row = snapshot.rowData[snapshot.cursorY];
  if (!text || !row || !snapshot.cursorVisible || snapshot.cursorX < 0) return null;
  const style: GhosttyCell = {
    text: "",
    wide: GHOSTTY_CELL_WIDE.narrow,
    foreground: snapshot.foreground,
    background: snapshot.background,
    bold: false,
    italic: false,
    invisible: false,
    strikethrough: false,
    overline: false,
    underline: true,
    selected: false,
  };
  const composed: GhosttyCell[] = [];
  segmenter ??= new Intl.Segmenter(undefined, { granularity: "grapheme" });
  for (const { segment } of segmenter.segment(text)) {
    const width = widthOf(segment);
    if (width === 0) continue;
    composed.push({ ...style, text: segment });
    if (width === 2) composed.push({ ...style, wide: GHOSTTY_CELL_WIDE.spacerTail });
  }
  const cols = row.cells.length;
  if (composed.length === 0 || composed.length > cols) return null;
  // At the end of a row the text moves left, as a native terminal shows it.
  const start = Math.min(snapshot.cursorX, cols - composed.length);
  const end = start + composed.length;
  const cells = [...row.cells];
  const blank = (index: number) => {
    const cell = cells[index];
    if (cell) cells[index] = { ...cell, text: "", wide: GHOSTTY_CELL_WIDE.narrow };
  };
  if (cells[start]?.wide === GHOSTTY_CELL_WIDE.spacerTail) blank(start - 1);
  if (cells[end]?.wide === GHOSTTY_CELL_WIDE.spacerTail) blank(end);
  cells.splice(start, composed.length, ...composed);
  const rowData = [...snapshot.rowData];
  rowData[snapshot.cursorY] = { ...row, cells };
  return { ...snapshot, rowData, cursorX: Math.min(end, cols - 1), cursorVisible: end < cols };
}
