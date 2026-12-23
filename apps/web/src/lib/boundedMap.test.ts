import { describe, expect, it } from "vitest";
import { trimOldest } from "./boundedMap.ts";

describe("trimOldest", () => {
  it("drops the oldest entries past the count and never one in use", () => {
    const map = new Map(Array.from({ length: 6 }, (_, n) => ["k" + n, n]));
    trimOldest(map, { max: 3, inUse: (key) => key === "k0" });
    expect([...map.keys()]).toEqual(["k0", "k4", "k5"]);
  });

  it("drops the oldest entries past the weight and keeps the newest even when it alone is over", () => {
    const map = new Map([["a", 6], ["b", 6], ["c", 3]]);
    const weigh = (value: number) => value;
    trimOldest(map, { max: 10, maxWeight: 10, weigh });
    expect([...map.keys()]).toEqual(["b", "c"]);
    map.set("d", 40);
    trimOldest(map, { max: 10, maxWeight: 10, weigh });
    expect([...map.keys()]).toEqual(["d"]);
  });
});
