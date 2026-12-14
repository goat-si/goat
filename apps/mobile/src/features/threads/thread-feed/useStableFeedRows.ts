import * as Equal from "effect/Equal";
import { useState } from "react";
import type { PendingThreadFeedEntry } from "../pending-thread-feed";

// Decoded timeline records are immutable. Compare their complete data, including projected
// metadata, so reused message rows cannot hide an edit or an attribution change.
function sameData(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (typeof left !== "object" || left === null || typeof right !== "object" || right === null)
    return false;
  if (Array.isArray(left)) {
    return (
      Array.isArray(right) &&
      left.length === right.length &&
      left.every((value, i) => sameData(value, right[i]))
    );
  }
  if (Array.isArray(right)) return false;
  const prototype = Object.getPrototypeOf(left);
  if (prototype !== Object.prototype && prototype !== null)
    return Equal.isEqual(left) && Equal.equals(left, right);
  if (Object.getPrototypeOf(right) !== prototype) return false;
  const a = left as Record<string, unknown>;
  const b = right as Record<string, unknown>;
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length &&
    keys.every((key) => Object.hasOwn(b, key) && sameData(a[key], b[key]))
  );
}

function createStableFeedRows() {
  let previous: ReadonlyArray<PendingThreadFeedEntry> = [];
  return (next: ReadonlyArray<PendingThreadFeedEntry>) => {
    if (next === previous) return previous;
    let changed = next.length !== previous.length;
    let rows: Array<PendingThreadFeedEntry> | null = changed ? new Array(next.length) : null;
    for (let index = 0; index < next.length; index += 1) {
      const row = next[index]!;
      const old = previous[index];
      const resolved =
        old === row
          ? old
          : old?.type === "message" &&
              row.type === "message" &&
              old.id === row.id &&
              sameData(old, row)
            ? old
            : row;
      if (resolved !== old && !changed) {
        changed = true;
        rows = previous.slice(0, index);
        rows.length = next.length;
      }
      if (rows !== null) rows[index] = resolved;
    }
    if (!changed) return previous;
    previous = rows!;
    return previous;
  };
}

export function useStableFeedRows(rows: ReadonlyArray<PendingThreadFeedEntry>) {
  const [select] = useState(createStableFeedRows);
  return select(rows);
}
