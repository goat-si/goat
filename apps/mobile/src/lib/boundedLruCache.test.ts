import { describe, expect, it } from "vite-plus/test";
import { BoundedLruCache } from "./boundedLruCache";

describe("BoundedLruCache", () => {
  it("evicts the least recently used entry and touches reads and replacements", () => {
    const cache = new BoundedLruCache<string, number>(2);
    cache.set("a", 1);
    cache.set("b", 2);
    expect(cache.get("a")).toBe(1);
    cache.set("c", 3);
    expect(cache.get("b")).toBeUndefined();
    cache.set("a", 4);
    cache.set("d", 5);
    expect(cache.get("c")).toBeUndefined();
    expect(cache.get("a")).toBe(4);
  });

  it("enforces weight on replacement and rejects oversized entries", () => {
    const cache = new BoundedLruCache<string, string>(
      10,
      5,
      (key, value) => key.length + value.length,
    );
    cache.set("a", "12");
    cache.set("b", "3");
    cache.set("b", "456");
    expect(cache.get("a")).toBeUndefined();
    expect(cache.get("b")).toBe("456");
    cache.set("b", "123456");
    expect(cache.size).toBe(0);
    cache.set("c", "12");
    cache.clear();
    cache.set("d", "12");
    expect(cache.get("d")).toBe("12");
  });
});
