/** Rows of a selection that hold text, from `rowsText` (one line per row): blank rows dragged over add only newlines. */
export function terminalSelectionLineRange(
  startRow: number,
  rowsText: string,
): {
  lineStart: number;
  lineEnd: number;
} {
  const lines = rowsText.replace(/\r\n/g, "\n").split("\n");
  const first = lines.findIndex((line) => line.length > 0);
  const last = lines.findLastIndex((line) => line.length > 0);
  return {
    lineStart: startRow + 1 + Math.max(0, first),
    lineEnd: startRow + 1 + Math.max(0, last),
  };
}
