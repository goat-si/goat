// GOAT Artifacts P1-D: a line diff between two artifact versions for the viewer's Diff tab (Myers' O(ND) shortest edit
// script). Bounded: past MAX_EDIT_DISTANCE edits the versions are reported as too different to show line by line.

export type DiffLine =
  | { readonly kind: "same"; readonly text: string; readonly oldLine: number; readonly newLine: number }
  | { readonly kind: "added"; readonly text: string; readonly newLine: number }
  | { readonly kind: "removed"; readonly text: string; readonly oldLine: number };

export interface LineDiff {
  readonly lines: readonly DiffLine[];
  readonly added: number;
  readonly removed: number;
  /** The versions differ by more than the bound: no lines. */
  readonly tooLarge: boolean;
}

const MAX_EDIT_DISTANCE = 4000;

export function splitLines(text: string): string[] {
  if (text === "") return [];
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

export function diffLines(oldText: string, newText: string): LineDiff {
  const a = splitLines(oldText);
  const b = splitLines(newText);
  const n = a.length;
  const m = b.length;
  const max = Math.min(n + m, MAX_EDIT_DISTANCE);
  const offset = max + 1;
  const v = new Int32Array(2 * max + 3);
  const trace: Int32Array[] = [];
  let found = n === 0 && m === 0;
  for (let d = 0; d <= max && !found; d += 1) {
    trace.push(v.slice());
    for (let k = -d; k <= d; k += 2) {
      const down = k === -d || (k !== d && (v[offset + k - 1] ?? 0) < (v[offset + k + 1] ?? 0));
      let x = down ? (v[offset + k + 1] ?? 0) : (v[offset + k - 1] ?? 0) + 1;
      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) { x += 1; y += 1; }
      v[offset + k] = x;
      if (x >= n && y >= m) { found = true; break; }
    }
  }
  if (!found) return { lines: [], added: 0, removed: 0, tooLarge: true };
  trace.push(v.slice());
  // Walk back through the saved frontiers to recover the edit script.
  const out: DiffLine[] = [];
  let x = n;
  let y = m;
  for (let d = trace.length - 2; d >= 0 && (x > 0 || y > 0); d -= 1) {
    const frontier = trace[d] ?? new Int32Array(0);
    const k = x - y;
    const down = k === -d || (k !== d && (frontier[offset + k - 1] ?? 0) < (frontier[offset + k + 1] ?? 0));
    const prevK = down ? k + 1 : k - 1;
    const prevX = frontier[offset + prevK] ?? 0;
    const prevY = prevX - prevK;
    while (x > prevX && y > prevY) {
      x -= 1; y -= 1;
      out.push({ kind: "same", text: a[x] ?? "", oldLine: x + 1, newLine: y + 1 });
    }
    if (d === 0) break;
    if (down) { y -= 1; out.push({ kind: "added", text: b[y] ?? "", newLine: y + 1 }); }
    else { x -= 1; out.push({ kind: "removed", text: a[x] ?? "", oldLine: x + 1 }); }
  }
  while (x > 0 && y > 0) { x -= 1; y -= 1; out.push({ kind: "same", text: a[x] ?? "", oldLine: x + 1, newLine: y + 1 }); }
  out.reverse();
  let added = 0;
  let removed = 0;
  for (const line of out) { if (line.kind === "added") added += 1; else if (line.kind === "removed") removed += 1; }
  return { lines: out, added, removed, tooLarge: false };
}
