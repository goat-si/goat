type Range = { readonly start: number | null; readonly end: number | null };

/** Visible rows first, then the surrounding screen, newest first in each group. */
export function selectTimelineMemoryKeys<Row, Key>(
  rows: readonly Row[], visible: Range, buffered: Range, resolve: (row: Row) => Key | null,
): Key[] {
  const keys: Key[] = [];
  for (const range of [visible, buffered]) {
    if (range.start === null || range.end === null) continue;
    for (let index = range.end; index >= range.start; index -= 1) {
      if (range === buffered && visible.start !== null && visible.end !== null &&
          index >= visible.start && index <= visible.end) continue;
      const row = rows[index];
      const key = row === undefined ? null : resolve(row);
      if (key !== null) keys.push(key);
    }
  }
  return keys;
}
