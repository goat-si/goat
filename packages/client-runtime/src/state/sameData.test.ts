import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import { sameData, sameObjectIgnoringKeys } from "./sameData.ts";

describe("sameData", () => {
  it("compares primitives, plain objects, arrays, and missing vs undefined keys", () => {
    expect(sameData(1, 1)).toBe(true);
    expect(sameData(NaN, NaN)).toBe(true);
    expect(sameData("a", "b")).toBe(false);
    expect(sameData({ a: 1, b: undefined }, { a: 1 })).toBe(true);
    expect(sameData({ a: 1 }, { a: 1, b: undefined })).toBe(true);
    expect(sameData({ a: 1 }, { a: 1, b: 2 })).toBe(false);
    expect(sameData({ a: 1, b: 2 }, { a: 1 })).toBe(false);
    expect(sameData([1, { x: "y" }], [1, { x: "y" }])).toBe(true);
    expect(sameData([1, { x: "y" }], [1, { x: "z" }])).toBe(false);
    expect(sameData([], {})).toBe(false);
  });

  it("uses Effect Equal for non-plain objects like DateTime", () => {
    const left = DateTime.makeUnsafe("2026-12-06T00:00:00.000Z");
    const right = DateTime.makeUnsafe("2026-12-06T00:00:00.000Z");
    const other = DateTime.makeUnsafe("2026-12-06T00:00:01.000Z");
    expect(sameData(left, right)).toBe(true);
    expect(sameData(left, other)).toBe(false);
  });
});

describe("sameObjectIgnoringKeys", () => {
  it("ignores named volatile keys while catching asymmetric added/removed keys", () => {
    const ignored = new Set(["text", "updatedAt"]);
    expect(
      sameObjectIgnoringKeys(
        { id: "m1", text: "a", updatedAt: "t1", meta: { n: 1 } },
        { id: "m1", text: "abc", updatedAt: "t2", meta: { n: 1 } },
        ignored,
      ),
    ).toBe(true);
    expect(
      sameObjectIgnoringKeys(
        { id: "m1", text: "a", extra: undefined },
        { id: "m1", text: "b", added: "boom" },
        ignored,
      ),
    ).toBe(false);
    expect(
      sameObjectIgnoringKeys(
        { id: "m1", text: "a", removed: "old" },
        { id: "m1", text: "b" },
        ignored,
      ),
    ).toBe(false);
  });
});
