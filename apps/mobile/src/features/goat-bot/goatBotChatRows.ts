import { equals } from "effect/Equal";
import type { GoatBotGroupPosition, GoatBotRow } from "@goat2/client-runtime/goatBot";

export function goatBotRenderKey(row: { readonly kind: string; readonly id: string; readonly renderKey?: string }): string {
  return row.kind === "bot" ? (row.renderKey ?? row.id) : row.id;
}

export function goatBotVisualScope(row: { readonly id: string; readonly renderKey?: string }): string {
  return `goat-bot:${row.renderKey ?? row.id}`;
}

type ContentRow = Exclude<GoatBotRow, { kind: "day" }>;

/**
 * The shared timeline without the rows `hide` drops. Groups keep the boundaries the full timeline
 * drew, so a hidden row never merges its neighbours; the rows left in a group get their positions
 * again, and a day stamp that only headed hidden rows goes with them.
 */
export function goatBotChatRows(
  rows: ReadonlyArray<GoatBotRow>,
  hide: (row: ContentRow) => boolean,
): GoatBotRow[] {
  const out: GoatBotRow[] = [];
  let pendingDay: GoatBotRow | null = null;
  let group: ContentRow[] = [];
  const flush = () => {
    group.forEach((row, index) => {
      const first = index === 0;
      const last = index === group.length - 1;
      const groupPosition: GoatBotGroupPosition = first
        ? last
          ? "single"
          : "first"
        : last
          ? "last"
          : "middle";
      if (pendingDay !== null) {
        out.push(pendingDay);
        pendingDay = null;
      }
      out.push(row.firstInGroup === first && row.groupPosition === groupPosition
        ? row
        : { ...row, firstInGroup: first, groupPosition });
    });
    group = [];
  };
  for (const row of rows) {
    if (row.kind === "day") {
      flush();
      pendingDay = row;
      continue;
    }
    if (row.firstInGroup) flush();
    if (!hide(row)) group.push(row);
  }
  flush();
  return out;
}

// A timeline rebuild (for example a completed task) recreates message
// objects. Check all fields, including delivery, grouping and choices.
// Compare fields separately to avoid hashing entire Markdown documents.
function sameMessage(left: GoatBotRow, right: GoatBotRow): boolean {
  if (left === right) return true;
  if (left.kind !== right.kind || left.id !== right.id ||
      (left.kind !== "bot" && left.kind !== "user")) return false;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every((key) =>
    Object.hasOwn(right, key) && equals(Reflect.get(left, key), Reflect.get(right, key)));
}

/** One previous visible window per chat. Structural edits still update the list. */
export function createBotMessageSelector() {
  let previous: ReadonlyArray<GoatBotRow> = [];
  return (rows: ReadonlyArray<GoatBotRow>): ReadonlyArray<GoatBotRow> => {
    if (rows === previous) return rows;
    let changed = previous.length !== rows.length;
    const next = rows.map((row, i) => {
      const old = previous[i];
      if (old && sameMessage(old, row)) return old;
      changed = true;
      return row;
    });
    if (changed) previous = next;
    return previous;
  };
}
