import { collectWrappedTerminalLinkLine, extractTerminalLinks } from "../../terminal-links";
import { GHOSTTY_CELL_WIDE, type GhosttyCell, type GhosttySnapshot, type GhosttyTerminalCore } from "./core";
import type { GhosttyCellRange } from "./renderer";

function terminalCellText(cell: GhosttyCell): string {
  if (cell.wide === GHOSTTY_CELL_WIDE.spacerTail || cell.wide === GHOSTTY_CELL_WIDE.spacerHead) {
    return "";
  }
  return cell.text || " ";
}

function terminalRowText(row: GhosttySnapshot["rowData"][number], trimRight: boolean): string {
  const text = row.cells.map(terminalCellText).join("");
  return trimRight ? text.trimEnd() : text;
}

function terminalColumnOffset(row: GhosttySnapshot["rowData"][number], column: number): number {
  let offset = 0;
  for (let cellIndex = 0; cellIndex < column; cellIndex += 1) {
    const cell = row.cells[cellIndex];
    offset += cell ? terminalCellText(cell).length : 1;
  }
  return offset;
}

export interface TerminalLinkWithRange {
  readonly text: string;
  readonly range: GhosttyCellRange;
  /** The link to use when `text` is no file; absent unless the pointer is on it. */
  readonly fallback?: TerminalLinkWithRange;
}

export function isSameTerminalLink(
  left: TerminalLinkWithRange,
  right: TerminalLinkWithRange | null,
): boolean {
  return (
    right?.text === left.text &&
    right.fallback?.text === left.fallback?.text &&
    right.range.start.x === left.range.start.x &&
    right.range.start.y === left.range.start.y &&
    right.range.end.x === left.range.end.x &&
    right.range.end.y === left.range.end.y
  );
}

function terminalColumnAtOffset(row: GhosttySnapshot["rowData"][number], offset: number): number {
  for (let column = 0; column < row.cells.length; column += 1) {
    const nextOffset = terminalColumnOffset(row, column + 1);
    if (offset < nextOffset) return column;
  }
  return Math.max(0, row.cells.length - 1);
}

export function terminalLinkAtPositionWithRange(
  rows: GhosttySnapshot["rowData"],
  rowIndex: number,
  column: number,
): TerminalLinkWithRange | null {
  const wrappedLine = collectWrappedTerminalLinkLine(rowIndex + 1, (index) => {
    const row = rows[index];
    if (!row) return null;
    return {
      isWrapped: row.isWrapContinuation,
      translateToString: (trimRight = false) => terminalRowText(row, trimRight),
    };
  });
  if (!wrappedLine) return null;
  // A wrapped line starting above the viewport would produce a truncated, incorrect link.
  const firstSegment = wrappedLine.segments[0];
  if (firstSegment && rows[firstSegment.bufferLineNumber - 1]?.isWrapContinuation) {
    return null;
  }
  const segment = wrappedLine.segments.find((value) => value.bufferLineNumber === rowIndex + 1);
  const row = rows[rowIndex];
  if (!segment || !row) return null;
  const lastSegment = wrappedLine.segments.at(-1);
  const lastRow = lastSegment ? rows[lastSegment.bufferLineNumber - 1] : undefined;
  const continuesBelowViewport = lastRow !== undefined && lastRow.wrapsToNext;
  const hitColumn = row.cells[column]?.wide === GHOSTTY_CELL_WIDE.spacerTail ? column - 1 : column;
  const offset = segment.startIndex + terminalColumnOffset(row, hitColumn);
  const rangeOf = (start: number, end: number): GhosttyCellRange | null => {
    const startSegment = wrappedLine.segments.find(
      (value) => start >= value.startIndex && start < value.endIndex,
    );
    const endSegment = wrappedLine.segments.find(
      (value) => end - 1 >= value.startIndex && end - 1 < value.endIndex,
    );
    const startRow = startSegment ? rows[startSegment.bufferLineNumber - 1] : undefined;
    const endRow = endSegment ? rows[endSegment.bufferLineNumber - 1] : undefined;
    if (!startSegment || !endSegment || !startRow || !endRow) return null;
    const endColumn = terminalColumnAtOffset(endRow, end - 1 - endSegment.startIndex);
    return {
      start: {
        x: terminalColumnAtOffset(startRow, start - startSegment.startIndex),
        y: startSegment.bufferLineNumber - 1,
      },
      end: {
        x:
          endRow.cells[endColumn + 1]?.wide === GHOSTTY_CELL_WIDE.spacerTail
            ? endColumn + 1
            : endColumn,
        y: endSegment.bufferLineNumber - 1,
      },
    };
  };
  for (const match of extractTerminalLinks(wrappedLine.text)) {
    if (offset >= match.start && offset < match.end) {
      if (match.end === wrappedLine.text.length && continuesBelowViewport) return null;
      const range = rangeOf(match.start, match.end);
      if (!range) return null;
      const fallbackRange =
        match.fallback && offset < match.fallback.end
          ? rangeOf(match.start, match.fallback.end)
          : null;
      return {
        text: match.text,
        range,
        ...(match.fallback && fallbackRange
          ? { fallback: { text: match.fallback.text, range: fallbackRange } }
          : {}),
      };
    }
  }
  return null;
}

/** Explicit hyperlinks take precedence over links detected in the displayed text. */
export function terminalLinkAtCell(
  core: GhosttyTerminalCore,
  rowData: GhosttySnapshot["rowData"],
  cols: number,
  rows: number,
  cell: { x: number; y: number },
): TerminalLinkWithRange | null {
  const explicitHyperlink = core.hyperlinkAt(cell.x, cell.y);
  if (explicitHyperlink) {
    const start = { ...cell };
    const end = { ...cell };
    while (true) {
      const previous =
        start.x > 0
          ? { x: start.x - 1, y: start.y }
          : start.y > 0 && rowData[start.y]?.isWrapContinuation
            ? { x: cols - 1, y: start.y - 1 }
            : null;
      if (!previous || core.hyperlinkAt(previous.x, previous.y) !== explicitHyperlink) break;
      start.x = previous.x;
      start.y = previous.y;
    }
    while (true) {
      const next =
        end.x + 1 < cols
          ? { x: end.x + 1, y: end.y }
          : end.y + 1 < rows && rowData[end.y]?.wrapsToNext
            ? { x: 0, y: end.y + 1 }
            : null;
      if (!next || core.hyperlinkAt(next.x, next.y) !== explicitHyperlink) break;
      end.x = next.x;
      end.y = next.y;
    }
    return {
      text: explicitHyperlink,
      range: { start, end },
    };
  }
  return terminalLinkAtPositionWithRange(rowData, cell.y, cell.x);
}
