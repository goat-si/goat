import { describe, expect, it } from "vitest";
import { comparePinOrder, pinKeyAfter } from "./ThreadSidebarList.tsx";

describe("pin order keys", () => {
  it("are bounded and sort after every existing key", () => {
    let keys: Array<string | null> = [null];
    for (let i = 0; i < 500; i++) {
      const next = pinKeyAfter(keys);
      if (next === null) throw new Error("no key");
      expect(next.length).toBeLessThanOrEqual(128);
      for (const k of keys) if (k !== null) expect(next > k).toBe(true);
      keys = [...keys, next];
    }
    expect(pinKeyAfter(["a0", "a00"])).toBe("p0000000001");
    expect(pinKeyAfter(["zz"])).toBe("zz1");
    // A foreign key already at the host's 128-character limit cannot be followed.
    expect(pinKeyAfter(["z".repeat(128)])).toBeNull();
    expect(pinKeyAfter(["z".repeat(127)])).toBe("z".repeat(127) + "1");
  });
  it("order by key code units, then pin time", () => {
    const rows = [
      { pinOrderKey: "p0000000002", pinnedAt: "2026-11-29T00:00:00Z" },
      { pinOrderKey: "B", pinnedAt: "2026-11-29T00:00:00Z" },
      { pinOrderKey: "p0000000001", pinnedAt: "2026-11-29T00:00:00Z" },
      { pinOrderKey: null, pinnedAt: "2026-11-29T00:00:01Z" },
    ];
    expect([...rows].sort(comparePinOrder).map((r) => r.pinOrderKey)).toEqual([null, "B", "p0000000001", "p0000000002"]);
  });
});
