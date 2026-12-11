import { describe, expect, it } from "vitest";
import { sortPinnedThreadsByOrderKey } from "@goat2/client-runtime/state/thread-sort";
import { topOfPinnedRunOrderKey } from "./ThreadSidebarList.tsx";

describe("pin order (v1 threadPinOrder.ts / threadSort.ts)", () => {
  it("puts each new pin above the others with a v1 key", () => {
    let keys: string[] = [];
    for (let i = 0; i < 200; i++) {
      const next = topOfPinnedRunOrderKey(keys);
      if (next === null) throw new Error("no key");
      expect(next).toMatch(/^[a-z]+$/);
      expect(next.length).toBeLessThanOrEqual(128);
      for (const k of keys) expect(next < k).toBe(true);
      keys = [next, ...keys];
    }
  });
  it("gives no key when an existing key is not a v1 key, and keyless pins sort last, newest first", () => {
    expect(topOfPinnedRunOrderKey(["p0000000001"])).toBeNull();
    const rows = [
      { id: "a", createdAt: "2026-11-29T00:00:00Z", pinOrderKey: null },
      { id: "b", createdAt: "2026-11-29T00:00:00Z", pinOrderKey: "n" },
      { id: "c", createdAt: "2026-11-29T00:00:05Z", pinOrderKey: null },
      { id: "d", createdAt: "2026-11-29T00:00:00Z", pinOrderKey: "g" },
    ];
    expect(sortPinnedThreadsByOrderKey(rows).map((r) => r.id)).toEqual(["d", "b", "c", "a"]);
  });
});
