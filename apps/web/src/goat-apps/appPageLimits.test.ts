import { expect, it } from "vitest";
import { appPageLimits, appPagesToEnd, type AppPageUse } from "./appPageLimits.ts";

const now = 1e12;
const use = (id: string, minutes: number, more: Partial<AppPageUse> = {}): AppPageUse => ({
  id, askedAt: now - minutes * 60_000, usedAt: now - minutes * 60_000, isBusy: false, unsaved: "no", isThreadRunning: false, isUsedInTurn: false, ...more,
});
const many = (count: number, more?: Partial<AppPageUse>) => Array.from({ length: count }, (_, n) => use("p" + n, 20 - n, more));
const ends = (memory: Parameters<typeof appPageLimits>[0], uses: readonly AppPageUse[], most?: number) => [...appPagesToEnd(uses, now, appPageLimits(memory), most)].toSorted();

it("ends idle pages by the written limits, and words of the person that are not stored last of all", () => {
  expect(ends(null, [use("idle", 31), use("recent", 29)])).toEqual(["idle"]);
  expect(ends(null, many(7)), "six idle pages stay").toEqual(["p0"]);
  const kept = [use("typed", 600, { unsaved: "yes" }), use("turn", 600, { isThreadRunning: true, isUsedInTurn: true }), use("shown", 600, { isBusy: true })];
  for (const memory of [null, "elevated", "critical"] as const) expect(ends(memory, kept), String(memory)).toEqual([]);
  expect(ends("elevated", [use("idle", 6), use("recent", 4)])).toEqual(["idle"]);
  expect(ends("critical", [use("idle", 2), ...kept])).toEqual(["idle"]);
  // Too many pages that all have a reason to stay: first the one of a turn, then those with unsaved words, oldest first.
  expect(ends(null, [...many(12, { unsaved: "yes" }), use("turn", 1, { isThreadRunning: true, isUsedInTurn: true })])).toEqual(["turn"]);
  expect(ends("critical", many(6, { unsaved: "yes" })), "memory alone never costs words").toEqual([]);
  expect(ends(null, many(13, { unsaved: "yes" }))).toEqual(["p0"]);
  expect(ends(null, many(4, { isThreadRunning: true }), 3), "an older host").toEqual(["p0"]);
});

it("never ends the page that a call of another thread waits for, and no other page for it", () => {
  for (const memory of [null, "critical"] as const) {
    const total = appPageLimits(memory).total;
    expect(ends(memory, [...many(total, { unsaved: "maybe" }), use("new", 0), use("another", 0.5)]), String(memory)).toEqual([]);
  }
  expect(ends(null, [...many(3, { unsaved: "maybe" }), use("new", 0), use("another", 0.5)], 3), "an older host, one more than its three").toEqual(["another"]);
});
