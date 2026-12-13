// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import type { XlsxAnchor } from "@betteroffice/xlsx";
import {
  extendTo,
  normalizeRange,
  selectionAt,
  type CellAddr,
  type CellRange,
  type Selection,
} from "@betteroffice/xlsx/headless";

export function isSignedNumberDisplay(text: string): boolean {
  return /^[-+][\d\s.,%\p{Sc}]+(?:e[-+]\d+)?$/iu.test(text);
}

export const lastCell = { row: 1048575, col: 16383 };

export function columnName(index: number): string {
  return (
    (index < 26 ? "" : columnName(Math.floor(index / 26) - 1)) +
    String.fromCharCode(65 + (index % 26))
  );
}

export function anchorRange(anchor: XlsxAnchor): CellRange[] {
  if (anchor.kind !== "cell" && anchor.kind !== "range") return [];
  const range = parseRange(anchor.a1);
  return range ? [range] : [];
}

export function parseRange(a1: string): CellRange | undefined {
  const corners = a1.split(":");
  const first = parseCell(corners[0] ?? "");
  const last = corners.length === 1 ? first : parseCell(corners[1] ?? "");
  if (!first || !last) return undefined;
  return {
    top: Math.min(first.row, last.row),
    left: Math.min(first.col, last.col),
    bottom: Math.max(first.row, last.row),
    right: Math.max(first.col, last.col),
  };
}

export function coverMerges(range: CellRange, merges: readonly CellRange[]): CellRange {
  let grown = range;
  for (let pass = 0; pass < 2; pass++) {
    const next = merges.reduce(
      (current, merge) =>
        overlaps(current, merge)
          ? {
              top: Math.min(current.top, merge.top),
              left: Math.min(current.left, merge.left),
              bottom: Math.max(current.bottom, merge.bottom),
              right: Math.max(current.right, merge.right),
            }
          : current,
      grown,
    );
    if (same(next, grown)) return next;
    grown = next;
  }

  const sweeps = (
    [
      { mergeEdge: "top", rangeEdge: "bottom", direction: 1 },
      { mergeEdge: "bottom", rangeEdge: "top", direction: -1 },
      { mergeEdge: "left", rangeEdge: "right", direction: 1 },
      { mergeEdge: "right", rangeEdge: "left", direction: -1 },
    ] as const
  ).map(({ mergeEdge, rangeEdge, direction }) => ({
    rangeEdge,
    direction,
    position: 0,
    edges: merges
      .map((merge, index) => ({ index, value: direction * merge[mergeEdge] }))
      .sort((a, b) => a.value - b.value),
  }));
  const crossed = new Uint8Array(merges.length);
  let changed = false;
  do {
    changed = false;
    for (const sweep of sweeps) {
      let edge = sweep.edges[sweep.position];
      while (edge && edge.value <= sweep.direction * grown[sweep.rangeEdge]) {
        const index = edge.index;
        const count = (crossed[index] ?? 0) + 1;
        crossed[index] = count;
        if (count === 4) {
          const merge = merges[index];
          if (merge) {
            const next = {
              top: Math.min(grown.top, merge.top),
              left: Math.min(grown.left, merge.left),
              bottom: Math.max(grown.bottom, merge.bottom),
              right: Math.max(grown.right, merge.right),
            };
            changed ||= !same(grown, next);
            grown = next;
          }
        }
        edge = sweep.edges[++sweep.position];
      }
    }
  } while (changed);

  return grown;
}

export function settleMerges(
  previous: Selection,
  next: Selection,
  merges: readonly CellRange[],
  hidden: HiddenSpans,
  extend = true,
): Selection {
  if (!collapsed(next)) return extend ? stepRange(previous, next, merges) : next;
  const merge = merges.find((candidate) => contains(candidate, next.focus));
  if (!merge) return next;
  if (
    sameCell(previous.anchor, next.focus) ||
    (!extend && !collapsed(previous)) ||
    !contains(merge, previous.focus)
  ) {
    return selectionAt(mergeFocus(next.focus, merge, hidden));
  }
  const cell = {
    row: Math.min(
      lastCell.row,
      Math.max(0, past(previous.focus.row, next.focus.row, merge.top, merge.bottom)),
    ),
    col: Math.min(
      lastCell.col,
      Math.max(0, past(previous.focus.col, next.focus.col, merge.left, merge.right)),
    ),
  };
  const landed = merges.find((candidate) => contains(candidate, cell));
  return selectionAt(mergeFocus(cell, landed, hidden));
}

export function extendSelection(from: Selection, cell: CellAddr, merges: readonly CellRange[]) {
  return sameMerge(from.anchor, cell, merges) ? selectionAt(from.anchor) : extendTo(from, cell);
}

function stepRange(previous: Selection, next: Selection, merges: readonly CellRange[]): Selection {
  const { anchor, focus } = next;
  const rowMoved = focus.row !== previous.focus.row;
  if (rowMoved === (focus.col !== previous.focus.col)) return next;

  const axis = rowMoved ? "row" : "col";
  const at = (index: number): Selection => ({ anchor, focus: { ...focus, [axis]: index } });
  const cover = (index: number) => coverMerges(normalizeRange(at(index)), merges);
  const from = previous.focus[axis];
  const to = focus[axis];
  const covered = cover(from);

  if (!same(covered, cover(to))) {
    return sameMerge(anchor, focus, merges) ? selectionAt(anchor) : next;
  }

  const growing = to > from ? to > anchor[axis] : to < anchor[axis];
  if (!growing && sameMerge(anchor, focus, merges)) return selectionAt(anchor);
  const low = rowMoved ? "top" : "left";
  const high = rowMoved ? "bottom" : "right";
  const stepPast = () => {
    const edge = past(from, to, covered[low], covered[high]);
    return edge < 0 || edge > lastCell[axis] ? previous : at(edge);
  };
  if (growing) return stepPast();

  if (same(covered, cover(anchor[axis]))) {
    const own = merges.find((merge) => contains(merge, anchor));
    return own?.[low] === covered[low] && own[high] === covered[high] ? stepPast() : next;
  }

  let near = anchor[axis];
  let far = to;
  while (Math.abs(far - near) > 1) {
    const mid = (near + far) >> 1;
    if (same(covered, cover(mid))) far = mid;
    else near = mid;
  }
  return sameMerge(anchor, at(near).focus, merges) ? selectionAt(anchor) : at(near);
}

export type Span = { readonly start: number; readonly end: number };
type HiddenSpans = { readonly rows: readonly Span[]; readonly columns: readonly Span[] };

export function parseSpans(spans: readonly string[], axis: "rows" | "columns"): Span[] {
  return spans.flatMap((span) => {
    const [first = "", last = first] = span.split(":");
    const start = axis === "rows" ? Number(first) - 1 : columnIndex(first);
    const end = axis === "rows" ? Number(last) - 1 : columnIndex(last);
    return Number.isInteger(start) && Number.isInteger(end) && start >= 0 && end >= start
      ? [{ start, end }]
      : [];
  });
}

export function skipHidden(
  from: CellAddr,
  selection: Selection,
  hidden: HiddenSpans,
  merges: readonly CellRange[],
): Selection {
  const focus = {
    row: clear(from.row, selection.focus.row, hidden.rows, lastCell.row),
    col: clear(from.col, selection.focus.col, hidden.columns, lastCell.col),
  };

  if (focus.row === selection.focus.row && focus.col === selection.focus.col) return selection;

  if (collapsed(selection)) {
    const merge = merges.find((candidate) => contains(candidate, focus));
    if (merge && contains(merge, from)) return selectionAt(from);
    return selectionAt(mergeFocus(focus, merge, hidden));
  }

  if (sameMerge(selection.anchor, focus, merges)) return selectionAt(selection.anchor);
  return { anchor: selection.anchor, focus };
}

export function selectCell(
  cell: CellAddr,
  merges: readonly CellRange[],
  hidden: HiddenSpans,
): Selection {
  const merge = merges.find((candidate) => contains(candidate, cell)) ?? {
    top: cell.row,
    bottom: cell.row,
    left: cell.col,
    right: cell.col,
  };
  const firstVisible = (range: CellRange) => ({
    row: visible(range.top, hidden.rows, lastCell.row),
    col: visible(range.left, hidden.columns, lastCell.col),
  });
  const landed = firstVisible(merge);
  const target = merges.find((candidate) => contains(candidate, landed));
  return selectionAt(target ? firstVisible(target) : landed);
}

function visible(start: number, spans: readonly Span[], last: number) {
  let index = start;
  while (index <= last) {
    const span = hiddenSpan(index, spans);
    if (!span) return index;
    index = span.end + 1;
  }
  index = start - 1;
  while (index >= 0) {
    const span = hiddenSpan(index, spans);
    if (!span) return index;
    index = span.start - 1;
  }
  return start;
}

export function attempt<T>(run: () => T): T | undefined {
  try {
    return run();
  } catch {
    return undefined;
  }
}

export function contains(range: CellRange, cell: CellAddr) {
  return (
    cell.row >= range.top &&
    cell.row <= range.bottom &&
    cell.col >= range.left &&
    cell.col <= range.right
  );
}

function parseCell(a1: string): CellAddr | undefined {
  const match = /^\$?([A-Z]{1,3})\$?([1-9]\d*)$/i.exec(a1);
  const letters = match?.[1];
  const rowRaw = match?.[2];
  if (!letters || !rowRaw) return undefined;
  const col = columnIndex(letters);
  const row = Number(rowRaw) - 1;
  if (col > lastCell.col || row > lastCell.row) return undefined;
  return { row, col };
}

function columnIndex(letters: string) {
  if (!/^[A-Z]{1,3}$/i.test(letters)) return Number.NaN;
  return (
    [...letters.toUpperCase()].reduce(
      (total, letter) => total * 26 + letter.charCodeAt(0) - 64,
      0,
    ) - 1
  );
}

function clear(from: number, to: number, spans: readonly Span[], last: number): number {
  const span = hiddenSpan(to, spans);
  if (!span || to === from) return to;
  const forward = to > from;
  const next = forward ? span.end + 1 : span.start - 1;
  if (next < 0 || next > last) {
    let back = forward ? span.start - 1 : span.end + 1;
    while (forward ? back > from : back < from) {
      const hidden = hiddenSpan(back, spans);
      if (!hidden) return back;
      back = forward ? hidden.start - 1 : hidden.end + 1;
    }
    return from;
  }
  return clear(from, next, spans, last);
}

function hiddenSpan(index: number, spans: readonly Span[]) {
  return spans.find((candidate) => index >= candidate.start && index <= candidate.end);
}

function past(from: number, to: number, low: number, high: number) {
  if (to > from) return high + 1;
  if (to < from) return low - 1;
  return from;
}

function mergeFocus(cell: CellAddr, merge: CellRange | undefined, hidden: HiddenSpans): CellAddr {
  return merge &&
    !hidden.rows.some((span) => merge.top >= span.start && merge.top <= span.end) &&
    !hidden.columns.some((span) => merge.left >= span.start && merge.left <= span.end)
    ? { row: merge.top, col: merge.left }
    : cell;
}

function sameMerge(a: CellAddr, b: CellAddr, merges: readonly CellRange[]) {
  return merges.some((merge) => contains(merge, a) && contains(merge, b));
}

function sameCell(a: CellAddr, b: CellAddr) {
  return a.row === b.row && a.col === b.col;
}

function collapsed(selection: Selection) {
  return sameCell(selection.anchor, selection.focus);
}

function overlaps(a: CellRange, b: CellRange) {
  return a.left <= b.right && a.right >= b.left && a.top <= b.bottom && a.bottom >= b.top;
}

function same(a: CellRange, b: CellRange) {
  return a.top === b.top && a.left === b.left && a.bottom === b.bottom && a.right === b.right;
}
