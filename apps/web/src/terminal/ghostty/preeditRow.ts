import { GHOSTTY_CELL_WIDE, type GhosttyCell, type GhosttySnapshot } from "./core";

let segmenter: Intl.Segmenter | undefined;

/**
 * The snapshot with an IME composition in the cursor's row, underlined in the terminal's default colors, and the cursor
 * behind it. `widthOf` is the terminal's own width of one character. Null when the row cannot show it: the cursor is
 * hidden or scrolled away, or the text is wider than the row.
 */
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
