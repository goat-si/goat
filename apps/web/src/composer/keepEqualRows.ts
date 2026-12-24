// A menu list is rebuilt for reasons that often change nothing in it: another thread's card, a late search answer, the next
// character. Rows equal to the ones shown keep their identity, so the menu renders only what changed.

function sameValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  // A list of names (a skill's other sources). Any other object counts as changed unless it is the same one.
  return Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((value, i) => Object.is(value, b[i]));
}

function sameRow(a: object, b: object): boolean {
  const left = a as Readonly<Record<string, unknown>>;
  const right = b as Readonly<Record<string, unknown>>;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every((key) => key in right && sameValue(left[key], right[key]));
}

/** A function that returns its rows with every row, and the array itself, taken from the previous call where equal. */
export function createRowKeeper<Row extends { readonly id: string }>(): (rows: ReadonlyArray<Row>) => ReadonlyArray<Row> {
  let shown: ReadonlyArray<Row> = [];
  return (rows) => {
    if (rows === shown) return shown;
    const byId = new Map(shown.map((row) => [row.id, row]));
    const next = rows.map((row) => {
      const previous = byId.get(row.id);
      return previous && sameRow(previous, row) ? previous : row;
    });
    if (next.length !== shown.length || next.some((row, i) => row !== shown[i])) shown = next;
    return shown;
  };
}
