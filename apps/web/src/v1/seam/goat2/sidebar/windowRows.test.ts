// mesh-30 (PRD perf.md #14): Priority and Pinned list a window of rows (GOAT 2 difference to v1, which lists all).
import { expect, it } from "vitest";
import { windowRows } from "./ThreadSidebarList.tsx";

const rows = Array.from({ length: 120 }, (_, i) => "r" + i);
const id = (r: string) => r;

it("lists the first count rows, counts the rest and the next page", () => {
  expect(windowRows(rows, 50, 50, id, null)).toEqual({ shown: rows.slice(0, 50), hidden: 70, next: 50 });
  expect(windowRows(rows, 100, 50, id, null)).toEqual({ shown: rows.slice(0, 100), hidden: 20, next: 20 });
  expect(windowRows(rows.slice(0, 30), 50, 50, id, null)).toEqual({ shown: rows.slice(0, 30), hidden: 0, next: 0 });
});

it("keeps the open thread listed when it ranks below the window, and never lists it twice", () => {
  const first = windowRows(rows, 50, 50, id, "r99");
  expect(first.shown).toHaveLength(51);
  expect(first.shown.at(-1)).toBe("r99");
  expect(first.hidden).toBe(69);
  // The next page holds the open row already listed: it adds 49 rows, and the label says so.
  expect(first.next).toBe(49);
  const second = windowRows(rows, 100, 50, id, "r99");
  expect(second.shown).toHaveLength(first.shown.length + first.next);
  expect(new Set(second.shown).size).toBe(second.shown.length);
  // Inside the window it is not listed twice.
  expect(windowRows(rows, 50, 50, id, "r3").shown).toHaveLength(50);
  // Beyond the next page it stays the extra row.
  expect(windowRows(rows, 50, 50, id, "r110").next).toBe(50);
});
