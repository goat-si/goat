import { expect, it, vi } from "vitest";
import { cacheLast } from "./cacheLast.ts";

it("computes once per set of arguments and holds only the last result", () => {
  const compute = vi.fn((a: object | null, b: number) => ({ a, b }));
  const cached = cacheLast(compute);
  const key = {};
  const first = cached(key, 1);
  expect(cached(key, 1)).toBe(first);
  expect(cached(key, Number.NaN)).toBe(cached(key, Number.NaN));
  expect(cached(null, 1)).toEqual({ a: null, b: 1 });
  expect(cached(key, 1)).not.toBe(first);
  expect(compute).toHaveBeenCalledTimes(4);
});

it("computes again after a throw", () => {
  let fail = true;
  const cached = cacheLast((n: number) => { if (fail) throw new Error("no"); return n; });
  expect(() => cached(1)).toThrow("no");
  fail = false;
  expect(cached(1)).toBe(1);
});
